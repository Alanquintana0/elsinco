# Network Protocol Specification — Screener v1

Screener uses a hybrid **TCP (reliable control plane) + UDP (real-time video, audio, gamepad, and virtual mouse)** protocol designed for minimal latency on local Wi-Fi networks (LAN).

All binary multi-byte fields use **Big-Endian** byte order unless explicitly stated otherwise (e.g., little-endian PCM audio payload).

---

## Default Ports

| Service | Transport | Direction | Default Port |
|---|---|---|---|
| LAN Auto-Discovery | UDP Broadcast | TV → PC → TV | `47999` |
| Session Control | TCP (JSON Lines) | TV ↔ PC | `48000` |
| H.264 Video Stream | UDP | PC → TV | `48001` *(client-configurable)* |
| Gamepad & Mouse Input | UDP | TV → PC | `48002` |
| PCM Audio Stream | UDP | PC → TV | `48003` *(client-configurable)* |

---

## 1. LAN Auto-Discovery (`UDP 47999`)

1. The TV client sends a UDP broadcast datagram to `255.255.255.255:47999` (and interface broadcast addresses) with the exact UTF-8 payload:
   ```text
   SCREENER_DISCOVER_V1
   ```
2. The Windows host replies directly to the sender with a UTF-8 JSON object:
   ```json
   {
     "magic": "SCREENER_HOST_V1",
     "name": "MY-GAMING-PC",
     "control_port": 48000,
     "input_port": 48002,
     "width": 1920,
     "height": 1080,
     "fps": 60
   }
   ```

---

## 2. Control Channel (`TCP 48000`)

Messages are UTF-8 JSON objects terminated by a newline character (`\n`).

### Start Stream (`TV → PC`)
```json
{
  "type": "START",
  "video_port": 48001,
  "audio_port": 48003,
  "width": 1920,
  "height": 1080,
  "fps": 60,
  "bitrate_kbps": 15000
}
```
*(Optional fields `width`, `height`, `fps`, and `bitrate_kbps` default to the host configuration if omitted.)*

### Stream Started (`PC → TV`)
```json
{
  "type": "STARTED",
  "width": 1920,
  "height": 1080,
  "fps": 60,
  "input_port": 48002,
  "audio_sample_rate": 48000,
  "audio_channels": 2,
  "gamepad_ready": true,
  "telemetry_enabled": false
}
```

### Request IDR Keyframe (`TV → PC`)
Sent on decoder startup or when UDP packet loss prevents reassembling a video frame:
```json
{"type":"REQUEST_IDR"}
```

### Latency Probe / Keepalive (`TV ↔ PC`)
```json
{"type":"PING","ts":1734412345678}
{"type":"PONG","ts":1734412345678}
```

### Client Telemetry (`TV → PC`)
Sent once per second when `telemetry_enabled` is `true` in `STARTED`:
```json
{
  "type": "TELEMETRY",
  "stats": {
    "decoded_fps": 60,
    "rx_frames": 60,
    "rx_packets": 130,
    "dropped_frames": 0,
    "dropped_waiting_idr": 0,
    "ooo_packets": 0,
    "idr_requests": 0,
    "rtt_ms": 4.0,
    "rtt_max_ms": 4.0,
    "reassembly_p50_ms": 0.26,
    "reassembly_p95_ms": 0.8,
    "reassembly_max_ms": 1.96,
    "rx_jitter_p95_ms": 3.17,
    "decode_p50_ms": 29.07,
    "decode_p95_ms": 31.45,
    "decode_max_ms": 31.63,
    "render_interval_p50_ms": 16.68,
    "render_interval_p95_ms": 17.62,
    "render_interval_max_ms": 18.07,
    "stutters_gt_25ms": 0,
    "stutters_gt_40ms": 0,
    "decoder_queue_max": 2,
    "audio_rx_packets": 200,
    "audio_seq_gaps": 0,
    "audio_underruns": 1
  }
}
```

### Error (`PC → TV`) & Stop (`TV → PC`)
```json
{"type":"ERROR","message":"Reason string"}
{"type":"STOP"}
```

---

## 3. H.264 Video Packet (`UDP`, Big-Endian, 22-byte Header)

Each H.264 Annex B Access Unit (with `00 00 00 01` start codes) is fragmented into packets carrying up to **`1380`** payload bytes (`1402` total bytes, staying safely below a 1500-byte MTU).

