use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc::sync_channel,
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tracing::{info, warn};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
    GetCurrentProcess, GetCurrentThread, ProcessPowerThrottling, SetPriorityClass,
    SetProcessInformation, SetThreadPriority, AVRT_PRIORITY, AVRT_PRIORITY_HIGH,
    HIGH_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    THREAD_PRIORITY_HIGHEST,
};

use crate::audio::spawn_audio_thread;
use crate::capture::DesktopCapturer;
use crate::encoder::H264Encoder;
use crate::protocol::{
    encode_video_packet, MAX_VIDEO_PAYLOAD, VIDEO_FLAG_CODEC_CONFIG, VIDEO_FLAG_KEYFRAME,
};
use crate::telemetry::{
    unix_time_ms, HostSecondMetrics, InputTelemetryCounters, MetricSummaryMs, TelemetryLogger,
    TelemetryRecord,
};

#[derive(Clone)]
pub struct StreamParams {
    pub host_name: String,
    pub client_ip: IpAddr,
    pub video_port: u16,
    pub audio_port: u16,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub monitor: u32,
    pub enable_audio: bool,
    pub software_encoder: bool,
    pub telemetry: Option<Arc<TelemetryLogger>>,
    pub input_counters: Arc<InputTelemetryCounters>,
}

pub struct ActiveStream {
    stop_flag: Arc<AtomicBool>,
    idr_requested: Arc<AtomicBool>,
    input_counters: Arc<InputTelemetryCounters>,
    video_handle: Option<std::thread::JoinHandle<()>>,
    audio_handle: Option<std::thread::JoinHandle<()>>,
}

impl ActiveStream {
    pub fn start(params: StreamParams) -> Result<Self> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let idr_requested = Arc::new(AtomicBool::new(true));
        let input_counters = params.input_counters.clone();

        let video_stop = stop_flag.clone();
        let video_idr = idr_requested.clone();
        let video_params = params.clone();

        let video_handle = std::thread::Builder::new()
            .name("screener-video".into())
            .spawn(move || {
                if let Err(err) = run_video_loop(video_params, video_stop, video_idr) {
                    warn!("Loop de video finalizado con error: {:#}", err);
                }
            })
            .context("No se pudo iniciar el hilo de video")?;

        let audio_handle = if params.enable_audio {
            let audio_target = SocketAddr::new(params.client_ip, params.audio_port);
            match spawn_audio_thread(audio_target, stop_flag.clone()) {
                Ok(h) => Some(h),
                Err(err) => {
                    warn!("No se pudo iniciar el hilo de audio: {}", err);
                    None
                }
            }
        } else {
            None
        };

        Ok(Self {
            stop_flag,
            idr_requested,
            input_counters,
            video_handle: Some(video_handle),
            audio_handle,
        })
    }

    pub fn request_idr(&self) {
        self.idr_requested.store(true, Ordering::Relaxed);
        self.input_counters
            .client_idr_requests
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.video_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.audio_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for ActiveStream {
    fn drop(&mut self) {
        self.stop();
    }
}

struct TimerPrecisionGuard;
impl TimerPrecisionGuard {
    fn new() -> Self {
        unsafe {
            let _ = timeBeginPeriod(1);
        }
        Self
    }
}
impl Drop for TimerPrecisionGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = timeEndPeriod(1);
        }
    }
}

/// Eleva la prioridad real del proceso y desactiva EcoQoS / throttling de temporizador en Windows 11
/// para evitar preempción cuando un juego pesado y apps en segundo plano saturan CPU/GPU.
pub(crate) fn boost_process_priority() {
    unsafe {
        let process = GetCurrentProcess();
        match SetPriorityClass(process, HIGH_PRIORITY_CLASS) {
            Ok(()) => info!("Prioridad de proceso configurada: HIGH_PRIORITY_CLASS"),
            Err(err) => warn!("No se pudo configurar HIGH_PRIORITY_CLASS: {}", err),
        }

        let throttling = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        match SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&throttling as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) {
            Ok(()) => info!(
                "PowerThrottling desactivado (sin EcoQoS ni reducción de timer en segundo plano)"
            ),
            Err(err) => warn!("No se pudo desactivar ProcessPowerThrottling: {}", err),
        }
    }
}

/// Registra el hilo actual en Windows MMCSS (Multimedia Class Scheduler Service) mientras siga vivo.
pub(crate) struct MmcssGuard {
    handle: Option<HANDLE>,
}

