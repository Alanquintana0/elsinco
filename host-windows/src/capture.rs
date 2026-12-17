use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

const GPU_RING_SIZE: usize = 3;

struct GpuNv12Converter {
    _video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    _enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    bgra_copy: ID3D11Texture2D,
    input_view: ID3D11VideoProcessorInputView,
    nv12_ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    ring_idx: usize,
    src_width: u32,
    src_height: u32,
    src_format: DXGI_FORMAT,
}

impl GpuNv12Converter {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        src_width: u32,
        src_height: u32,
        src_format: DXGI_FORMAT,
        dst_width: u32,
        dst_height: u32,
        fps: u32,
    ) -> Result<Self> {
        let video_device: ID3D11VideoDevice = device
            .cast()
            .context("La GPU no soporta ID3D11VideoDevice")?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .context("El contexto D3D11 no soporta ID3D11VideoContext")?;

        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            InputWidth: src_width,
            InputHeight: src_height,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            OutputWidth: dst_width,
            OutputHeight: dst_height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };

        let enumerator = unsafe {
            video_device
                .CreateVideoProcessorEnumerator(&content_desc)
                .context("CreateVideoProcessorEnumerator falló")?
        };
        let processor = unsafe {
            video_device
                .CreateVideoProcessor(&enumerator, 0)
                .context("CreateVideoProcessor falló")?
        };

        // Configurar rectángulos exactos de entrada y salida
        let src_rect = RECT {
            left: 0,
            top: 0,
            right: src_width as i32,
            bottom: src_height as i32,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: dst_width as i32,
            bottom: dst_height as i32,
        };
        unsafe {
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst_rect));
        }

        // Textura BGRA interna en VRAM: D3D11 VideoProcessorInputView requiere BindFlags = 0
        let bgra_desc = D3D11_TEXTURE2D_DESC {
            Width: src_width,
            Height: src_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: src_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut bgra_copy = None;
        unsafe {
            device
                .CreateTexture2D(&bgra_desc, None, Some(&mut bgra_copy))
                .with_context(|| {
                    format!(
                        "Error creando textura BGRA VRAM ({}x{}, fmt={:?})",
                        src_width, src_height, src_format
                    )
                })?;
        }
        let bgra_copy = bgra_copy.ok_or_else(|| anyhow!("bgra_copy None"))?;

        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        unsafe {
            video_device
                .CreateVideoProcessorInputView(
                    &bgra_copy,
                    &enumerator,
                    &input_view_desc,
                    Some(&mut input_view),
                )
                .with_context(|| {
                    format!(
                        "CreateVideoProcessorInputView falló ({}x{}, fmt={:?})",
                        src_width, src_height, src_format
                    )
                })?;
        }
        let input_view = input_view.ok_or_else(|| anyhow!("input_view None"))?;

        // Anillo de 3 texturas NV12 en VRAM: BindFlags = RENDER_TARGET (especificación D3D11 VideoProcessorOutputView)
        let nv12_desc = D3D11_TEXTURE2D_DESC {
            Width: dst_width,
            Height: dst_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };

        let mut nv12_ring = Vec::with_capacity(GPU_RING_SIZE);
        for _ in 0..GPU_RING_SIZE {
            let mut tex = None;
            unsafe {
                device
                    .CreateTexture2D(&nv12_desc, None, Some(&mut tex))
                    .context("Error creando textura NV12 en VRAM")?;
            }
            let tex = tex.ok_or_else(|| anyhow!("nv12 tex None"))?;

            let mut out_view = None;
            unsafe {
                video_device
                    .CreateVideoProcessorOutputView(
                        &tex,
                        &enumerator,
                        &out_view_desc,
                        Some(&mut out_view),
                    )
                    .context("CreateVideoProcessorOutputView falló")?;
            }
            let out_view = out_view.ok_or_else(|| anyhow!("out_view None"))?;
            nv12_ring.push((tex, out_view));
        }

        Ok(Self {
            _video_device: video_device,
            video_context,
            _enumerator: enumerator,
            processor,
            bgra_copy,
            input_view,
            nv12_ring,
            ring_idx: 0,
            src_width,
            src_height,
            src_format,
        })
    }

    fn convert(&mut self, context: &ID3D11DeviceContext) -> Result<ID3D11Texture2D> {
        let (ref tex, ref out_view) = self.nv12_ring[self.ring_idx];
        self.ring_idx = (self.ring_idx + 1) % self.nv12_ring.len();

        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            OutputIndex: 0,
            InputFrameOrField: 0,
            PastFrames: 0,
            FutureFrames: 0,
            ppPastSurfaces: std::ptr::null_mut(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(self.input_view.clone())),
            ppFutureSurfaces: std::ptr::null_mut(),
            ppPastSurfacesRight: std::ptr::null_mut(),
            pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
            ppFutureSurfacesRight: std::ptr::null_mut(),
        }];

        let res = unsafe {
            self.video_context
                .VideoProcessorBlt(&self.processor, out_view, 0, &streams)
        };

        // Liberar la referencia COM del ManuallyDrop dentro de streams[0]
        unsafe {
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurface);
            let _ = std::mem::ManuallyDrop::take(&mut streams[0].pInputSurfaceRight);
        }

        res.context("VideoProcessorBlt (BGRA->NV12 GPU) falló")?;
        unsafe { context.Flush() };
        Ok(tex.clone())
    }
}

