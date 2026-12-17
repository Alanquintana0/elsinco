use serde::{Deserialize, Serialize};

use crate::telemetry::ClientSecondMetrics;

pub const DISCOVERY_REQUEST: &[u8] = b"SCREENER_DISCOVER_V1";
pub const DISCOVERY_RESPONSE_MAGIC: &str = "SCREENER_HOST_V1";

pub const VIDEO_MAGIC: u16 = 0x5356; // "SV"
pub const AUDIO_MAGIC: u16 = 0x5341; // "SA"
pub const GAMEPAD_MAGIC: u16 = 0x5347; // "SG"
pub const MOUSE_MAGIC: u16 = 0x534D; // "SM"

pub const VIDEO_HEADER_LEN: usize = 22;
pub const AUDIO_HEADER_LEN: usize = 16;
pub const GAMEPAD_PACKET_LEN: usize = 22;
pub const MOUSE_PACKET_LEN: usize = 18;
pub const MAX_CONTROLLERS: usize = 4;

pub const MOUSE_BTN_LEFT: u8 = 0x01;
pub const MOUSE_BTN_RIGHT: u8 = 0x02;

// Máscara de bits compartida (compatible con XInput / ViGEm + bit 11 reservado para Touchpad PS5)
pub const BTN_DPAD_UP: u16 = 0x0001;
pub const BTN_DPAD_DOWN: u16 = 0x0002;
pub const BTN_DPAD_LEFT: u16 = 0x0004;
pub const BTN_DPAD_RIGHT: u16 = 0x0008;
pub const BTN_START: u16 = 0x0010;
pub const BTN_BACK: u16 = 0x0020;
pub const BTN_L3: u16 = 0x0040;
pub const BTN_R3: u16 = 0x0080;
pub const BTN_LB: u16 = 0x0100;
pub const BTN_RB: u16 = 0x0200;
pub const BTN_GUIDE: u16 = 0x0400;
pub const BTN_TOUCHPAD: u16 = 0x0800;
pub const BTN_A: u16 = 0x1000;
pub const BTN_B: u16 = 0x2000;
pub const BTN_X: u16 = 0x4000;
pub const BTN_Y: u16 = 0x8000;

/// Tamaño máximo del payload de video por datagrama UDP (total 1402 bytes <= 1500 MTU)
pub const MAX_VIDEO_PAYLOAD: usize = 1380;

