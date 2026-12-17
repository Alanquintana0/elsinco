# Screener Architecture & Engineering Summary

This document explains Screener's end-to-end architecture and summarizes the technical work implemented across the **Windows Host** (`host-windows`) and **Android TV / Fire TV Client** (`client-android-tv`).

---

## 1. System Design & Concurrency Model

Screener avoids monolithic media frameworks in favor of a lean, deterministic pipeline tailored for LAN Wi-Fi streaming:

- **Control Plane (`TCP 48000`)**: Newline-delimited JSON messages coordinate session startup (`START` / `STARTED`), on-demand IDR keyframe recovery (`REQUEST_IDR`), RTT measurement (`PING` / `PONG`), telemetry forwarding (`TELEMETRY`), and clean teardown (`STOP`).
- **Discovery Plane (`UDP 47999`)**: Broadcast probe (`SCREENER_DISCOVER_V1`) and JSON host advertisement (`SCREENER_HOST_V1`) allow the TV client to locate hosts automatically without manual configuration.
- **Media & Input Plane (`UDP 48001–48003`)**: Real-time video, audio, and controller packets travel over raw UDP sockets to avoid head-of-line blocking under Wi-Fi jitter.

---

## 2. Windows Host (`host-windows`, Rust)

The Windows host is implemented as a multi-threaded Rust binary using the `windows` crate (`v0.58`), `vigem-client`, `clap`, `serde`, and `tracing`.