pub struct DesktopCapturer {
    monitor_index: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output1: IDXGIOutput1,
    duplication: Option<IDXGIOutputDuplication>,
    gpu_converter: Option<GpuNv12Converter>,
    staging: Option<ID3D11Texture2D>,
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
    fps: u32,
    x_map: Vec<usize>,
    y_map: Vec<usize>,
}

impl DesktopCapturer {
    pub fn new(monitor_index: u32, dst_width: u32, dst_height: u32, fps: u32) -> Result<Self> {
        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device = None;
        let mut context = None;

        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;

        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                flags,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("Error inicializando D3D11CreateDevice con soporte de video")?;
        }

        let device = device.ok_or_else(|| anyhow!("D3D11CreateDevice devolvió device None"))?;
        let context = context.ok_or_else(|| anyhow!("D3D11CreateDevice devolvió context None"))?;

        // Habilitar protección multihilo para compartir la GPU con Media Foundation (NVENC/AMF/QSV)
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let dxgi_device: IDXGIDevice = device.cast().context("Error obteniendo IDXGIDevice")?;
        let mut gpu_prio_applied = None;
        for prio in [7i32, 5, 2, 1] {
            if unsafe { dxgi_device.SetGPUThreadPriority(prio) }.is_ok() {
                gpu_prio_applied = Some(prio);
                info!("Prioridad GPU DXGI configurada: {}", prio);
                break;
            }
        }
        if gpu_prio_applied.is_none() {
            let current_prio = unsafe { dxgi_device.GetGPUThreadPriority() }.unwrap_or(0);
            warn!(
                "No se pudo elevar prioridad GPU DXGI (prioridad actual={}; en Windows se requiere ejecutar como Administrador para prioridad > 0)",
                current_prio
            );
        }
        let adapter = unsafe { dxgi_device.GetAdapter().context("Error obteniendo IDXGIAdapter")? };
        let output = unsafe {
            adapter
                .EnumOutputs(monitor_index)
                .with_context(|| format!("No se encontró el monitor con índice {}", monitor_index))?
        };
        let output1: IDXGIOutput1 = output.cast().context("Error obteniendo IDXGIOutput1")?;
        let duplication = unsafe {
            output1
                .DuplicateOutput(&device)
                .context("Error iniciando DXGI Desktop Duplication (DuplicateOutput)")?
        };

        let desc = unsafe { duplication.GetDesc() };
        let src_width = desc.ModeDesc.Width;
        let src_height = desc.ModeDesc.Height;

        info!(
            "Captura DXGI iniciada: monitor {} ({}x{}) -> salida {}x{} @ {}fps",
            monitor_index, src_width, src_height, dst_width, dst_height, fps
        );

