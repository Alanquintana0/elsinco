use anyhow::{anyhow, Context, Result};
use tracing::{debug, info, warn};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_Main, ICodecAPI, IMFActivate,
    IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFMediaType, IMFSample,
    IMFTransform, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFStartup, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, CODECAPI_AVEncCommonBufferSize,
    CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformHaveOutput, METransformNeedInput,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFMediaType_Video,
    MFSTARTUP_NOSOCKET, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE,
    MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub is_keyframe: bool,
    pub has_codec_config: bool,
}

pub struct H264Encoder {
    transform: IMFTransform,
    codec_api: Option<ICodecAPI>,
    event_gen: Option<IMFMediaEventGenerator>,
    _dxgi_manager: Option<IMFDXGIDeviceManager>,
    d3d11_aware: bool,
    is_async: bool,
    provides_samples: bool,
    output_buffer_size: u32,
    width: u32,
    height: u32,
    fps: u32,
    cached_sps_pps: Vec<u8>,
}

impl H264Encoder {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        force_software: bool,
        d3d_device: Option<&ID3D11Device>,
    ) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).context("MFStartup falló")?;
        }

        if !force_software {
            match Self::try_create(width, height, fps, bitrate_kbps, true, d3d_device) {
                Ok(enc) => {
                    info!(
                        "Codificador H.264 HARDWARE listo: {}x{}@{}fps {} kbps (GPU zero-copy: {}, 0 B-frames)",
                        width, height, fps, bitrate_kbps, enc.d3d11_aware
                    );
                    return Ok(enc);
                }
                Err(err) => {
                    warn!(
                        "No se pudo inicializar codificador H.264 por hardware ({}). Probando codificador estándar...",
                        err
                    );
                }
            }
        }

        let enc = Self::try_create(width, height, fps, bitrate_kbps, false, None)
            .context("No se encontró ningún codificador H.264 compatible en Media Foundation")?;
        info!(
            "Codificador H.264 estándar listo: {}x{}@{}fps {} kbps (0 B-frames)",
            width, height, fps, bitrate_kbps
        );
        Ok(enc)
    }

    pub fn is_d3d11_aware(&self) -> bool {
        self.d3d11_aware
    }

    fn try_create(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        hardware_only: bool,
        d3d_device: Option<&ID3D11Device>,
    ) -> Result<Self> {
        let output_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };

        let flags = if hardware_only {
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
        } else {
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER
        };

        let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;

        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output_info),
                &mut activates_ptr,
                &mut count,
            )
            .context("MFTEnumEx falló")?;
        }

        if count == 0 || activates_ptr.is_null() {
            return Err(anyhow!(
                "MFTEnumEx no devolvió codificadores H.264 (hardware_only={})",
                hardware_only
            ));
        }

        let activates = unsafe { std::slice::from_raw_parts(activates_ptr, count as usize) };
        let mut last_err = anyhow!("Ningún codificador pudo inicializarse");

        for activate_opt in activates {
            if let Some(activate) = activate_opt {
                match Self::init_from_activate(activate, width, height, fps, bitrate_kbps, d3d_device) {
                    Ok(enc) => {
                        unsafe { CoTaskMemFree(Some(activates_ptr as *const _)) };
                        return Ok(enc);
                    }
                    Err(err) => {
                        debug!("Codificador MFT descartado: {}", err);
                        last_err = err;
                    }
                }
            }
        }

        unsafe { CoTaskMemFree(Some(activates_ptr as *const _)) };
        Err(last_err)
    }

    fn init_from_activate(
        activate: &IMFActivate,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        d3d_device: Option<&ID3D11Device>,
    ) -> Result<Self> {
        let transform: IMFTransform = unsafe {
            activate
                .ActivateObject()
                .context("ActivateObject de IMFTransform falló")?
        };

        let mut is_async = false;
        let mut supports_d3d11 = false;
        if let Ok(attrs) = unsafe { transform.GetAttributes() } {
            if let Ok(async_flag) = unsafe { attrs.GetUINT32(&MF_TRANSFORM_ASYNC) } {
                if async_flag != 0 {
                    is_async = true;
                    unsafe {
                        attrs
                            .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                            .context("No se pudo desbloquear MFT asíncrono")?;
                    }
                }
            }
            if let Ok(d3d_flag) = unsafe { attrs.GetUINT32(&MF_SA_D3D11_AWARE) } {
                supports_d3d11 = d3d_flag != 0;
            }
        }

        // Enlazar IMFDXGIDeviceManager para codificación zero-copy directa desde VRAM (NVENC/AMF/QSV)
        let mut dxgi_manager = None;
        let mut d3d11_aware = false;
        if supports_d3d11 {
            if let Some(dev) = d3d_device {
                let mut reset_token: u32 = 0;
                let mut mgr_opt: Option<IMFDXGIDeviceManager> = None;
                let mgr_res = unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr_opt) };
                if mgr_res.is_ok() {
                    if let Some(mgr) = mgr_opt {
                        let reset_ok = unsafe { mgr.ResetDevice(dev, reset_token).is_ok() };
                        if reset_ok {
                            let msg_ok = unsafe {
                                transform
                                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)
                                    .is_ok()
                            };
                            if msg_ok {
                                d3d11_aware = true;
                                dxgi_manager = Some(mgr);
                            }
                        }
                    }
                }
            }
        }

        let event_gen = if is_async {
            Some(
                transform
                    .cast::<IMFMediaEventGenerator>()
                    .context("MFT asíncrono sin IMFMediaEventGenerator")?,
            )
        } else {
            None
        };

        let codec_api = transform.cast::<ICodecAPI>().ok();
        if let Some(ref api) = codec_api {
            configure_codec_api(api, bitrate_kbps, fps);
        }

        // 1) Tipo de salida: H.264
        let out_type = create_h264_output_type(width, height, fps, bitrate_kbps)?;
        unsafe {
            transform
                .SetOutputType(0, &out_type, 0)
                .context("SetOutputType(H264) falló")?;
        }

        // 2) Tipo de entrada: NV12
        let in_type = create_nv12_input_type(width, height, fps)?;
        unsafe {
            transform
                .SetInputType(0, &in_type, 0)
                .context("SetInputType(NV12) falló")?;
        }

        // Re-aplicar configuración baja latencia tras SetInputType/SetOutputType (algunos drivers NVENC la resetean)
        if let Some(ref api) = codec_api {
            configure_codec_api(api, bitrate_kbps, fps);
        }

        let out_stream_info = unsafe {
            transform
                .GetOutputStreamInfo(0)
                .context("GetOutputStreamInfo falló")?
        };
        let provides_samples =
            (out_stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;
        let output_buffer_size = out_stream_info.cbSize.max(512 * 1024);

        unsafe {
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }

        Ok(Self {
            transform,
            codec_api,
            event_gen,
            _dxgi_manager: dxgi_manager,
            d3d11_aware,
            is_async,
            provides_samples,
            output_buffer_size,
            width,
            height,
            fps,
            cached_sps_pps: Vec::new(),
        })
    }

    /// Codifica directamente desde una textura NV12 en VRAM (zero-copy GPU -> NVENC).
    pub fn encode_d3d11_nv12(
        &mut self,
        texture: &ID3D11Texture2D,
        pts_us: u64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>> {
        if force_keyframe {
            self.trigger_force_keyframe();
        }
        let sample = create_d3d11_sample(texture, pts_us, self.fps)?;
        self.encode_sample(&sample, pts_us)
    }

    /// Codifica desde un buffer NV12 en memoria CPU (respaldo).
    pub fn encode_cpu_nv12(
        &mut self,
        nv12: &[u8],
        pts_us: u64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>> {
        let expected_size = (self.width * self.height * 3 / 2) as usize;
        if nv12.len() < expected_size {
            return Err(anyhow!(
                "Buffer NV12 insuficiente: {} < {}",
                nv12.len(),
                expected_size
            ));
        }

        if force_keyframe {
            self.trigger_force_keyframe();
        }

        let sample = create_cpu_nv12_sample(nv12, pts_us, self.fps)?;
        self.encode_sample(&sample, pts_us)
    }

    fn trigger_force_keyframe(&self) {
        if let Some(ref api) = self.codec_api {
            let val = VARIANT::from(1u32);
            let _ = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &val) };
        }
    }

    fn encode_sample(&mut self, sample: &IMFSample, pts_us: u64) -> Result<Vec<EncodedFrame>> {
        let mut results = Vec::with_capacity(2);
        if self.is_async {
            self.process_async(sample, pts_us, &mut results)?;
        } else {
            self.process_sync(sample, pts_us, &mut results)?;
        }
        Ok(results)
    }

    fn process_sync(
        &mut self,
        sample: &IMFSample,
        fallback_pts_us: u64,
        out_frames: &mut Vec<EncodedFrame>,
    ) -> Result<()> {
        unsafe {
            self.transform
                .ProcessInput(0, sample, 0)
                .context("ProcessInput (sync) falló")?;
        }

        loop {
            match self.pull_output(fallback_pts_us)? {
                PullResult::Frame(frame) => out_frames.push(frame),
                PullResult::NeedMoreInput => break,
                PullResult::StreamChange => {
                    self.handle_stream_change()?;
                }
            }
        }
        Ok(())
    }

    fn process_async(
        &mut self,
        sample: &IMFSample,
        fallback_pts_us: u64,
        out_frames: &mut Vec<EncodedFrame>,
    ) -> Result<()> {
        let event_gen = self
            .event_gen
            .as_ref()
            .ok_or_else(|| anyhow!("Falta IMFMediaEventGenerator en MFT asíncrono"))?
            .clone();

        let mut input_sent = false;

        for _ in 0..16 {
            let event = unsafe {
                event_gen
                    .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))
                    .context("GetEvent en MFT asíncrono falló")?
            };
            let event_type = unsafe { event.GetType().context("GetType de evento MFT falló")? };

            if event_type == METransformNeedInput.0 as u32 {
                if !input_sent {
                    unsafe {
                        self.transform
                            .ProcessInput(0, sample, 0)
                            .context("ProcessInput (async) falló")?;
                    }
                    input_sent = true;
                } else {
                    break;
                }
            } else if event_type == METransformHaveOutput.0 as u32 {
                match self.pull_output(fallback_pts_us)? {
                    PullResult::Frame(frame) => {
                        out_frames.push(frame);
                        if input_sent {
                            break;
                        }
                    }
                    PullResult::StreamChange => {
                        self.handle_stream_change()?;
                    }
                    PullResult::NeedMoreInput => {}
                }
            }
        }

        Ok(())
    }

    fn handle_stream_change(&mut self) -> Result<()> {
        let new_type = unsafe {
            self.transform
                .GetOutputAvailableType(0, 0)
                .context("GetOutputAvailableType falló tras StreamChange")?
        };
        unsafe {
            self.transform
                .SetOutputType(0, &new_type, 0)
                .context("SetOutputType falló tras StreamChange")?;
        }
        let info = unsafe { self.transform.GetOutputStreamInfo(0)? };
        self.provides_samples =
            (info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;
        self.output_buffer_size = info.cbSize.max(512 * 1024);
        Ok(())
    }

    fn pull_output(&mut self, fallback_pts_us: u64) -> Result<PullResult> {
        let provided_sample = if self.provides_samples {
            None
        } else {
            let s = unsafe { MFCreateSample().context("MFCreateSample (output) falló")? };
            let b = unsafe {
                MFCreateMemoryBuffer(self.output_buffer_size)
                    .context("MFCreateMemoryBuffer (output) falló")?
            };
            unsafe { s.AddBuffer(&b)? };
            Some(s)
        };

        let mut output_buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: std::mem::ManuallyDrop::new(provided_sample),
            dwStatus: 0,
            pEvents: std::mem::ManuallyDrop::new(None),
        }];
        let mut status: u32 = 0;

        let res = unsafe {
            self.transform
                .ProcessOutput(0, &mut output_buffers, &mut status)
        };

        let out_sample = unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pSample) };
        let _events = unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pEvents) };

        if let Err(err) = res {
            let code = err.code();
            if code == MF_E_TRANSFORM_NEED_MORE_INPUT {
                return Ok(PullResult::NeedMoreInput);
            }
            if code == MF_E_TRANSFORM_STREAM_CHANGE {
                return Ok(PullResult::StreamChange);
            }
            return Err(anyhow!("ProcessOutput falló: {}", err));
        }

        let Some(sample) = out_sample else {
            return Ok(PullResult::NeedMoreInput);
        };

        let pts_us = unsafe { sample.GetSampleTime() }
            .map(|t| (t.max(0) as u64) / 10)
            .unwrap_or(fallback_pts_us);

        let buffer: IMFMediaBuffer = unsafe {
            sample
                .ConvertToContiguousBuffer()
                .context("ConvertToContiguousBuffer falló")?
        };

        let raw_bytes = unsafe {
            let mut ptr = std::ptr::null_mut();
            let mut cur_len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut cur_len))?;
            let slice = std::slice::from_raw_parts(ptr, cur_len as usize).to_vec();
            let _ = buffer.Unlock();
            slice
        };

        if raw_bytes.is_empty() {
            return Ok(PullResult::NeedMoreInput);
        }

        let frame = self.postprocess_annex_b(raw_bytes, pts_us);
        Ok(PullResult::Frame(frame))
    }

    fn postprocess_annex_b(&mut self, raw: Vec<u8>, pts_us: u64) -> EncodedFrame {
        let nals = parse_annex_b_nals(&raw);
        let mut has_sps = false;
        let mut has_pps = false;
        let mut is_keyframe = false;
        let mut sps_pps_buf = Vec::new();

        for (start, end, nal_type) in &nals {
            match *nal_type {
                7 => {
                    has_sps = true;
                    sps_pps_buf.extend_from_slice(&raw[*start..*end]);
                }
                8 => {
                    has_pps = true;
                    sps_pps_buf.extend_from_slice(&raw[*start..*end]);
                }
                5 => {
                    is_keyframe = true;
                }
                _ => {}
            }
        }

        if has_sps && has_pps {
            self.cached_sps_pps = sps_pps_buf;
        }

        let mut has_codec_config = has_sps && has_pps;
        let data = if is_keyframe && !has_codec_config && !self.cached_sps_pps.is_empty() {
            let mut combined = Vec::with_capacity(self.cached_sps_pps.len() + raw.len());
            combined.extend_from_slice(&self.cached_sps_pps);
            combined.extend_from_slice(&raw);
            has_codec_config = true;
            combined
        } else {
            raw
        };

        EncodedFrame {
            data,
            pts_us,
            is_keyframe,
            has_codec_config,
        }
    }
}