### 2.1 Process & Thread Scheduling (`streamer.rs`)
- Boosts host process priority (`HIGH_PRIORITY_CLASS`) and disables Windows power throttling (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`, `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`) while configuring Multimedia Class Scheduler Service (`AvSetMmThreadCharacteristicsW`) and `timeBeginPeriod` for sub-millisecond frame pacing.

### 2.2 GPU Zero-Copy Capture & Scaling (`capture.rs`)
- **`DesktopCapturer`** initializes a Direct3D 11 device (`D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT`) and binds `IDXGIOutputDuplication` to the selected monitor (`--monitor`).
- **`GpuNv12Converter`** uses `ID3D11VideoDevice` / `ID3D11VideoProcessor` to convert desktop BGRA frames directly into **NV12** textures on the GPU inside a **3-slot ring buffer** (`GPU_RING_SIZE = 3`), eliminating CPU color-conversion overhead.
- Handles `DXGI_ERROR_WAIT_TIMEOUT` by reusing the latest frame to maintain a steady 60 FPS stream and recovers from `DXGI_ERROR_ACCESS_LOST` (e.g., fullscreen transitions or UAC switches).

### 2.3 Hardware H.264 Encoding (`encoder.rs`)
- **`H264Encoder`** enumerates Media Foundation hardware transforms (`MFT_CATEGORY_VIDEO_ENCODER` with `MFT_ENUM_FLAG_HARDWARE`) supporting **NVIDIA NVENC**, **AMD AMF**, and **Intel Quick Sync**.
- When `MF_SA_D3D11_AWARE` is supported, it attaches an `IMFDXGIDeviceManager` (`MFT_MESSAGE_SET_D3D_MANAGER`) so NV12 GPU textures feed directly into the hardware encoder (`GPU zero-copy`).
- Configured for minimum latency: Main Profile (`eAVEncH264VProfile_Main`), CBR rate control (`eAVEncCommonRateControlMode_CBR`), low-latency mode (`CODECAPI_AVLowLatencyMode`), and **0 B-frames** (`CODECAPI_AVEncMPVDefaultBPictureCount`).
- Caches SPS/PPS codec configuration NALUs and honors on-demand `CODECAPI_AVEncVideoForceKeyFrame` requests triggered by client packet loss.
- Automatically falls back to standard/software MFTs (or `--software-encoder`) if hardware initialization fails.

### 2.4 Low-Latency Audio Capture (`audio.rs`)
- **`spawn_audio_thread`** runs a dedicated thread (`THREAD_PRIORITY_ABOVE_NORMAL`) capturing Windows render endpoint audio via **WASAPI Loopback** (`AUDCLNT_STREAMFLAGS_LOOPBACK`).
- Normalizes captured audio to **48 kHz, 2-channel, 16-bit signed PCM** and emits fixed **960-byte (~5 ms)** UDP datagrams (`AUDIO_MAGIC = 0x5341`) to keep packets well below the Ethernet/Wi-Fi MTU and prevent IP fragmentation.

### 2.5 Multi-Gamepad Emulation & Virtual Mouse (`gamepad.rs`)
- Connects to the **ViGEmBus** kernel driver and dynamically manages up to **4 virtual controller slots** (`MAX_CONTROLLERS = 4`).
- Supports two host-selectable virtual device modes (`--gamepad`):
  - `xbox`: Emulates wired **Xbox 360** controllers (`Xbox360Wired`) for universal XInput compatibility.
  - `ds4`: Emulates wired **DualShock 4** controllers (`DualShock4Wired`) for native PlayStation button prompts and touchpad support in Steam/PC titles.
- Drops stale/out-of-order UDP gamepad packets (`seq` tracking) and resets controller state if packets stop arriving.
- Decodes 18-byte **Virtual Mouse** packets (`MOUSE_MAGIC = 0x534D`) and injects absolute pointer coordinates, left/right clicks, and horizontal/vertical wheel scrolling via Win32 `SendInput`.

### 2.6 Discovery, Control & Telemetry (`discovery.rs`, `main.rs`, `protocol.rs`, `telemetry.rs`)
- **`discovery.rs`**: Responds on UDP `47999` with host name, ports, and configured video dimensions/FPS.
- **`main.rs`**: Listens on TCP `48000` for incoming client sessions, spawns/stops `ActiveStream`, bridges client telemetry packets into the session logger, and supports `--self-test` (30-frame local capture + encode benchmark).
- **`telemetry.rs`**: Lock-free/minimal-overhead per-second histogram aggregator (`avg`, `p50`, `p95`, `p99`, `max`) writing `session_start`, `host_tick`, and `client_tick` records to `telemetry/session-<ts>.jsonl`.

---

## 3. Android TV / Fire TV Client (`client-android-tv`, Kotlin)

Target SDK 35, Minimum SDK 24 (Android 7.0+), Leanback + Launcher activity support, zero third-party UI framework bloat.

### 3.1 10-Foot Minimalist Frontend (`MainActivity.kt`, `DotMatrixView.kt`)
- Built around a dark minimalist 10-foot design system (`#0E0E10` canvas, `#141416`–`#202024` container hierarchy, `#F5F5F7` primary highlights, `#FF2D20` accent dot, `#34D399` online indicators, `#27272A` hairline dividers).
- **`DotMatrixView`**: Custom `View` painting a hardware-friendly repeated `BitmapShader` dot grid (`24dp` spacing) with zero per-frame allocations.
- **TV-First Navigation**:
  - Horizontal card carousel (`item_host_card.xml`) with `1.03x` focus scaling (`120ms`, `PathInterpolator(0.2f, 0f, 0f, 1f)`), dynamic elevation, and explicit `nextFocusUpId` / `nextFocusDownId` routing between PC cards and the bitrate/action bar.
  - Displays live LAN discovery RTT (`ms`), online/saved device counts, and an offline quick-reconnect card for the last used PC IP (`SharedPreferences`).
  - Live `InputManager.InputDeviceListener` updates top-bar Bluetooth controller badges in real time (`SIN MANDO`, `XBOX BT`, `PS5 DUALSENSE`, `PS4 DUALSHOCK`, or `N PADS BT`).
  - Built-in **Manual IP Modal** blocking background focus (`FOCUS_BLOCK_DESCENDANTS`) and supporting D-pad Back / `BUTTON_B` dismissal and IME `ACTION_DONE`.

### 3.2 Streaming & Media Pipeline (`StreamActivity.kt`, `StreamClient.kt`, `VideoDecoder.kt`, `AudioPlayer.kt`)
- **`StreamActivity`**: Requests a display mode matching `streamFps` (`preferredDisplayModeId`) to avoid 3:2 pulldown or 30 Hz lock on 4K TVs, keeps the screen awake in immersive fullscreen, and drives both the keepalive loop and the 60 Hz virtual mouse tick.
- **`StreamClient`**: Manages the TCP control socket, UDP video fragment reassembly (`frameId`, `packetIndex`, `packetCount`), jitter/reassembly percentile stats, IDR recovery requests on missing packets, UDP audio receiver, and UDP gamepad/mouse senders.
- **`VideoDecoder`**: Configures Android `MediaCodec` (`video/avc`) directly against the `SurfaceView` surface, waits for the initial IDR keyframe (`waitingForKeyframe`), tracks in-flight decoder queue depth and render pacing (`stuttersGt25Ms`, `stuttersGt40Ms`), and emits per-second `DecoderTelemetry`.
- **`AudioPlayer`**: Uses `AudioTrack` (`USAGE_GAME`, `MODE_STREAM`, `PERFORMANCE_MODE_LOW_LATENCY` on API 26+) with a ~20 ms prebuffer and ~60 ms ring buffer to absorb Wi-Fi jitter while keeping audio tightly synced.

### 3.3 Multi-Controller Input & Virtual Cursor (`MultiGamepadManager.kt`, `XboxInputMapper.kt`, `VirtualCursorView.kt`)
- **`MultiGamepadManager`**: Thread-safe 4-slot device manager that assigns physical Android `InputDevice` IDs to controller indices `0..3`, handles hot-plug/disconnect events, and zeroes out disconnected slots on the host.
- **`XboxInputMapper`**:
  - Standard mapping for Xbox Bluetooth and DualSense devices with kernel keylayouts (`Vendor_054c_Product_0ce6.kl`).
  - Automatic **`usesGenericSonyFallback`** detection for Android TV / Fire TV firmware where Sony controllers fall back to `Generic.kl` (remapping shifted face buttons, `L2/R2` on `AXIS_RX`/`AXIS_RY` `-1..+1`, and `Select`/`Start`).
  - Filters spurious DualSense touchpad mouse/touch events (`isSonyTouchpadEvent`) so accidental touchpad brushes do not steal TV focus.
- **Shortcut & Virtual Mouse Engine**:
  - Holding `LB + RB + LT + RT` for 1 second toggles the corner performance HUD.
  - Tapping `LB + RB + LT + RT` 4× within `2200 ms` toggles **Virtual Mouse Mode** exclusively for the triggering player slot (`mouseOwnerSlot`), rendering `VirtualCursorView` over the video surface while remaining players stay in gamepad mode.

---

## 4. Telemetry & Performance Workflow

When `--telemetry` is enabled on the host (`.\run-host.ps1 -Telemetry`):
1. `host-windows` advertises `telemetry_enabled: true` in the `STARTED` message.
2. Both sides aggregate 1-second windows:
   - **Host**: `capture_ms`, `encode_ms`, `send_ms`, `loop_interval_ms`, DXGI accumulated/reused frames, IDR counts, gamepad PPS/OOO.
   - **Client**: `decoded_fps`, `rx_frames`, `dropped_frames`, `ooo_packets`, `rtt_ms`, `reassembly_*_ms`, `rx_jitter_p95_ms`, `decode_*_ms`, `render_interval_*_ms`, `stutters_gt_25ms`, `audio_underruns`.
3. Running `.\analyze-telemetry.ps1` parses the newest `telemetry/session-*.jsonl` file and prints a complete percentile breakdown to diagnose whether bottlenecks originate in DXGI/NVENC, Wi-Fi packet jitter, or TV `MediaCodec` decoding.

---

## 5. Windows Host CLI & Script Reference

All flags defined in `host-windows/src/config.rs` (plus corresponding `run-host.ps1` parameters):

| Flag (`screener-host.exe`) | `run-host.ps1` Param | Default | Description |
|---|---|---|---|
| `--name <STRING>` | — | `%COMPUTERNAME%` | Display name advertised over LAN discovery |
| `--width <INT>` | `-Width` | `1920` | Output video width |
| `--height <INT>` | `-Height` | `1080` | Output video height |
| `--fps <INT>` | `-Fps` | `60` | Target frame rate |
| `--bitrate-kbps <INT>` | `-BitrateKbps` | `15000` | Default bitrate in kbps (overridden by client `START` message) |
| `--monitor <INT>` | `-Monitor` | `0` | DXGI output monitor index (`0` = primary) |
| `--gamepad <xbox\|ds4>` | `-Gamepad` | `xbox` | Virtual ViGEmBus pad type (`xbox` = Xbox 360, `ds4` = DualShock 4) |
| `--telemetry` | `-Telemetry` | `false` | Record host + client JSONL performance logs in `telemetry/` |
| `--telemetry-dir <PATH>` | — | `telemetry` | Output directory for session `.jsonl` files |
| `--no-audio` | — | `false` | Disable WASAPI loopback audio streaming |
| `--software-encoder` | — | `false` | Force software H.264 MFT (diagnostics only) |
| `--self-test` | — | `false` | Run a 30-frame local DXGI + H.264 benchmark and exit |
| `--discovery-port <PORT>` | — | `47999` | UDP port for LAN discovery |
| `--control-port <PORT>` | — | `48000` | TCP port for session control |
| `--input-port <PORT>` | — | `48002` | UDP port for gamepad & virtual mouse packets |