        let mut capturer = Self {
            monitor_index,
            device,
            context,
            output1,
            duplication: Some(duplication),
            gpu_converter: None,
            staging: None,
            src_width,
            src_height,
            dst_width,
            dst_height,
            fps,
            x_map: Vec::new(),
            y_map: Vec::new(),
        };
        capturer.rebuild_scale_tables();
        Ok(capturer)
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    fn rebuild_scale_tables(&mut self) {
        let sw = self.src_width.max(1) as usize;
        let sh = self.src_height.max(1) as usize;
        let dw = self.dst_width as usize;
        let dh = self.dst_height as usize;

        self.x_map = (0..dw).map(|x| (x * sw) / dw).collect();
        self.y_map = (0..dh).map(|y| (y * sh) / dh).collect();
    }

    fn recreate_duplication(&mut self) -> Result<()> {
        warn!("DXGI Desktop Duplication perdió acceso; recreando sesión de captura...");
        // Liberar primero la duplicación y recursos previos antes de re-duplicar la salida
        self.duplication = None;
        self.staging = None;
        self.gpu_converter = None;

        let dxgi_device: IDXGIDevice = self
            .device
            .cast()
            .context("Error obteniendo IDXGIDevice al recrear captura")?;
        let adapter = unsafe {
            dxgi_device
                .GetAdapter()
                .context("Error obteniendo IDXGIAdapter al recrear captura")?
        };
        let output = unsafe {
            adapter
                .EnumOutputs(self.monitor_index)
                .with_context(|| format!("No se encontró el monitor {} al recrear", self.monitor_index))?
        };
        self.output1 = output
            .cast()
            .context("Error obteniendo IDXGIOutput1 al recrear captura")?;

        let dup = unsafe {
            self.output1
                .DuplicateOutput(&self.device)
                .context("Error recreando IDXGIOutputDuplication")?
        };
        let desc = unsafe { dup.GetDesc() };
        self.src_width = desc.ModeDesc.Width;
        self.src_height = desc.ModeDesc.Height;
        self.rebuild_scale_tables();
        self.duplication = Some(dup);
        info!(
            "DXGI Desktop Duplication recreado ({}x{})",
            self.src_width, self.src_height
        );
        Ok(())
    }

    fn release_frame(&self) {
        if let Some(ref dup) = self.duplication {
            let _ = unsafe { dup.ReleaseFrame() };
        }
    }

    fn acquire_desktop_texture(&mut self, timeout_ms: u32) -> Result<Option<(ID3D11Texture2D, u32)>> {
        if self.duplication.is_none() {
            self.recreate_duplication()?;
        }

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;

        let acquire_res = {
            let dup = self.duplication.as_ref().unwrap();
            unsafe { dup.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) }
        };

        if let Err(err) = acquire_res {
            let code = err.code();
            if code == DXGI_ERROR_WAIT_TIMEOUT {
                return Ok(None);
            }
            if code != DXGI_ERROR_ACCESS_LOST {
                warn!("AcquireNextFrame devolvió {}; intentando recrear captura...", err);
            }
            self.recreate_duplication()?;
            return Ok(None);
        }

        let Some(res) = resource else {
            self.release_frame();
            return Ok(None);
        };

