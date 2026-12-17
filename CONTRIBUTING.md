# Contributing to Screener

Thank you for your interest in contributing to **Screener**! Whether you are fixing a controller mapping quirk on a specific Android TV device, optimizing GPU capture latency, or improving documentation, your contributions are welcome.

---

## Ways to Contribute

- **Bug Reports**: Report crashes, encoder failures, audio glitches, or controller incompatibilities (please attach telemetry output when reporting stutter or latency issues).
- **Device Compatibility Notes**: Share test results on specific GPUs (NVIDIA, AMD, Intel), TVs (TCL, Sony, Nvidia Shield, Chromecast, Fire TV), and Bluetooth controllers.
- **Code & Features**: Submit pull requests for bug fixes, protocol extensions, codec/transport improvements, or UI refinements.
- **Documentation**: Clarify setup steps, add troubleshooting tips, or improve protocol/architecture docs.

---

## Local Development Setup

### 1. Windows Host (`host-windows`)

- **Requirements**:
  - Windows 10 or Windows 11 (x64)
  - [Rust toolchain](https://rustup.rs/) (`stable`)
  - [ViGEmBus driver](https://github.com/nefarius/ViGEmBus/releases) (optional for building, required for virtual gamepad tests)

- **Build & Test**:
  ```powershell
  # Run unit tests (protocol serialization, telemetry aggregation, etc.)
  cargo test --manifest-path host-windows/Cargo.toml

  # Build release binary
  cargo build --release --manifest-path host-windows/Cargo.toml

  # Verify DXGI Desktop Duplication + Hardware H.264 encoder locally (30 frames)
  .\host-windows\target\release\screener-host.exe --self-test
  ```

### 2. Android TV / Fire TV Client (`client-android-tv`)

- **Requirements**:
  - JDK 17
  - Android SDK 35 (via Android Studio or SDK Manager)
  - Gradle 8.9 (or Android Studio's Gradle integration)

- **Build & Sideload**:
  ```powershell
  # Build the debug APK
  cd client-android-tv
  gradle assembleDebug

  # Install on an Android TV / Fire TV over Wi-Fi ADB
  cd ..
  .\install-tv.ps1 -TvIp <YOUR_TV_IP>
  ```

---

## Engineering Guidelines & Invariants

Please keep these core invariants in mind when making changes:

1. **Keep the Wire Protocol in Lockstep**
   Any change to binary packet layouts or TCP JSON control messages **must** be updated consistently across all three locations:
   - `host-windows/src/protocol.rs` (including roundtrip unit tests)
   - `client-android-tv/app/src/main/java/com/screener/tv/net/Protocol.kt`
   - `docs/protocol.md`

2. **Respect 10-Foot TV UX Rules**
   - Every interactive control in `client-android-tv` must be reachable and clearly highlighted using a TV D-pad or gamepad alone (no touch-only flows).
   - Keep safe overscan margins (`48dp` horizontal / `20–28dp` vertical on 960×540dp TV density) and avoid clipping focus scale animations (`clipChildren="false"`).

3. **Guard Hot Paths Against Latency & Allocations**
   - Avoid per-frame heap allocations, blocking locks, or unnecessary copies inside `capture.rs`, `encoder.rs`, `streamer.rs`, `StreamClient.kt`, and `VideoDecoder.kt`.
   - Measure latency changes before and after your PR using:
     ```powershell
     .\run-host.ps1 -Telemetry
     .\analyze-telemetry.ps1
     ```

4. **Preserve Non-Touchpad & Fallback Controller Paths**
   - Test or verify that `XboxInputMapper.kt` preserves both standard Android keylayouts and the `Generic.kl` Sony fallback used on Fire TV / older Android TV builds.

---

## Submitting a Pull Request

1. Fork the repository and create a descriptive branch (`feat/hevc-support`, `fix/dualsense-firetv-axis`, `docs/setup-guide`).
2. Keep PRs focused on a single concern so they are easy to review.
3. Verify both builds pass before opening your PR:
   - `cargo test --manifest-path host-windows/Cargo.toml`
   - `gradle assembleDebug` inside `client-android-tv` (also checked by [.github/workflows/build-apk.yml](.github/workflows/build-apk.yml)).
4. In your PR description, summarize:
   - **What changed** and **why**
   - **Hardware/OS tested** (GPU model, TV/Fire TV model, controller model)
   - **Before/after telemetry** (if touching capture, encoding, networking, or decoding)

---

## Reporting Performance or Stutter Issues

When opening an issue about frame drops, stutter, or audio glitches, please include:
- Windows GPU & driver version, plus TV/streaming stick model and Wi-Fi band (`5 GHz` / `6 GHz` / Ethernet)
- Output of `screener-host.exe --self-test`
- Summary output from `.\analyze-telemetry.ps1`