enum PullResult {
    Frame(EncodedFrame),
    NeedMoreInput,
    StreamChange,
}

fn configure_codec_api(api: &ICodecAPI, bitrate_kbps: u32, fps: u32) {
    let set = |guid: &GUID, val: VARIANT| {
        let _ = unsafe { api.SetValue(guid, &val) };
    };
    let bitrate_bps = bitrate_kbps.saturating_mul(1000);
    let max_bitrate_bps = (bitrate_kbps as u64 * 1100).min(u32::MAX as u64) as u32;
    // Buffer VBV estricto para evitar picos de frame (280-355 KB) sobre Wi-Fi
    let vbv_buffer_bytes = (bitrate_bps / 64).clamp(64 * 1024, 220 * 1024);

    set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
    // CRÍTICO para Android TV: 0 B-frames evita reordenamiento y los "OMX_VDEC: frame dropped"
    set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
    set(
        &CODECAPI_AVEncCommonRateControlMode,
        VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
    );
    set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate_bps));
    set(&CODECAPI_AVEncCommonMaxBitRate, VARIANT::from(max_bitrate_bps));
    set(&CODECAPI_AVEncCommonBufferSize, VARIANT::from(vbv_buffer_bytes));
    // GOP largo (60s): evita ráfagas periódicas de keyframes; REQUEST_IDR recupera pérdidas en 200ms
    set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps.saturating_mul(60)));
    set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(0u32));
}