        match res.cast::<ID3D11Texture2D>() {
            Ok(tex) => Ok(Some((tex, frame_info.AccumulatedFrames))),
            Err(err) => {
                self.release_frame();
                Err(anyhow!("Error convirtiendo recurso DXGI a Texture2D: {}", err))
            }
        }
    }

    /// Captura zero-copy en GPU: copia BGRA en VRAM y convierte BGRA->NV12 en la GPU (<0.2 ms, 0% CPU).
    pub fn capture_gpu_nv12(&mut self, timeout_ms: u32) -> Result<Option<(ID3D11Texture2D, u32)>> {
        let Some((desktop_tex, accumulated_frames)) = self.acquire_desktop_texture(timeout_ms)? else {
            return Ok(None);
        };

        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { desktop_tex.GetDesc(&mut src_desc) };

        let need_rebuild = match self.gpu_converter {
            None => true,
            Some(ref conv) => {
                conv.src_width != src_desc.Width
                    || conv.src_height != src_desc.Height
                    || conv.src_format != src_desc.Format
            }
        };

        if need_rebuild {
            match GpuNv12Converter::new(
                &self.device,
                &self.context,
                src_desc.Width,
                src_desc.Height,
                src_desc.Format,
                self.dst_width,
                self.dst_height,
                self.fps,
            ) {
                Ok(conv) => {
                    self.src_width = src_desc.Width;
                    self.src_height = src_desc.Height;
                    self.gpu_converter = Some(conv);
                }
                Err(err) => {
                    self.release_frame();
                    return Err(err);
                }
            }
        }

        let conv = self.gpu_converter.as_mut().unwrap();
        unsafe {
            // Copia ultra rápida en VRAM y liberación inmediata de DWM/juego
            self.context.CopyResource(&conv.bgra_copy, &desktop_tex);
            if let Some(ref dup) = self.duplication {
                let _ = dup.ReleaseFrame();
            }
        }

        let nv12_tex = conv.convert(&self.context)?;
        Ok(Some((nv12_tex, accumulated_frames)))
    }

    fn ensure_staging(&mut self, src_tex: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src_tex.GetDesc(&mut src_desc) };

        if src_desc.Width != self.src_width || src_desc.Height != self.src_height {
            self.src_width = src_desc.Width;
            self.src_height = src_desc.Height;
            self.staging = None;
            self.rebuild_scale_tables();
        }

        if let Some(ref tex) = self.staging {
            return Ok(tex.clone());
        }

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: src_desc.Width,
            Height: src_desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: src_desc.Format,
            SampleDesc: src_desc.SampleDesc,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };

        let mut staging_tex = None;
        unsafe {
            self.device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))
                .context("Error creando textura staging D3D11")?;
        }
        let staging_tex = staging_tex.ok_or_else(|| anyhow!("CreateTexture2D devolvió None"))?;
        self.staging = Some(staging_tex.clone());
        Ok(staging_tex)
    }

    /// Respaldo CPU optimizado (solo si el codificador no soporta D3D11 zero-copy).
    pub fn capture_cpu_nv12(&mut self, timeout_ms: u32, nv12_out: &mut Vec<u8>) -> Result<Option<u32>> {
        let Some((desktop_tex, accumulated_frames)) = self.acquire_desktop_texture(timeout_ms)? else {
            return Ok(None);
        };

        let staging = match self.ensure_staging(&desktop_tex) {
            Ok(s) => s,
            Err(err) => {
                self.release_frame();
                return Err(err);
            }
        };

        unsafe {
            self.context.CopyResource(&staging, &desktop_tex);
        }
        self.release_frame();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .context("Error mapeando textura staging para lectura CPU")?;
        }

        let row_pitch = mapped.RowPitch as usize;
        let total_bytes = row_pitch * self.src_height as usize;
        let bgra_slice = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, total_bytes) };

        if self.src_width == self.dst_width && self.src_height == self.dst_height {
            bgra_to_nv12_1to1(
                bgra_slice,
                row_pitch,
                self.dst_width as usize,
                self.dst_height as usize,
                nv12_out,
            );
        } else {
            bgra_to_nv12_scaled(
                bgra_slice,
                row_pitch,
                self.dst_width as usize,
                self.dst_height as usize,
                &self.x_map,
                &self.y_map,
                nv12_out,
            );
        }

        unsafe {
            self.context.Unmap(&staging, 0);
        }

        Ok(Some(accumulated_frames))
    }
}