pub const VIDEO_FLAG_KEYFRAME: u8 = 0x01;
pub const VIDEO_FLAG_CODEC_CONFIG: u8 = 0x02;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryResponse {
    pub magic: String,
    pub name: String,
    pub control_port: u16,
    pub input_port: u16,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ClientControlMessage {
    Start {
        video_port: u16,
        audio_port: u16,
        width: Option<u32>,
        height: Option<u32>,
        fps: Option<u32>,
        bitrate_kbps: Option<u32>,
    },
    RequestIdr,
    Ping {
        ts: u64,
    },
    Telemetry {
        stats: ClientSecondMetrics,
    },
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HostControlMessage {
    Started {
        width: u32,
        height: u32,
        fps: u32,
        input_port: u16,
        audio_sample_rate: u32,
        audio_channels: u16,
        gamepad_ready: bool,
        telemetry_enabled: bool,
    },
    Pong {
        ts: u64,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GamepadPacket {
    pub seq: u32,
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
    pub controller_index: u32,
}

impl GamepadPacket {
    pub fn slot_index(&self) -> Option<usize> {
        (self.controller_index < MAX_CONTROLLERS as u32).then_some(self.controller_index as usize)
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < GAMEPAD_PACKET_LEN {
            return None;
        }
        let magic = u16::from_be_bytes([buf[0], buf[1]]);
        if magic != GAMEPAD_MAGIC {
            return None;
        }
        Some(Self {
            seq: u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]),
            buttons: u16::from_be_bytes([buf[6], buf[7]]),
            left_trigger: buf[8],
            right_trigger: buf[9],
            thumb_lx: i16::from_be_bytes([buf[10], buf[11]]),
            thumb_ly: i16::from_be_bytes([buf[12], buf[13]]),
            thumb_rx: i16::from_be_bytes([buf[14], buf[15]]),
            thumb_ry: i16::from_be_bytes([buf[16], buf[17]]),
            controller_index: u32::from_be_bytes([buf[18], buf[19], buf[20], buf[21]]),
        })
    }

    #[cfg(test)]
    pub fn encode(&self) -> [u8; GAMEPAD_PACKET_LEN] {
        let mut buf = [0u8; GAMEPAD_PACKET_LEN];
        buf[0..2].copy_from_slice(&GAMEPAD_MAGIC.to_be_bytes());
        buf[2..6].copy_from_slice(&self.seq.to_be_bytes());
        buf[6..8].copy_from_slice(&self.buttons.to_be_bytes());
        buf[8] = self.left_trigger;
        buf[9] = self.right_trigger;
        buf[10..12].copy_from_slice(&self.thumb_lx.to_be_bytes());
        buf[12..14].copy_from_slice(&self.thumb_ly.to_be_bytes());
        buf[14..16].copy_from_slice(&self.thumb_rx.to_be_bytes());
        buf[16..18].copy_from_slice(&self.thumb_ry.to_be_bytes());
        buf[18..22].copy_from_slice(&self.controller_index.to_be_bytes());
        buf
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MousePacket {
    pub seq: u32,
    pub abs_x: u16,
    pub abs_y: u16,
    pub buttons: u8,
    pub flags: u8,
    pub scroll_y: i16,
    pub scroll_x: i16,
    pub reserved: u16,
}

impl MousePacket {
    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < MOUSE_PACKET_LEN {
            return None;
        }
        let magic = u16::from_be_bytes([buf[0], buf[1]]);
        if magic != MOUSE_MAGIC {
            return None;
        }
        Some(Self {
            seq: u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]),
            abs_x: u16::from_be_bytes([buf[6], buf[7]]),
            abs_y: u16::from_be_bytes([buf[8], buf[9]]),
            buttons: buf[10],
            flags: buf[11],
            scroll_y: i16::from_be_bytes([buf[12], buf[13]]),
            scroll_x: i16::from_be_bytes([buf[14], buf[15]]),
            reserved: u16::from_be_bytes([buf[16], buf[17]]),
        })
    }

    #[cfg(test)]
    pub fn encode(&self) -> [u8; MOUSE_PACKET_LEN] {
        let mut buf = [0u8; MOUSE_PACKET_LEN];
        buf[0..2].copy_from_slice(&MOUSE_MAGIC.to_be_bytes());
        buf[2..6].copy_from_slice(&self.seq.to_be_bytes());
        buf[6..8].copy_from_slice(&self.abs_x.to_be_bytes());
        buf[8..10].copy_from_slice(&self.abs_y.to_be_bytes());
        buf[10] = self.buttons;
        buf[11] = self.flags;
        buf[12..14].copy_from_slice(&self.scroll_y.to_be_bytes());
        buf[14..16].copy_from_slice(&self.scroll_x.to_be_bytes());
        buf[16..18].copy_from_slice(&self.reserved.to_be_bytes());
        buf
    }
}

pub fn encode_video_packet(
    out: &mut Vec<u8>,
    frame_id: u32,
    pts_us: u64,
    packet_index: u16,
    packet_count: u16,
    flags: u8,
    payload: &[u8],
) {
    out.clear();
    out.reserve(VIDEO_HEADER_LEN + payload.len());
    out.extend_from_slice(&VIDEO_MAGIC.to_be_bytes());
    out.extend_from_slice(&frame_id.to_be_bytes());
    out.extend_from_slice(&pts_us.to_be_bytes());
    out.extend_from_slice(&packet_index.to_be_bytes());
    out.extend_from_slice(&packet_count.to_be_bytes());
    out.push(flags);
    out.push(0u8);
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

pub fn encode_audio_packet(out: &mut Vec<u8>, seq: u32, pts_us: u64, payload: &[u8]) {
    out.clear();
    out.reserve(AUDIO_HEADER_LEN + payload.len());
    out.extend_from_slice(&AUDIO_MAGIC.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&pts_us.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamepad_roundtrip() {
        let pkt = GamepadPacket {
            seq: 42,
            buttons: 0x1001, // A + DPAD_UP
            left_trigger: 128,
            right_trigger: 255,
            thumb_lx: -16000,
            thumb_ly: 32767,
            thumb_rx: 1234,
            thumb_ry: -32768,
            controller_index: 2,
        };
        let bytes = pkt.encode();
        let decoded = GamepadPacket::decode(&bytes).expect("valid gamepad packet");
        assert_eq!(pkt, decoded);
        assert_eq!(decoded.slot_index(), Some(2));
    }

    #[test]
    fn mouse_roundtrip() {
        let pkt = MousePacket {
            seq: 105,
            abs_x: 32768,
            abs_y: 49152,
            buttons: MOUSE_BTN_LEFT | MOUSE_BTN_RIGHT,
            flags: 1,
            scroll_y: -120,
            scroll_x: 60,
            reserved: 0,
        };
        let bytes = pkt.encode();
        let decoded = MousePacket::decode(&bytes).expect("valid mouse packet");
        assert_eq!(pkt, decoded);
    }

    #[test]
    fn video_header_layout() {
        let mut buf = Vec::new();
        let payload = [0x00, 0x00, 0x00, 0x01, 0x65];
        encode_video_packet(&mut buf, 7, 123_456, 0, 3, VIDEO_FLAG_KEYFRAME, &payload);
        assert_eq!(buf.len(), VIDEO_HEADER_LEN + payload.len());
        assert_eq!(&buf[0..2], b"SV");
        assert_eq!(u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]), 7);
        assert_eq!(
            u64::from_be_bytes([
                buf[6], buf[7], buf[8], buf[9], buf[10], buf[11], buf[12], buf[13]
            ]),
            123_456
        );
        assert_eq!(u16::from_be_bytes([buf[14], buf[15]]), 0);
        assert_eq!(u16::from_be_bytes([buf[16], buf[17]]), 3);
        assert_eq!(buf[18], VIDEO_FLAG_KEYFRAME);
        assert_eq!(u16::from_be_bytes([buf[20], buf[21]]), 5);
        assert_eq!(&buf[22..], &payload);
    }

    #[test]
    fn audio_header_layout() {
        let mut buf = Vec::new();
        let pcm = [1u8, 2, 3, 4];
        encode_audio_packet(&mut buf, 99, 555_000, &pcm);
        assert_eq!(buf.len(), AUDIO_HEADER_LEN + pcm.len());
        assert_eq!(&buf[0..2], b"SA");
        assert_eq!(u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]), 99);
        assert_eq!(u16::from_be_bytes([buf[14], buf[15]]), 4);
        assert_eq!(&buf[16..], &pcm);
    }
}
