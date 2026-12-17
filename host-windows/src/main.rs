mod audio;
mod capture;
mod config;
mod discovery;
mod encoder;
mod gamepad;
mod protocol;
mod streamer;
mod telemetry;

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use anyhow::{Context, Result};
use clap::Parser;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::audio::{TARGET_AUDIO_CHANNELS, TARGET_AUDIO_SAMPLE_RATE};
use crate::config::HostConfig;
use crate::discovery::spawn_discovery_thread;
use crate::gamepad::spawn_gamepad_thread;
use crate::protocol::{ClientControlMessage, HostControlMessage};
use crate::streamer::{ActiveStream, StreamParams};
use crate::telemetry::{unix_time_ms, InputTelemetryCounters, TelemetryLogger, TelemetryRecord};

fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = HostConfig::parse();
    crate::streamer::boost_process_priority();
    if config.self_test {
        return run_self_test(&config);
    }
    let shutdown = Arc::new(AtomicBool::new(false));

    let local_ip = detect_local_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "desconocida (revisa ipconfig)".to_string());

    info!("========================================================");
    info!("  SCREENER HOST v0.1.0 — PC Gaming -> Android TV");
    info!("========================================================");
    info!("  Nombre del PC : {}", config.name);
    info!("  IP local Wi-Fi: {}", local_ip);
    info!("  Video objetivo: {}x{} @ {} FPS ({} kbps)", config.width, config.height, config.fps, config.bitrate_kbps);
    info!("  Control TCP   : puerto {}", config.control_port);
    info!("  Mando UDP     : puerto {} (modo virtual: {:?})", config.input_port, config.gamepad);
    info!("  Discovery UDP : puerto {}", config.discovery_port);
    info!("========================================================");

    let _discovery = spawn_discovery_thread(config.clone(), shutdown.clone())
        .context("Error iniciando servicio de descubrimiento LAN")?;

    let input_counters = Arc::new(InputTelemetryCounters::default());
    let gamepad = spawn_gamepad_thread(
        config.input_port,
        config.gamepad,
        shutdown.clone(),
        input_counters.clone(),
    )
    .context("Error iniciando servicio de mando virtual")?;

    let listener = TcpListener::bind(format!("0.0.0.0:{}", config.control_port))
        .with_context(|| format!("No se pudo abrir el puerto TCP {}", config.control_port))?;

    info!(
        "Esperando conexión desde tu TV TCL (Android TV) en {}:{}...",
        local_ip, config.control_port
    );

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                if let Err(err) =
                    handle_client(stream, &config, gamepad.ready, input_counters.clone())
                {
                    warn!("Sesión de cliente terminada con error: {:#}", err);
                }
            }
            Err(err) => {
                error!("Error aceptando conexión TCP: {}", err);
            }
        }
    }

    shutdown.store(true, Ordering::Relaxed);
    let _ = _discovery.join();
    let _ = gamepad.handle.join();
    Ok(())
}

