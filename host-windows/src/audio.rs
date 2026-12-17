use std::net::{SocketAddr, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
};

use crate::protocol::encode_audio_packet;

pub const TARGET_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const TARGET_AUDIO_CHANNELS: u16 = 2;
/// 5 ms de audio PCM 48kHz estéreo 16-bit = 240 frames * 4 bytes = 960 bytes (1 datagrama UDP sin fragmentación)
const CHUNK_BYTES: usize = 960;
const SILENT_CHUNK: [u8; CHUNK_BYTES] = [0u8; CHUNK_BYTES];

pub fn spawn_audio_thread(
    target_addr: SocketAddr,
    stop_flag: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("screener-audio".into())
        .spawn(move || {
            if let Err(err) = run_wasapi_loopback(target_addr, stop_flag) {
                warn!("Captura de audio WASAPI detenida con error: {}", err);
            }
        })
}

fn run_wasapi_loopback(target_addr: SocketAddr, stop_flag: Arc<AtomicBool>) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    let _mmcss_guard = crate::streamer::MmcssGuard::enter(
        windows::core::w!("Pro Audio"),
        windows::core::w!("Audio"),
        windows::Win32::System::Threading::AVRT_PRIORITY_HIGH,
    );

    let socket = UdpSocket::bind("0.0.0.0:0").context("Error creando socket UDP de audio")?;

    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .context("No se pudo crear MMDeviceEnumerator")?
    };

    let device = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .context("No se encontró dispositivo de salida de audio predeterminado")?
    };

    let audio_client: IAudioClient = unsafe {
        device
            .Activate(CLSCTX_ALL, None)
            .context("Error activando IAudioClient")?
    };

    let mix_fmt_ptr = unsafe { audio_client.GetMixFormat().context("GetMixFormat falló")? };
    let mix_fmt = unsafe { *mix_fmt_ptr };

    let src_rate = mix_fmt.nSamplesPerSec;
    let src_channels = mix_fmt.nChannels as usize;
    let src_bits = mix_fmt.wBitsPerSample;
    let is_float = is_ieee_float_format(mix_fmt_ptr);

    info!(
        "Audio WASAPI Loopback iniciado: {} Hz, {} ch, {} bits (float={}) -> {} (48kHz PCM s16le)",
        src_rate, src_channels, src_bits, is_float, target_addr
    );

    // 20ms de buffer en unidades de 100ns
    let buffer_duration = 200_000i64;
    unsafe {
        audio_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                buffer_duration,
                0,
                mix_fmt_ptr,
                None,
            )
            .context("IAudioClient::Initialize(LOOPBACK) falló")?;
        CoTaskMemFree(Some(mix_fmt_ptr as *const _));
    }

    let capture_client: IAudioCaptureClient = unsafe {
        audio_client
            .GetService()
            .context("Error obteniendo IAudioCaptureClient")?
    };

    unsafe {
        audio_client.Start().context("IAudioClient::Start falló")?;
    }

    let start_time = Instant::now();
    let mut last_send_at = Instant::now();
    let mut silence_next_tick: Option<Instant> = None;
    let mut seq: u32 = 0;
    let mut pcm_accum: Vec<u8> = Vec::with_capacity(CHUNK_BYTES * 4);
    let mut udp_packet: Vec<u8> = Vec::with_capacity(CHUNK_BYTES + 32);
    let mut stereo_src: Vec<[f32; 2]> = Vec::with_capacity(2048);

    while !stop_flag.load(Ordering::Relaxed) {
        let packet_frames = unsafe { capture_client.GetNextPacketSize().unwrap_or(0) };
        if packet_frames == 0 {
            // Cuando WASAPI está en silencio no entrega buffers; reloj fijo de 5ms mantiene 200.0 pkt/s sin underruns
            let now = Instant::now();
            if silence_next_tick.is_none() && now.duration_since(last_send_at) >= Duration::from_millis(14) {
                silence_next_tick = Some(now);
            }
            if let Some(mut next) = silence_next_tick {
                let mut sent = 0u32;
                while Instant::now() >= next && sent < 2 {
                    let pts_us = start_time.elapsed().as_micros() as u64;
                    encode_audio_packet(&mut udp_packet, seq, pts_us, &SILENT_CHUNK);
                    let _ = socket.send_to(&udp_packet, target_addr);
                    seq = seq.wrapping_add(1);
                    last_send_at = Instant::now();
                    next += Duration::from_millis(5);
                    sent += 1;
                }
                let now_after = Instant::now();
                if now_after > next + Duration::from_millis(20) {
                    next = now_after + Duration::from_millis(5);
                }
                silence_next_tick = Some(next);
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        silence_next_tick = None;

        let mut data_ptr = std::ptr::null_mut();
        let mut num_frames = 0u32;
        let mut flags = 0u32;

        let res = unsafe {
            capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
        };
        if let Err(err) = res {
            warn!("WASAPI GetBuffer error: {}", err);
            break;
        }

        let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
        let frame_count = num_frames as usize;

        stereo_src.clear();
        if silent || data_ptr.is_null() {
            stereo_src.resize(frame_count, [0.0f32, 0.0f32]);
        } else if is_float && src_bits == 32 {
            let total_samples = frame_count * src_channels;
            let samples = unsafe { std::slice::from_raw_parts(data_ptr as *const f32, total_samples) };
            for f in 0..frame_count {
                let base = f * src_channels;
                let l = samples[base];
                let r = if src_channels > 1 { samples[base + 1] } else { l };
                stereo_src.push([l, r]);
            }
        } else if src_bits == 16 {
            let total_samples = frame_count * src_channels;
            let samples = unsafe { std::slice::from_raw_parts(data_ptr as *const i16, total_samples) };
            for f in 0..frame_count {
                let base = f * src_channels;
                let l = samples[base] as f32 / 32768.0;
                let r = if src_channels > 1 {
                    samples[base + 1] as f32 / 32768.0
                } else {
                    l
                };
                stereo_src.push([l, r]);
            }
        } else {
            unsafe {
                let _ = capture_client.ReleaseBuffer(num_frames);
            }
            return Err(anyhow!(
                "Formato WASAPI no soportado: {} bits, float={}",
                src_bits,
                is_float
            ));
        }

        unsafe {
            let _ = capture_client.ReleaseBuffer(num_frames);
        }

        // Resamplear a 48kHz si el dispositivo Windows usa otra frecuencia (ej. 44.1kHz o 96kHz)
        if src_rate == TARGET_AUDIO_SAMPLE_RATE {
            for [l, r] in &stereo_src {
                push_stereo_i16(&mut pcm_accum, *l, *r);
            }
        } else if !stereo_src.is_empty() {
            let out_len =
                ((stereo_src.len() as u64 * TARGET_AUDIO_SAMPLE_RATE as u64) / src_rate as u64)
                    .max(1) as usize;
            let ratio = (stereo_src.len() as f64) / (out_len as f64);
            for i in 0..out_len {
                let pos = i as f64 * ratio;
                let idx0 = (pos as usize).min(stereo_src.len() - 1);
                let idx1 = (idx0 + 1).min(stereo_src.len() - 1);
                let frac = (pos - idx0 as f64) as f32;
                let l = stereo_src[idx0][0] * (1.0 - frac) + stereo_src[idx1][0] * frac;
                let r = stereo_src[idx0][1] * (1.0 - frac) + stereo_src[idx1][1] * frac;
                push_stereo_i16(&mut pcm_accum, l, r);
            }
        }

        while pcm_accum.len() >= CHUNK_BYTES {
            let pts_us = start_time.elapsed().as_micros() as u64;
            encode_audio_packet(&mut udp_packet, seq, pts_us, &pcm_accum[..CHUNK_BYTES]);
            let _ = socket.send_to(&udp_packet, target_addr);
            seq = seq.wrapping_add(1);
            last_send_at = Instant::now();
            pcm_accum.drain(..CHUNK_BYTES);
        }
    }

    unsafe {
        let _ = audio_client.Stop();
    }
    info!("Captura de audio WASAPI finalizada.");
    Ok(())
}

fn push_stereo_i16(out: &mut Vec<u8>, l: f32, r: f32) {
    let li = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
    let ri = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
    out.extend_from_slice(&li.to_le_bytes());
    out.extend_from_slice(&ri.to_le_bytes());
}

fn is_ieee_float_format(fmt_ptr: *const WAVEFORMATEX) -> bool {
    let fmt = unsafe { *fmt_ptr };
    let tag = fmt.wFormatTag as u32;
    if tag == WAVE_FORMAT_IEEE_FLOAT {
        return true;
    }
    if tag == WAVE_FORMAT_PCM {
        return false;
    }
    if tag == WAVE_FORMAT_EXTENSIBLE {
        let ext = unsafe { *(fmt_ptr as *const WAVEFORMATEXTENSIBLE) };
        let subformat = unsafe { std::ptr::addr_of!(ext.SubFormat).read_unaligned() };
        return subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    }
    false
}