fn pack_u64(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

fn create_h264_output_type(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
) -> Result<IMFMediaType> {
    let mt = unsafe { MFCreateMediaType().context("MFCreateMediaType (H264) falló")? };
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        mt.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_kbps.saturating_mul(1000))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
        mt.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
    }
    Ok(mt)
}

fn create_nv12_input_type(width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    let mt = unsafe { MFCreateMediaType().context("MFCreateMediaType (NV12) falló")? };
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))?;
    }
    Ok(mt)
}

fn create_d3d11_sample(texture: &ID3D11Texture2D, pts_us: u64, fps: u32) -> Result<IMFSample> {
    let sample = unsafe { MFCreateSample().context("MFCreateSample (D3D11) falló")? };
    let buffer = unsafe {
        MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)
            .context("MFCreateDXGISurfaceBuffer falló")?
    };
    unsafe {
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime((pts_us * 10) as i64)?;
        sample.SetSampleDuration((10_000_000 / fps.max(1)) as i64)?;
    }
    Ok(sample)
}

fn create_cpu_nv12_sample(nv12: &[u8], pts_us: u64, fps: u32) -> Result<IMFSample> {
    let sample = unsafe { MFCreateSample().context("MFCreateSample (CPU) falló")? };
    let buffer =
        unsafe { MFCreateMemoryBuffer(nv12.len() as u32).context("MFCreateMemoryBuffer falló")? };

    unsafe {
        let mut ptr = std::ptr::null_mut();
        buffer.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, nv12.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(nv12.len() as u32)?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime((pts_us * 10) as i64)?;
        sample.SetSampleDuration((10_000_000 / fps.max(1)) as i64)?;
    }

    Ok(sample)
}

pub fn parse_annex_b_nals(data: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, 3));
                i += 3;
                continue;
            } else if i + 4 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }

    let mut result = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (start, prefix_len) = starts[idx];
        let end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if start + prefix_len < end {
            let nal_type = data[start + prefix_len] & 0x1F;
            result.push((start, end, nal_type));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sps_pps_idr_nals() {
        let stream = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E,
            0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80,
            0, 0, 1, 0x65, 0x88, 0x84,
        ];
        let nals = parse_annex_b_nals(&stream);
        assert_eq!(nals.len(), 3);
        assert_eq!(nals[0], (0, 8, 7));
        assert_eq!(nals[1], (8, 16, 8));
        assert_eq!(nals[2], (16, 22, 5));
    }
}