fn handle_client(
    mut stream: TcpStream,
    config: &HostConfig,
    gamepad_ready: bool,
    input_counters: Arc<InputTelemetryCounters>,
) -> Result<()> {
    let peer = stream.peer_addr()?;
    let _ = stream.set_nodelay(true);
    info!("Cliente Android TV conectado desde {}", peer);

    let reader_stream = stream.try_clone()?;
    let mut reader = BufReader::new(reader_stream);
    let mut active_stream: Option<ActiveStream> = None;
    let mut session_telemetry: Option<Arc<TelemetryLogger>> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            info!("Cliente {} desconectado.", peer);
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let msg: ClientControlMessage = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(err) => {
                warn!("Mensaje de control inválido desde {}: {} ({})", peer, trimmed, err);
                send_control(
                    &mut stream,
                    &HostControlMessage::Error {
                        message: format!("JSON inválido: {}", err),
                    },
                )?;
                continue;
            }
        };

        match msg {
            ClientControlMessage::Start {
                video_port,
                audio_port,
                width,
                height,
                fps,
                bitrate_kbps,
            } => {
                if let Some(mut old) = active_stream.take() {
                    old.stop();
                }

                session_telemetry = if config.telemetry {
                    match TelemetryLogger::create(&config.telemetry_dir) {
                        Ok(logger) => {
                            info!("Telemetría activa para sesión: {}", logger.path().display());
                            Some(logger)
                        }
                        Err(err) => {
                            warn!("No se pudo crear archivo de telemetría: {}", err);
                            None
                        }
                    }
                } else {
                    None
                };

                let req_width = width.unwrap_or(config.width).clamp(640, 3840);
                let req_height = height.unwrap_or(config.height).clamp(360, 2160);
                let req_fps = fps.unwrap_or(config.fps).clamp(15, 120);
                let req_bitrate = bitrate_kbps.unwrap_or(config.bitrate_kbps).clamp(2000, 60000);

                let params = StreamParams {
                    host_name: config.name.clone(),
                    client_ip: peer.ip(),
                    video_port,
                    audio_port,
                    width: req_width,
                    height: req_height,
                    fps: req_fps,
                    bitrate_kbps: req_bitrate,
                    monitor: config.monitor,
                    enable_audio: !config.no_audio,
                    software_encoder: config.software_encoder,
                    telemetry: session_telemetry.clone(),
                    input_counters: input_counters.clone(),
                };

                let telemetry_enabled = session_telemetry.is_some();

                match ActiveStream::start(params) {
                    Ok(started) => {
                        active_stream = Some(started);
                        send_control(
                            &mut stream,
                            &HostControlMessage::Started {
                                width: req_width,
                                height: req_height,
                                fps: req_fps,
                                input_port: config.input_port,
                                audio_sample_rate: TARGET_AUDIO_SAMPLE_RATE,
                                audio_channels: TARGET_AUDIO_CHANNELS,
                                gamepad_ready,
                                telemetry_enabled,
                            },
                        )?;
                    }
                    Err(err) => {
                        error!("No se pudo iniciar stream para {}: {:#}", peer, err);
                        send_control(
                            &mut stream,
                            &HostControlMessage::Error {
                                message: format!("Error iniciando stream: {}", err),
                            },
                        )?;
                    }
                }
            }
            ClientControlMessage::RequestIdr => {
                if let Some(ref active) = active_stream {
                    active.request_idr();
                }
            }
            ClientControlMessage::Ping { ts } => {
                send_control(&mut stream, &HostControlMessage::Pong { ts })?;
            }
            ClientControlMessage::Telemetry { stats } => {
                if let Some(ref logger) = session_telemetry {
                    logger.write_record(&TelemetryRecord::ClientTick {
                        ts_ms: unix_time_ms(),
                        elapsed_s: logger.elapsed_s(),
                        client: stats,
                    });
                }
            }
            ClientControlMessage::Stop => {
                info!("Cliente {} solicitó detener la transmisión.", peer);
                if let Some(mut active) = active_stream.take() {
                    active.stop();
                }
                session_telemetry = None;
            }
        }
    }

    if let Some(mut active) = active_stream {
        active.stop();
    }
    Ok(())
}

fn send_control(stream: &mut TcpStream, msg: &HostControlMessage) -> Result<()> {
    let mut json = serde_json::to_string(msg)?;
    json.push('\n');
    stream.write_all(json.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Detecta la IP local de la interfaz de red activa sin enviar tráfico real.
fn detect_local_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr().ok().map(|addr| addr.ip())
}

fn run_self_test(config: &HostConfig) -> Result<()> {
    use std::time::Instant;
    let mut capturer =
        capture::DesktopCapturer::new(config.monitor, config.width, config.height, config.fps)?;
    let mut encoder = encoder::H264Encoder::new(
        config.width,
        config.height,
        config.fps,
        config.bitrate_kbps,
        config.software_encoder,
        Some(capturer.device()),
    )?;

    let gpu_mode = encoder.is_d3d11_aware();
    info!("Self-test iniciado (gpu_zero_copy={})", gpu_mode);

    let mut last_tex = None;
    let mut cpu_buf = Vec::new();
    let mut encoded_count = 0usize;
    let mut total_bytes = 0usize;
    let mut cap_us = 0u64;
    let mut enc_us = 0u64;
    let start = Instant::now();

    for i in 0..30u64 {
        let t0 = Instant::now();
        let pts_us = i * (1_000_000 / config.fps.max(1) as u64);
        let frames = if gpu_mode {
            if let Some((tex, _)) = capturer.capture_gpu_nv12(50)? {
                last_tex = Some(tex);
            }
            cap_us += t0.elapsed().as_micros() as u64;
            let Some(ref tex) = last_tex else {
                continue;
            };
            let t1 = Instant::now();
            let f = encoder.encode_d3d11_nv12(tex, pts_us, i == 0)?;
            enc_us += t1.elapsed().as_micros() as u64;
            f
        } else {
            let _ = capturer.capture_cpu_nv12(50, &mut cpu_buf)?;
            cap_us += t0.elapsed().as_micros() as u64;
            if cpu_buf.is_empty() {
                continue;
            }
            let t1 = Instant::now();
            let f = encoder.encode_cpu_nv12(&cpu_buf, pts_us, i == 0)?;
            enc_us += t1.elapsed().as_micros() as u64;
            f
        };

        for f in frames {
            encoded_count += 1;
            total_bytes += f.data.len();
        }
    }

    info!(
        "Self-test OK: {} frames H.264 ({} KB) en {:.1}ms | avg cap {:.2}ms | avg enc {:.2}ms | modo={}",
        encoded_count,
        total_bytes / 1024,
        start.elapsed().as_secs_f64() * 1000.0,
        (cap_us as f64 / 30.0) / 1000.0,
        (enc_us as f64 / encoded_count.max(1) as f64) / 1000.0,
        if gpu_mode { "GPU-ZeroCopy" } else { "CPU-NV12" }
    );
    Ok(())
}
