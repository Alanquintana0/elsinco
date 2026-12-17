# Screener

**Stream your Windows PC games to your Android TV, Google TV, or Amazon Fire TV over Wi-Fi.**

![Host: Windows 10/11](https://img.shields.io/badge/Host-Windows%2010%2F11-0E0E10?style=flat-square&logo=windows)
![Client: Android TV / Fire TV](https://img.shields.io/badge/Client-Android%20TV%20%2F%20Fire%20TV-0E0E10?style=flat-square&logo=android)
![Video: 1080p 60 FPS](https://img.shields.io/badge/Video-1080p%2060%20FPS-34D399?style=flat-square)
![Controllers: Up to 4 Bluetooth](https://img.shields.io/badge/Gamepads-Up%20to%204%20Bluetooth-F5F5F7?style=flat-square)

Screener lets you play your PC library from the couch at **1080p 60 FPS** with real-time desktop audio and Bluetooth controller support—no extra hardware, accounts, or cloud subscriptions required.

---

## Features

- **1080p 60 FPS Low-Latency Streaming**: Hardware-accelerated video capture and decoding built for smooth local Wi-Fi play.
- **Real-Time PC Audio**: Streams your Windows audio directly to your TV speakers or soundbar.
- **Up to 4 Bluetooth Controllers**: Pair Xbox or PlayStation (DualSense / DualShock) controllers to your TV and play solo or local co-op. Supports emulating either Xbox 360 or DualShock 4 pads on Windows.
- **Built-In Virtual Mouse**: Switch any controller into mouse mode from the couch to click through game launchers, menus, or Windows prompts.
- **TV-Ready Interface**: Clean dark 10-foot UI designed for TV remotes and gamepads, with automatic PC discovery, live LAN ping, quick reconnect, and bitrate presets (`10 / 15 / 25 Mbps`).
- **Session Telemetry (Optional)**: Built-in latency and frame-pacing logs for troubleshooting Wi-Fi or decoder bottlenecks.

---

## Quick Setup

### What You Need
- A **Windows 10 / 11 PC** (hardware H.264 GPU recommended: NVIDIA, AMD, or Intel)
- **[ViGEmBus](https://github.com/nefarius/ViGEmBus/releases)** installed on the PC (for virtual Xbox / DualShock 4 controller support)
- **[Rust](https://rustup.rs/)** installed on the PC (to build the host)
- An **Android TV, Google TV, or Amazon Fire TV** on your home Wi-Fi (5 GHz recommended)

---

### 1. Start the Host on Your PC

1. Install **[ViGEmBus](https://github.com/nefarius/ViGEmBus/releases)** on Windows.
2. Open PowerShell in the project folder and run:
   ```powershell
   .\run-host.ps1
   ```
   *(The first run builds the release binary automatically.)*
3. Allow `screener-host.exe` through **Windows Defender Firewall** on **Private networks** when prompted.

Common options:
```powershell
# Emulate DualShock 4 controllers instead of Xbox 360
.\run-host.ps1 -Gamepad ds4

# Higher default bitrate (20 Mbps)
.\run-host.ps1 -BitrateKbps 20000
```
*(See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for all host CLI flags and configuration details.)*

---

### 2. Install Screener TV on Your TV

**Get the APK:**
- **GitHub Actions**: Open the **Actions** tab → **Build Android TV APK** ([workflow](.github/workflows/build-apk.yml)) and download the `screener-tv-apk` artifact.
- **Build locally**: Open `client-android-tv` in Android Studio and select **Build → Build APK(s)** (or run `gradle assembleDebug` inside `client-android-tv`).

**Install on your TV:**
- **Over Wi-Fi (ADB):**
  1. Enable **ADB Debugging** on your TV:
     - *Android TV / Google TV*: **Settings → System → About → Android TV OS build** (press **OK** 7 times) → **Developer options → USB / Wireless debugging**.
     - *Amazon Fire TV*: **Settings → My Fire TV → About** (click device name 7 times) → **Developer Options → ADB Debugging → ON**.
  2. Check your TV's IP address in **Settings → Network** and run:
     ```powershell
     .\install-tv.ps1 -TvIp <YOUR_TV_IP>
     ```
     Accept the authorization popup on your TV screen if prompted.
- **Via USB Drive**: Copy `app-debug.apk` to a USB drive and install it with a file manager app on your TV.

---

### 3. Pair Controllers & Play

1. Pair your Xbox or PlayStation controller(s) to your TV via **Bluetooth** in TV Settings.
2. *(Recommended)* Turn on **Game Mode** in your TV's picture settings.
3. With `.\run-host.ps1` running on your PC, open **Screener TV** on your TV.
4. Select your PC from the screen (or choose **IP manual** to enter its IP), pick a bitrate (`10 / 15 / 25 Mbps`), and press **A / OK** to connect.

---

## Controller Shortcuts

| Shortcut | Action |
|---|---|
| **LB/L1 + RB/R1 + LT/L2 + RT/R2** *(hold 1s)* | Show / hide live stats overlay |
| **LB/L1 + RB/R1 + LT/L2 + RT/R2** *(tap 4×)* | Toggle **Virtual Mouse** mode for that player |
| **LB/L1 + RB/R1 + View/Create + Menu/Options** | Disconnect and return to the PC selector |
| **TV Remote `Back`** | Disconnect and return to the PC selector |

While **Virtual Mouse** is active: **Left Stick** moves the cursor, **Right Stick** scrolls, **RT/R2** left-clicks, and **LT/L2** right-clicks.

---

## Tips for Smooth Streaming

- **Network**: Keep your TV on **5 GHz Wi-Fi** (or Ethernet) and wire your PC to the router via Ethernet if possible.
- **Bitrate**: Start with **15 Mbps**; switch to **25 Mbps** on strong Wi-Fi or **10 Mbps** if you notice stutters.
- **Fullscreen Games**: If a game shows a black screen in exclusive fullscreen, switch it to **Borderless Windowed** mode.

---

## Documentation & Contributing

Want to understand how Screener works under the hood or help build new features?

- **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)** — Technical architecture, host/client internals, CLI reference, and telemetry diagnostics
- **[docs/protocol.md](docs/protocol.md)** — Hybrid TCP/UDP wire protocol specification
- **[CONTRIBUTING.md](CONTRIBUTING.md)** — Development setup, engineering guidelines, and PR checklist

### Roadmap
- HEVC (H.265) & AV1 video codecs and Opus audio compression
- Wake-on-LAN support from the TV PC selector
- 1440p / 4K / 120 FPS profiles and dynamic resolution matching
- Controller rumble / haptic feedback forwarding
- Linux and macOS host backends