impl MmcssGuard {
    pub(crate) fn enter(
        primary_task: PCWSTR,
        fallback_task: PCWSTR,
        priority: AVRT_PRIORITY,
    ) -> Self {
        let mut task_index = 0u32;
        let handle = unsafe { AvSetMmThreadCharacteristicsW(primary_task, &mut task_index) }
            .or_else(|_| {
                task_index = 0;
                unsafe { AvSetMmThreadCharacteristicsW(fallback_task, &mut task_index) }
            });

        match handle {
            Ok(h) => {
                if let Err(err) = unsafe { AvSetMmThreadPriority(h, priority) } {
                    warn!("AvSetMmThreadPriority falló: {}", err);
                } else {
                    info!("Hilo registrado en MMCSS (task_index={})", task_index);
                }
                Self { handle: Some(h) }
            }
            Err(err) => {
                warn!("No se pudo registrar hilo en MMCSS: {}", err);
                Self { handle: None }
            }
        }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(h);
            }
        }
    }
}

struct VideoSendJob {
    frame_id: u32,
    pts_us: u64,
    is_keyframe: bool,
    has_codec_config: bool,
    data: Vec<u8>,
}

#[inline]
fn should_pace_burst(is_keyframe: bool, total_chunks: usize) -> bool {
    is_keyframe || total_chunks >= 48
}

fn spawn_video_sender_thread(
    socket: UdpSocket,
    target_addr: SocketAddr,
    rx: std::sync::mpsc::Receiver<VideoSendJob>,
    samples_us: Arc<Mutex<Vec<u64>>>,
    udp_packets_sent: Arc<AtomicU32>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("screener-udp-tx".into())
        .spawn(move || {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            }
            let _mmcss_guard =
                MmcssGuard::enter(w!("Pro Audio"), w!("Capture"), AVRT_PRIORITY_HIGH);
            let mut udp_buf = Vec::with_capacity(MAX_VIDEO_PAYLOAD + 32);

            while let Ok(job) = rx.recv() {
                let send_start = Instant::now();
                let total_chunks = job.data.len().div_ceil(MAX_VIDEO_PAYLOAD);
                if total_chunks > u16::MAX as usize {
                    warn!("Frame demasiado grande ({} bytes), omitido", job.data.len());
                    continue;
                }

                let mut flags = 0u8;
                if job.is_keyframe {
                    flags |= VIDEO_FLAG_KEYFRAME;
                }
                if job.has_codec_config {
                    flags |= VIDEO_FLAG_CODEC_CONFIG;
                }

                // Micro-pacing solo en keyframes o ráfagas muy grandes para no frenar P-frames de 20-25 Mbps
                let pace_burst = should_pace_burst(job.is_keyframe, total_chunks);
                let mut sent_pkts = 0u32;
                for (idx, chunk) in job.data.chunks(MAX_VIDEO_PAYLOAD).enumerate() {
                    encode_video_packet(
                        &mut udp_buf,
                        job.frame_id,
                        job.pts_us,
                        idx as u16,
                        total_chunks as u16,
                        flags,
                        chunk,
                    );
                    let _ = socket.send_to(&udp_buf, target_addr);
                    sent_pkts += 1;

                    if pace_burst && (idx % 16) == 15 {
                        let until = Instant::now() + Duration::from_micros(25);
                        while Instant::now() < until {
                            std::hint::spin_loop();
                        }
                    }
                }

                udp_packets_sent.fetch_add(sent_pkts, Ordering::Relaxed);
                if let Ok(mut guard) = samples_us.lock() {
                    guard.push(send_start.elapsed().as_micros() as u64);
                }
            }
        })
}

