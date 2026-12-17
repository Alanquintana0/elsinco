use std::net::UdpSocket;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use tracing::{debug, info, warn};

use crate::config::HostConfig;
use crate::protocol::{DiscoveryResponse, DISCOVERY_REQUEST, DISCOVERY_RESPONSE_MAGIC};

pub fn spawn_discovery_thread(
    config: HostConfig,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let bind_addr = format!("0.0.0.0:{}", config.discovery_port);
    let socket = UdpSocket::bind(&bind_addr)?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;

    let response = DiscoveryResponse {
        magic: DISCOVERY_RESPONSE_MAGIC.to_string(),
        name: config.name.clone(),
        control_port: config.control_port,
        input_port: config.input_port,
        width: config.width,
        height: config.height,
        fps: config.fps,
    };
    let response_bytes =
        serde_json::to_vec(&response).expect("DiscoveryResponse siempre serializa a JSON");

    info!(
        "Servicio de auto-descubrimiento LAN escuchando en UDP {}",
        bind_addr
    );

    let handle = std::thread::Builder::new()
        .name("screener-discovery".into())
        .spawn(move || {
            let mut buf = [0u8; 512];
            while !shutdown.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((len, peer)) => {
                        let payload = &buf[..len];
                        if payload == DISCOVERY_REQUEST {
                            debug!("Solicitud de descubrimiento recibida desde {}", peer);
                            if let Err(err) = socket.send_to(&response_bytes, peer) {
                                warn!("Error respondiendo descubrimiento a {}: {}", peer, err);
                            }
                        }
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(e) => {
                        warn!("Error en socket de descubrimiento: {}", e);
                    }
                }
            }
        })?;

    Ok(handle)
}
