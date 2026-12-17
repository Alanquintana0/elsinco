use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Resumen estadístico compacto en milisegundos (p50/p95/p99/max) calculado sin bloqueos en la ventana de 1s.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricSummaryMs {
    pub count: usize,
    pub avg: f32,
    pub p50: f32,
    pub p95: f32,
    pub p99: f32,
    pub max: f32,
}

impl MetricSummaryMs {
    pub fn from_micros(samples: &mut Vec<u64>) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_unstable();
        let count = samples.len();
        let sum: u128 = samples.iter().map(|&v| v as u128).sum();
        let avg = (sum as f64 / count as f64) / 1000.0;
        let pct = |p: f64| -> f32 {
            let idx = (((count - 1) as f64) * p).round() as usize;
            (samples[idx.min(count - 1)] as f64 / 1000.0) as f32
        };
        Self {
            count,
            avg: round2(avg as f32),
            p50: round2(pct(0.50)),
            p95: round2(pct(0.95)),
            p99: round2(pct(0.99)),
            max: round2((samples[count - 1] as f64 / 1000.0) as f32),
        }
    }
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// Métricas por segundo del lado Windows Host (captura DXGI, NVENC, pacing UDP).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostSecondMetrics {
    pub fps: f32,
    pub bitrate_mbps: f32,
    pub mode: String,
    pub new_frames: u32,
    pub reused_frames: u32,
    pub dxgi_accumulated_total: u32,
    pub dxgi_accumulated_max: u32,
    pub idr_frames: u32,
    pub idr_client_requests: u32,
    pub idr_max_kb: f32,
    pub frame_kb_avg: f32,
    pub frame_kb_max: f32,
    pub udp_packets_sent: u32,
    pub capture_ms: MetricSummaryMs,
    pub encode_ms: MetricSummaryMs,
    pub send_ms: MetricSummaryMs,
    pub loop_interval_ms: MetricSummaryMs,
    pub gamepad_pps: u32,
    pub gamepad_ooo: u32,
    pub mouse_pps: u32,
    #[serde(default)]
    pub active_controllers: u32,
}

/// Métricas por segundo reportadas por la TV TCL (Android TV) a través del canal TCP.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSecondMetrics {
    pub decoded_fps: u32,
    pub rx_frames: u32,
    pub rx_packets: u32,
    pub dropped_frames: u32,
    pub dropped_waiting_idr: u32,
    pub ooo_packets: u32,
    pub idr_requests: u32,
    pub rtt_ms: f32,
    pub rtt_max_ms: f32,
    pub reassembly_p50_ms: f32,
    pub reassembly_p95_ms: f32,
    pub reassembly_max_ms: f32,
    pub rx_jitter_p95_ms: f32,
    pub decode_p50_ms: f32,
    pub decode_p95_ms: f32,
    pub decode_max_ms: f32,
    pub render_interval_p50_ms: f32,
    pub render_interval_p95_ms: f32,
    pub render_interval_max_ms: f32,
    pub stutters_gt_25ms: u32,
    pub stutters_gt_40ms: u32,
    pub decoder_queue_max: u32,
    pub audio_rx_packets: u32,
    pub audio_seq_gaps: u32,
    pub audio_underruns: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TelemetryRecord {
    SessionStart {
        ts_ms: u64,
        host_name: String,
        client_ip: String,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        gpu_zero_copy: bool,
    },
    HostTick {
        ts_ms: u64,
        elapsed_s: u64,
        host: HostSecondMetrics,
    },
    ClientTick {
        ts_ms: u64,
        elapsed_s: u64,
        client: ClientSecondMetrics,
    },
}

/// Contadores atómicos compartidos con el hilo de entrada (mando/mouse) para evitar mutex en el hot path.
#[derive(Default)]
pub struct InputTelemetryCounters {
    pub gamepad_packets: AtomicU32,
    pub gamepad_ooo: AtomicU32,
    pub mouse_packets: AtomicU32,
    pub client_idr_requests: AtomicU32,
    pub active_controllers: AtomicU32,
}

impl InputTelemetryCounters {
    pub fn active_controllers(&self) -> u32 {
        self.active_controllers.load(Ordering::Relaxed)
    }

    pub fn take_second_snapshot(&self) -> (u32, u32, u32, u32) {
        (
            self.gamepad_packets.swap(0, Ordering::Relaxed),
            self.gamepad_ooo.swap(0, Ordering::Relaxed),
            self.mouse_packets.swap(0, Ordering::Relaxed),
            self.client_idr_requests.swap(0, Ordering::Relaxed),
        )
    }
}

pub struct TelemetryLogger {
    writer: Mutex<BufWriter<File>>,
    path: PathBuf,
    started_at_ms: u64,
}

impl TelemetryLogger {
    pub fn create(dir: &str) -> std::io::Result<Arc<Self>> {
        fs::create_dir_all(dir)?;
        let now_ms = unix_time_ms();
        let file_name = format!("session-{}.jsonl", now_ms / 1000);
        let path = PathBuf::from(dir).join(file_name);
        let file = File::create(&path)?;
        info!("Telemetría de sesión grabando en {}", path.display());
        Ok(Arc::new(Self {
            writer: Mutex::new(BufWriter::new(file)),
            path,
            started_at_ms: now_ms,
        }))
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn elapsed_s(&self) -> u64 {
        unix_time_ms().saturating_sub(self.started_at_ms) / 1000
    }

    pub fn write_record(&self, rec: &TelemetryRecord) {
        let Ok(line) = serde_json::to_string(rec) else {
            return;
        };
        if let Ok(mut guard) = self.writer.lock() {
            if let Err(err) = writeln!(guard, "{}", line) {
                warn!("Error escribiendo registro de telemetría: {}", err);
                return;
            }
            let _ = guard.flush();
        }
    }
}

pub fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_summary_percentiles() {
        let mut samples = vec![10_000, 16_000, 17_000, 16_500, 33_000];
        let summary = MetricSummaryMs::from_micros(&mut samples);
        assert_eq!(summary.count, 5);
        assert_eq!(summary.p50, 16.5);
        assert_eq!(summary.max, 33.0);
    }
}