fn run_video_loop(
    params: StreamParams,
    stop_flag: Arc<AtomicBool>,
    idr_requested: Arc<AtomicBool>,
) -> Result<()> {
    // Resolución de temporizador de Windows a 1 ms (sin esto, sleep duerme 15.6 ms y caen los FPS)
    let _timer_guard = TimerPrecisionGuard::new();

    // Prioridad alta + MMCSS para que un juego pesado no desplace al streamer
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    let _mmcss_guard = MmcssGuard::enter(w!("Capture"), w!("Pro Audio"), AVRT_PRIORITY_HIGH);

    let target_addr = SocketAddr::new(params.client_ip, params.video_port);
    let socket = UdpSocket::bind("0.0.0.0:0").context("Error creando socket UDP de video")?;
    set_udp_send_buffer(&socket, 2 * 1024 * 1024);

    let sender_samples_us = Arc::new(Mutex::new(Vec::<u64>::with_capacity(128)));
    let sender_udp_packets = Arc::new(AtomicU32::new(0));
    let (tx, rx) = sync_channel::<VideoSendJob>(4);
    let sender_handle = spawn_video_sender_thread(
        socket,
        target_addr,
        rx,
        sender_samples_us.clone(),
        sender_udp_packets.clone(),
    )
    .context("No se pudo iniciar el hilo dedicado de envío UDP")?;

    let mut capturer = DesktopCapturer::new(params.monitor, params.width, params.height, params.fps)?;
    let mut encoder = H264Encoder::new(
        params.width,
        params.height,
        params.fps,
        params.bitrate_kbps,
        params.software_encoder,
        Some(capturer.device()),
    )?;

    let use_gpu_zero_copy = encoder.is_d3d11_aware();
    let mode_label = if use_gpu_zero_copy {
        "GPU-ZeroCopy"
    } else {
        "CPU-NV12"
    };

    if let Some(ref logger) = params.telemetry {
        logger.write_record(&TelemetryRecord::SessionStart {
            ts_ms: unix_time_ms(),
            host_name: params.host_name.clone(),
            client_ip: params.client_ip.to_string(),
            width: params.width,
            height: params.height,
            fps: params.fps,
            bitrate_kbps: params.bitrate_kbps,
            gpu_zero_copy: use_gpu_zero_copy,
        });
    }

    let frame_interval = Duration::from_nanos(1_000_000_000 / params.fps.max(1) as u64);
    let start_instant = Instant::now();
    let mut next_tick = Instant::now();

    let mut last_gpu_tex: Option<ID3D11Texture2D> = None;
    let mut nv12_cpu_buf = if use_gpu_zero_copy {
        Vec::new()
    } else {
        vec![0u8; (params.width * params.height * 3 / 2) as usize]
    };
    let mut has_cpu_frame = false;

    let mut frame_id: u32 = 0;

    // Buffers preasignados por ventana de 1s para cero asignaciones en el hot path
    let mut cap_samples_us: Vec<u64> = Vec::with_capacity(128);
    let mut enc_samples_us: Vec<u64> = Vec::with_capacity(128);
    let mut send_samples_us: Vec<u64> = Vec::with_capacity(128);
    let mut loop_interval_samples_us: Vec<u64> = Vec::with_capacity(128);

    let mut sec_frames: u32 = 0;
    let mut sec_bytes: usize = 0;
    let mut sec_new_frames: u32 = 0;
    let mut sec_reused_frames: u32 = 0;
    let mut sec_dxgi_accum_total: u32 = 0;
    let mut sec_dxgi_accum_max: u32 = 0;
    let mut sec_idr_frames: u32 = 0;
    let mut sec_idr_max_bytes: usize = 0;
    let mut sec_frame_max_bytes: usize = 0;

    let mut sec_window = Instant::now();
    let mut last_iter_at = Instant::now();
    let mut console_ticks: u32 = 0;

    info!(
        "Transmitiendo video {}x{}@{}fps ({} kbps, modo={}) hacia {}",
        params.width, params.height, params.fps, params.bitrate_kbps, mode_label, target_addr
    );

    while !stop_flag.load(Ordering::Relaxed) {
        // Pacing de tasa fija sin deriva (sleep hasta 1.5ms antes + spin-wait fino)
        let now = Instant::now();
        if now < next_tick {
            let wait = next_tick - now;
            if wait > Duration::from_micros(1500) {
                std::thread::sleep(wait - Duration::from_micros(1200));
            }
            while Instant::now() < next_tick {
                std::hint::spin_loop();
            }
        }
        next_tick += frame_interval;
        let iter_now = Instant::now();
        if iter_now > next_tick + frame_interval * 2 {
            next_tick = iter_now;
        }
        let loop_dt_us = iter_now.duration_since(last_iter_at).as_micros() as u64;
        last_iter_at = iter_now;
        if frame_id > 0 {
            loop_interval_samples_us.push(loop_dt_us);
        }

        let force_idr = idr_requested.swap(false, Ordering::Relaxed);
        let pts_us = start_instant.elapsed().as_micros() as u64;

        let cap_start = Instant::now();
        let encoded_frames = if use_gpu_zero_copy {
            match capturer.capture_gpu_nv12(1) {
                Ok(Some((tex, accum))) => {
                    last_gpu_tex = Some(tex);
                    sec_new_frames += 1;
                    sec_dxgi_accum_total = sec_dxgi_accum_total.saturating_add(accum);
                    sec_dxgi_accum_max = sec_dxgi_accum_max.max(accum);
                }
                Ok(None) => {
                    if last_gpu_tex.is_some() {
                        sec_reused_frames += 1;
                    }
                }
                Err(err) => {
                    warn!("Error capturando pantalla DXGI GPU: {:#}", err);
                    idr_requested.store(true, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            }
            cap_samples_us.push(cap_start.elapsed().as_micros() as u64);

            let Some(ref tex) = last_gpu_tex else {
                continue;
            };

            let enc_start = Instant::now();
            let res = encoder.encode_d3d11_nv12(tex, pts_us, force_idr);
            enc_samples_us.push(enc_start.elapsed().as_micros() as u64);
            match res {
                Ok(frames) => frames,
                Err(err) => {
                    warn!("Error codificando frame H.264 (GPU): {}", err);
                    continue;
                }
            }
        } else {
            match capturer.capture_cpu_nv12(1, &mut nv12_cpu_buf) {
                Ok(Some(accum)) => {
                    has_cpu_frame = true;
                    sec_new_frames += 1;
                    sec_dxgi_accum_total = sec_dxgi_accum_total.saturating_add(accum);
                    sec_dxgi_accum_max = sec_dxgi_accum_max.max(accum);
                }
                Ok(None) => {
                    if has_cpu_frame {
                        sec_reused_frames += 1;
                    }
                }
                Err(err) => {
                    warn!("Error capturando pantalla DXGI CPU: {:#}", err);
                    idr_requested.store(true, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            }
            cap_samples_us.push(cap_start.elapsed().as_micros() as u64);

            if !has_cpu_frame {
                continue;
            }

            let enc_start = Instant::now();
            let res = encoder.encode_cpu_nv12(&nv12_cpu_buf, pts_us, force_idr);
            enc_samples_us.push(enc_start.elapsed().as_micros() as u64);
            match res {
                Ok(frames) => frames,
                Err(err) => {
                    warn!("Error codificando frame H.264 (CPU): {}", err);
                    continue;
                }
            }
        };

        for ef in encoded_frames {
            if ef.data.is_empty() {
                continue;
            }
            let frame_len = ef.data.len();
            let total_chunks = frame_len.div_ceil(MAX_VIDEO_PAYLOAD);
            if total_chunks > u16::MAX as usize {
                warn!("Frame demasiado grande ({} bytes), omitido", frame_len);
                continue;
            }

            if ef.is_keyframe {
                sec_idr_frames += 1;
                sec_idr_max_bytes = sec_idr_max_bytes.max(frame_len);
            }
            sec_frames += 1;
            sec_bytes += frame_len;
            sec_frame_max_bytes = sec_frame_max_bytes.max(frame_len);

            let job = VideoSendJob {
                frame_id,
                pts_us: ef.pts_us,
                is_keyframe: ef.is_keyframe,
                has_codec_config: ef.has_codec_config,
                data: ef.data,
            };
            frame_id = frame_id.wrapping_add(1);

            if tx.send(job).is_err() {
                warn!("Hilo de envío UDP cerrado inesperadamente");
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }
        }

        if sec_window.elapsed() >= Duration::from_secs(1) {
            let secs = sec_window.elapsed().as_secs_f64();
            let fps_real = (sec_frames as f64 / secs) as f32;
            let mbps = ((sec_bytes as f64 * 8.0) / (secs * 1_000_000.0)) as f32;
            let frame_kb_avg = if sec_frames > 0 {
                (sec_bytes as f32 / sec_frames as f32) / 1024.0
            } else {
                0.0
            };

            if let Ok(mut guard) = sender_samples_us.lock() {
                std::mem::swap(&mut send_samples_us, &mut *guard);
            }
            let sec_udp_packets = sender_udp_packets.swap(0, Ordering::Relaxed);

            let cap_summary = MetricSummaryMs::from_micros(&mut cap_samples_us);
            let enc_summary = MetricSummaryMs::from_micros(&mut enc_samples_us);
            let send_summary = MetricSummaryMs::from_micros(&mut send_samples_us);
            let loop_summary = MetricSummaryMs::from_micros(&mut loop_interval_samples_us);
            let (gamepad_pps, gamepad_ooo, mouse_pps, idr_client_requests) =
                params.input_counters.take_second_snapshot();

            if let Some(ref logger) = params.telemetry {
                let host_metrics = HostSecondMetrics {
                    fps: (fps_real * 10.0).round() / 10.0,
                    bitrate_mbps: (mbps * 100.0).round() / 100.0,
                    mode: mode_label.to_string(),
                    new_frames: sec_new_frames,
                    reused_frames: sec_reused_frames,
                    dxgi_accumulated_total: sec_dxgi_accum_total,
                    dxgi_accumulated_max: sec_dxgi_accum_max,
                    idr_frames: sec_idr_frames,
                    idr_client_requests,
                    idr_max_kb: ((sec_idr_max_bytes as f32 / 1024.0) * 10.0).round() / 10.0,
                    frame_kb_avg: (frame_kb_avg * 10.0).round() / 10.0,
                    frame_kb_max: ((sec_frame_max_bytes as f32 / 1024.0) * 10.0).round() / 10.0,
                    udp_packets_sent: sec_udp_packets,
                    capture_ms: cap_summary.clone(),
                    encode_ms: enc_summary.clone(),
                    send_ms: send_summary.clone(),
                    loop_interval_ms: loop_summary.clone(),
                    gamepad_pps,
                    gamepad_ooo,
                    mouse_pps,
                    active_controllers: params.input_counters.active_controllers(),
                };
                logger.write_record(&TelemetryRecord::HostTick {
                    ts_ms: unix_time_ms(),
                    elapsed_s: logger.elapsed_s(),
                    host: host_metrics,
                });
            }

            console_ticks += 1;
            if console_ticks % 5 == 0 {
                info!(
                    "Video -> {:.1} FPS | {:.2} Mbps | cap p50/p95 {:.2}/{:.2}ms | enc p50/p95 {:.2}/{:.2}ms | new/reused {}/{} | IDR {} | {}",
                    fps_real,
                    mbps,
                    cap_summary.p50,
                    cap_summary.p95,
                    enc_summary.p50,
                    enc_summary.p95,
                    sec_new_frames,
                    sec_reused_frames,
                    sec_idr_frames,
                    mode_label
                );
            }

            cap_samples_us.clear();
            enc_samples_us.clear();
            send_samples_us.clear();
            loop_interval_samples_us.clear();

            sec_frames = 0;
            sec_bytes = 0;
            sec_new_frames = 0;
            sec_reused_frames = 0;
            sec_dxgi_accum_total = 0;
            sec_dxgi_accum_max = 0;
            sec_idr_frames = 0;
            sec_idr_max_bytes = 0;
            sec_frame_max_bytes = 0;
            sec_window = Instant::now();
        }
    }

    drop(tx);
    let _ = sender_handle.join();
    info!("Transmisión de video detenida para {}", target_addr);
    Ok(())
}

/// Amplía `SO_SNDBUF` en Windows para evitar bloqueos de 85-119ms al enviar keyframes por UDP.
fn set_udp_send_buffer(socket: &UdpSocket, size: i32) {
    use std::os::windows::io::AsRawSocket;

    #[link(name = "ws2_32")]
    extern "system" {
        fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
    }

    const SOL_SOCKET: i32 = 0xFFFF;
    const SO_SNDBUF: i32 = 0x1001;

    let raw = socket.as_raw_socket() as usize;
    let res = unsafe {
        setsockopt(
            raw,
            SOL_SOCKET,
            SO_SNDBUF,
            (&size as *const i32).cast::<u8>(),
            std::mem::size_of::<i32>() as i32,
        )
    };
    if res != 0 {
        warn!("No se pudo ampliar SO_SNDBUF UDP a {} bytes", size);
    }
}

#[cfg(test)]
mod tests {
    use super::should_pace_burst;

    #[test]
    fn pace_burst_only_for_keyframes_or_large_frames() {
        assert!(!should_pace_burst(false, 10));
        assert!(!should_pace_burst(false, 35));
        assert!(!should_pace_burst(false, 47));
        assert!(should_pace_burst(false, 48));
        assert!(should_pace_burst(true, 10));
    }
}