/// Ruta rápida 1:1 sin tablas de escalado (1920x1080 -> 1920x1080).
fn bgra_to_nv12_1to1(bgra: &[u8], row_pitch: usize, w: usize, h: usize, nv12_out: &mut Vec<u8>) {
    let y_plane_size = w * h;
    nv12_out.resize(y_plane_size + y_plane_size / 2, 0);
    let (y_plane, uv_plane) = nv12_out.split_at_mut(y_plane_size);

    for dy in (0..h).step_by(2) {
        let row0 = &bgra[dy * row_pitch..];
        let row1 = &bgra[(dy + 1) * row_pitch..];
        let (y_row0, y_row1) = y_plane[dy * w..(dy + 2) * w].split_at_mut(w);
        let uv_row = &mut uv_plane[(dy / 2) * w..(dy / 2 + 1) * w];

        for dx in (0..w).step_by(2) {
            let p0 = dx * 4;
            let p1 = p0 + 4;

            let b00 = row0[p0] as i32;
            let g00 = row0[p0 + 1] as i32;
            let r00 = row0[p0 + 2] as i32;

            let b01 = row0[p1] as i32;
            let g01 = row0[p1 + 1] as i32;
            let r01 = row0[p1 + 2] as i32;

            let b10 = row1[p0] as i32;
            let g10 = row1[p0 + 1] as i32;
            let r10 = row1[p0 + 2] as i32;

            let b11 = row1[p1] as i32;
            let g11 = row1[p1 + 1] as i32;
            let r11 = row1[p1 + 2] as i32;

            y_row0[dx] = (((47 * r00 + 157 * g00 + 16 * b00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row0[dx + 1] = (((47 * r01 + 157 * g01 + 16 * b01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row1[dx] = (((47 * r10 + 157 * g10 + 16 * b10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row1[dx + 1] = (((47 * r11 + 157 * g11 + 16 * b11 + 128) >> 8) + 16).clamp(16, 235) as u8;

            let r = (r00 + r01 + r10 + r11 + 2) >> 2;
            let g = (g00 + g01 + g10 + g11 + 2) >> 2;
            let b = (b00 + b01 + b10 + b11 + 2) >> 2;

            uv_row[dx] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            uv_row[dx + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
}

fn bgra_to_nv12_scaled(
    bgra: &[u8],
    row_pitch: usize,
    dst_w: usize,
    dst_h: usize,
    x_map: &[usize],
    y_map: &[usize],
    nv12_out: &mut Vec<u8>,
) {
    let y_plane_size = dst_w * dst_h;
    nv12_out.resize(y_plane_size + y_plane_size / 2, 0);
    let (y_plane, uv_plane) = nv12_out.split_at_mut(y_plane_size);

    for dy in 0..dst_h {
        let sy = y_map[dy];
        let src_row = &bgra[sy * row_pitch..];
        let dst_row = &mut y_plane[dy * dst_w..(dy + 1) * dst_w];
        for dx in 0..dst_w {
            let sx = x_map[dx] * 4;
            let b = src_row[sx] as i32;
            let g = src_row[sx + 1] as i32;
            let r = src_row[sx + 2] as i32;
            dst_row[dx] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
        }
    }

    for dy in (0..dst_h).step_by(2) {
        let sy0 = y_map[dy];
        let sy1 = y_map[(dy + 1).min(dst_h - 1)];
        let row0 = &bgra[sy0 * row_pitch..];
        let row1 = &bgra[sy1 * row_pitch..];
        let uv_row = &mut uv_plane[(dy / 2) * dst_w..(dy / 2 + 1) * dst_w];

        for dx in (0..dst_w).step_by(2) {
            let sx0 = x_map[dx] * 4;
            let sx1 = x_map[(dx + 1).min(dst_w - 1)] * 4;
            let b = (row0[sx0] as i32 + row0[sx1] as i32 + row1[sx0] as i32 + row1[sx1] as i32 + 2) >> 2;
            let g = (row0[sx0 + 1] as i32 + row0[sx1 + 1] as i32 + row1[sx0 + 1] as i32 + row1[sx1 + 1] as i32 + 2) >> 2;
            let r = (row0[sx0 + 2] as i32 + row0[sx1 + 2] as i32 + row1[sx0 + 2] as i32 + row1[sx1 + 2] as i32 + 2) >> 2;
            uv_row[dx] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            uv_row[dx + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
}
