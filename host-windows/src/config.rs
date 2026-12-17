use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum GamepadMode {
    /// Emula mando Xbox 360 (XInput, compatible con el 100% de juegos en Windows)
    Xbox,
    /// Emula mando PlayStation DualShock 4 (prompts nativos ✕ ○ □ △ y Touchpad en Steam/Sony)
    Ds4,
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "screener-host",
    about = "Transmite juegos de PC (1080p60 H.264 + Audio + Mando Xbox) a tu Android TV por Wi-Fi"
)]
pub struct HostConfig {
    /// Nombre visible del PC en la pantalla de la TV
    #[arg(long, default_value_t = default_host_name())]
    pub name: String,

    /// Ancho de salida de video (por defecto 1920 para 1080p)
    #[arg(long, default_value_t = 1920)]
    pub width: u32,

    /// Alto de salida de video (por defecto 1080 para 1080p)
    #[arg(long, default_value_t = 1080)]
    pub height: u32,

    /// Cuadros por segundo objetivo
    #[arg(long, default_value_t = 60)]
    pub fps: u32,

    /// Bitrate por defecto en kbps (15000 = 15 Mbps, ideal para 1080p60 en Wi-Fi 5/6)
    #[arg(long, default_value_t = 15_000)]
    pub bitrate_kbps: u32,

    /// Índice del monitor a capturar (0 = principal)
    #[arg(long, default_value_t = 0)]
    pub monitor: u32,

    /// Puerto UDP para auto-descubrimiento LAN
    #[arg(long, default_value_t = 47_999)]
    pub discovery_port: u16,

    /// Puerto TCP para el canal de control
    #[arg(long, default_value_t = 48_000)]
    pub control_port: u16,

    /// Puerto UDP donde se recibe el estado del mando Xbox desde la TV
    #[arg(long, default_value_t = 48_002)]
    pub input_port: u16,

    /// Deshabilitar captura de audio WASAPI
    #[arg(long, default_value_t = false)]
    pub no_audio: bool,

    /// Forzar codificador H.264 por software en lugar de hardware (solo diagnóstico)
    #[arg(long, default_value_t = false)]
    pub software_encoder: bool,

    /// Ejecuta una prueba local rápida de captura DXGI + codificación H.264 (30 frames) y sale
    #[arg(long, default_value_t = false)]
    pub self_test: bool,

    /// Graba telemetría detallada de desarrollo (PC + TV) en archivos JSONL por sesión
    #[arg(long, default_value_t = false)]
    pub telemetry: bool,

    /// Carpeta donde se guardan las sesiones de telemetría JSONL
    #[arg(long, default_value = "telemetry")]
    pub telemetry_dir: String,

    /// Tipo de mando virtual en Windows (xbox = Xbox 360 universal, ds4 = PlayStation DualShock 4)
    #[arg(long, value_enum, default_value_t = GamepadMode::Xbox)]
    pub gamepad: GamepadMode,
}

fn default_host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC-Gaming".to_string())
}