| Offset | Type | Field | Description |
|---|---|---|---|
| `0..2` | `u16` | `magic` | `0x5356` (`"SV"`) |
| `2..6` | `u32` | `frame_id` | Monotonic frame counter |
| `6..14` | `u64` | `pts_us` | Presentation timestamp in microseconds |
| `14..16` | `u16` | `packet_index` | Fragment index (`0..packet_count - 1`) |
| `16..18` | `u16` | `packet_count` | Total fragments for this frame |
| `18` | `u8` | `flags` | Bit 0 (`0x01`): IDR Keyframe; Bit 1 (`0x02`): Contains SPS/PPS config |
| `19` | `u8` | `reserved` | `0` |
| `20..22` | `u16` | `payload_len` | Length of H.264 bytes in this fragment |
| `22..` | `[u8]` | `payload` | H.264 Annex B slice/NALU bytes |

---

## 4. PCM Audio Packet (`UDP`, Big-Endian Header, 16 bytes)

Windows system audio is captured via WASAPI Loopback in **PCM 16-bit signed little-endian (`s16le`), 48 kHz, stereo** format. Each datagram carries ~5 ms (`240` stereo frames = `960` bytes) to avoid fragmentation and keep latency under 10 ms.

| Offset | Type | Field | Description |
|---|---|---|---|
| `0..2` | `u16` | `magic` | `0x5341` (`"SA"`) |
| `2..6` | `u32` | `seq` | Monotonic packet sequence number |
| `6..14` | `u64` | `pts_us` | Timestamp in microseconds |
| `14..16` | `u16` | `payload_len` | Byte length of the PCM payload |
| `16..` | `[u8]` | `payload` | Interleaved `s16le` stereo samples (`L, R, L, R...`) |

---

## 5. Multi-Controller Gamepad Packet (`UDP 48002`, Big-Endian, Fixed 22 bytes)

The TV sends full controller state on every button/axis change and periodically as a keepalive. Stale packets with an older `seq` per controller slot are discarded on the host.

| Offset | Type | Field | Description |
|---|---|---|---|
| `0..2` | `u16` | `magic` | `0x5347` (`"SG"`) |
| `2..6` | `u32` | `seq` | Sequence number |
| `6..8` | `u16` | `buttons` | XInput / ViGEm bitmask (see table below) |
| `8` | `u8` | `left_trigger` | Left trigger `LT / L2` (`0..255`) |
| `9` | `u8` | `right_trigger` | Right trigger `RT / R2` (`0..255`) |
| `10..12` | `i16` | `thumb_lx` | Left stick X (`-32768..32767`, right is positive) |
| `12..14` | `i16` | `thumb_ly` | Left stick Y (`-32768..32767`, up is positive) |
| `14..16` | `i16` | `thumb_rx` | Right stick X (`-32768..32767`, right is positive) |
| `16..18` | `i16` | `thumb_ry` | Right stick Y (`-32768..32767`, up is positive) |
| `18..22` | `u32` | `controller_index` | Player slot index (`0..3`, `MAX_CONTROLLERS = 4`) |

### `buttons` Bitmask

| Bit | Hex | Xbox / DualSense Mapping |
|---|---|---|
| 0 | `0x0001` | D-Pad Up |
| 1 | `0x0002` | D-Pad Down |
| 2 | `0x0004` | D-Pad Left |
| 3 | `0x0008` | D-Pad Right |
| 4 | `0x0010` | Menu / Start / Options |
| 5 | `0x0020` | View / Back / Create |
| 6 | `0x0040` | Left Stick Click (`L3`) |
| 7 | `0x0080` | Right Stick Click (`R3`) |
| 8 | `0x0100` | `LB` / `L1` |
| 9 | `0x0200` | `RB` / `R1` |
| 10 | `0x0400` | Guide / PS Button |
| 11 | `0x0800` | Touchpad Click *(DualSense / DS4)* |
| 12 | `0x1000` | `A` / Cross |
| 13 | `0x2000` | `B` / Circle |
| 14 | `0x4000` | `X` / Square |
| 15 | `0x8000` | `Y` / Triangle |

---

## 6. Virtual Mouse Packet (`UDP 48002`, Big-Endian, Fixed 18 bytes)

Sent when a player enables **Virtual Mouse Mode** on the TV client. Shares UDP port `48002` with gamepad packets, distinguished by `magic`.

| Offset | Type | Field | Description |
|---|---|---|---|
| `0..2` | `u16` | `magic` | `0x534D` (`"SM"`) |
| `2..6` | `u32` | `seq` | Sequence number |
| `6..8` | `u16` | `abs_x` | Normalized absolute X (`0..65535`) |
| `8..10` | `u16` | `abs_y` | Normalized absolute Y (`0..65535`) |
| `10` | `u8` | `buttons` | Bit 0 (`0x01`): Left click; Bit 1 (`0x02`): Right click |
| `11` | `u8` | `flags` | `1` = `move_active` |
| `12..14` | `i16` | `scroll_y` | Vertical wheel delta |
| `14..16` | `i16` | `scroll_x` | Horizontal wheel delta |
| `16..18` | `u16` | `reserved` | `0` |
