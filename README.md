<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="soundcard/assets/brand/logo-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="soundcard/assets/brand/logo-horizontal-light.svg">
    <img alt="SONAIRE by BenniX" src="soundcard/assets/brand/logo-horizontal-dark.svg" width="420">
  </picture>
</p>

<h3 align="center">100% Native Rust Studio Acoustic Core · Multi-Platform Virtual Mic · Ad-Free Karaoke Stage</h3>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Edition-3.0%20(v3.0.0)-CEAE78?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Core" src="https://img.shields.io/badge/Core-100%25%20Pure%20Rust%20SIMD-22C55E?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Latency" src="https://img.shields.io/badge/Latency-10%20ms%20%C2%B7%200%25%20GPU-3B82F6?style=for-the-badge&labelColor=0F0E0E">
  <img alt="License" src="https://img.shields.io/badge/License-All%20Rights%20Reserved-DC2626?style=for-the-badge&labelColor=0F0E0E">
</p>

---

**SONAIRE by BenniX (Edition 3.0)** is a flagship native Windows desktop virtual soundcard, real-time studio voice processor, and ad-free karaoke stage crafted from the ground up in **100% pure Rust** by **BenniX (BenniX Acoustic Labs)** — with **zero external ML runtimes, zero third-party model weights, and 0.0 MB GPU VRAM usage**.

Designed with an Apple macOS 27 Liquid Glass + brushed Champagne Gold (`#CEAE78`) aesthetic, SONAIRE transforms any everyday USB or condenser microphone into a broadcast-grade studio microphone for **ChatGPT, Gemini, Claude, Zoom, Google Meet, Microsoft Teams, Discord, OBS**, and live **Karaoke**.

---

## Key Capabilities

### 1. SONAIRE Core 48 kHz (`soundcard/src/engine/sonaire_core.rs`)
- **Real-Time Bayesian Speech Enhancement**: 48 kHz, 960-FFT / 480-hop (**10.0 ms** algorithmic latency) combining **IMCRA** adaptive noise PSD tracking, **Decision-Directed Ephraim–Malah MMSE-LSA** gain estimation, **Late-Reverb Spectral Dereverb**, **Broadband Mechanical Keyboard/Click Killer**, 24-band **ERB perceptual smoothing**, and soft-clip **Gain Guard**.
- **BenniX VoicePrint-48 (Personal Speaker Lock)**: Enrolls your voice in 4 seconds (`6.55 ms` extraction) into a 48-dimensional peak-referenced log-ERB + YIN Step-4 $F_0$ + formant tilt acoustic identity to lock onto your voice (`keep`) or suppress background speakers.
- **SONAIRE Stem Engine (48 kHz Stereo Karaoke Separator)**: 2048-FFT / 512-hop (**10.67 ms**) complex Mid-Side phase-coherent + harmonic-percussive (HPSS) separator with `<145 Hz` sub-bass/kick protection and `>8.5 kHz` cymbal air shield — runs at **213× real time** on CPU.

### 2. Full Studio Vocal Channel Strip & Anti-Feedback ("Vang Số")
- Lock-free **Dual-Bus WASAPI** architecture (`cpal` + `rtrb` SPSC ring buffers, zero allocations / zero mutexes in audio callbacks):
  - **Bus A (Virtual Mic)**: Post-SONAIRE Core clean vocal + optional latency-synced karaoke beat -> Virtual Mic (`SONAIRE Studio Mic`) + 48 kHz Stereo WAV Recorder.
  - **Bus B (Singer Monitor)**: Ultra-low-latency direct headphone/speaker monitor (`<12 ms`) with full studio FX.
- **Vang Số Anti-Feedback**: Hilbert SSB frequency shifter (`+4.5 Hz`) + 4-band adaptive surgical howling auto-notch detector (`64 ms` reaction) for condenser-mic singing in front of loudspeakers.
- **Studio FX Rack**: HPF, Smart Noise Gate, 4-Band Parametric EQ with interactive curve, De-Esser, Vocal Compressor, Tube Warmth, Stereo Reverb, Ping-Pong Echo, Pitch Shifter, and Soft Limiter.

### 3. Dedicated Ad-Free Karaoke Stage & 6-Mode Vocal Sculptor
- **Native Embedded WebView2 Stage** supporting persistent login to **YouTube, YouTube Music, and Spotify**.
- **2-Layer uBlock-Style Ad-Shield**: Native Chromium `ICoreWebView2::AddWebResourceRequestedFilter` network-level `204` ad blocking + JSON/scriptlet payload stripping & cosmetic ad removal.
- **Real-Time Synced Lyrics**: Live `.lrc` synced karaoke lyrics with Apple-Music-Sing-style active-line tracking.
- **6-Mode Vocal Sculptor**: Real-time YIN Step-4 pitch + formant + rhythmic rap/singing classifier allowing you to mute **All Vocals**, **Rap Only**, **Singing Only**, **Male Vocals**, or **Female Vocals** on the fly.

### 4. Luxury macOS 27 UX, Background System Tray & Tailscale Funnel OTA
- **Atmosphere Modes**: Adaptive mode wallpapers for *AI Voice*, *Online Meetings*, *Headphone Karaoke*, and *Speaker Karaoke*, plus Dark/Light automatic logo switching.
- **6-Step Interactive First-Run Tour**: Live microphone audio test, 1-click Windows Virtual Mic branding (`SONAIRE Studio Mic (SONAIRE by BenniX)`), and Windows autostart configuration.
- **System Tray Persistence & Single-Instance Guard**: Closing the window hides smoothly into the system tray while keeping the Virtual Mic alive with near-zero background CPU.
- **Tailscale Funnel OTA Auto-Updater**: Automatic HTTPS update detection, streaming progress bar, mandatory FIPS 180-4 **SHA-256 verification**, and silent Inno Setup upgrade + relaunch.
- **Cryptographic BenniX Provenance Seal**: Built-in SHA-256 authenticity ledger and anti-tamper UI verification (`BNX-XXXX-XXXX`).

---

## Verified Benchmarks (v3.0.0 Release Build)

Measured directly via `sonaire-cli bench` (`--release`, `lto = "thin"`, `codegen-units = 1`, 1,000 hops @ 48 kHz):

| Engine Component | Hop Duration | Mean Time / Hop | P95 / Hop | Real-Time Factor (RTF) | Speed vs Real Time |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **SonaireCore 48k Studio** | 10.00 ms | **0.0556 ms** | 0.0746 ms | `0.00556` | **180× RT** |
| **SonaireCore 48k Pro Dereverb** | 10.00 ms | **0.0521 ms** | 0.0647 ms | `0.00521` | **192× RT** |
| **SonaireCore 48k Ultra-Light** | 10.00 ms | **0.0526 ms** | 0.0683 ms | `0.00526` | **190× RT** |
| **SonaireCore 48k VoiceLock-48** | 10.00 ms | **0.0930 ms** | 0.1218 ms | `0.00930` | **108× RT** |
| **SonaireStem 48k Stereo Split** | 10.67 ms | **0.0502 ms** | 0.0898 ms | `0.00470` | **213× RT** |
| **VocalStrip Full Studio DSP** | 10.00 ms | **0.1716 ms** | — | `0.01716` | **58× RT** |

- **VoicePrint-48 Enrollment (2s clip)**: `6.55 ms`
- **Process Resident Memory (RSS)**: `10.8 MB`
- **GPU VRAM Usage**: `0.0 MB` (runs identically on Intel, AMD, and ARM CPUs)
- **Standalone Native Binaries**: `SONAIRE.exe` (`7.05 MB`), `sonaire-cli.exe` (`7.06 MB`)
- **Complete Windows Setup Installer (`.exe`)**: **`10.37 MB`**

---

## Repository Layout

```text
SONAIRE-by-BenniX/
├── LICENSE                      # Proprietary Software License — All Rights Reserved
├── README.md                    # Documentation & Verified Benchmarks
├── soundcard/                   # Pure-Rust workspace (sonaire v3.0.0)
│   ├── Cargo.toml               # Zero ML runtime dependencies
│   ├── build.rs                 # Windows icon & BenniX version resources
│   ├── assets/                  # Official SONAIRE SVGs, app icons & mode wallpapers
│   └── src/
│       ├── engine/
│       │   ├── sonaire_core.rs  # SonaireCleanEngine, BenniXVoicePrint, SonaireStemEngine
│       │   ├── audio_io.rs      # Lock-free Dual-Bus WASAPI audio router
│       │   └── resampler.rs     # Kaiser-windowed sinc resampler
│       ├── dsp/                 # EQ, Gate, Comp, Tube, Reverb, Echo, AntiFeedback, VocalSculptor
│       ├── server/              # Axum console, WebSocket meters, uBlock Stage Bridge, Synced Lyrics
│       ├── system/              # Windows Virtual Mic branding & Tailscale Funnel OTA Updater
│       ├── provenance.rs        # FIPS 180-4 SHA-256 & BenniX authenticity seal
│       ├── main.rs              # sonaire-cli (serve, bench, devices, ota-serve)
│       └── bin/desktop.rs       # SONAIRE native WebView2 + System Tray desktop app
├── installer/
│   ├── SONAIRE.iss              # Inno Setup 6 Windows installer script
│   ├── Build-Installer.ps1      # Stages payload, compiles Setup .exe & writes latest.json
│   └── Start-OTA-Funnel.ps1     # Launches detached read-only OTA server + Tailscale Funnel
└── brand/SONAIRE-by-BenniX/     # Official SONAIRE by BenniX brand kit
```

---

## Building from Source (Authorized Developers Only)

Requires **Rust 1.85+** (edition 2024) on Windows 10/11 x64 (with Microsoft Edge WebView2 Runtime):

```powershell
# Run all 14 unit tests
Set-Location soundcard
cargo test --release --lib

# Build release desktop app & CLI
cargo build --release --bins

# Run native acoustic core benchmarks
.\target\release\sonaire-cli.exe bench

# Launch desktop console
.\target\release\SONAIRE.exe
```

To package the Windows installer and publish an OTA release via Tailscale Funnel (requires Inno Setup 6 & Tailscale):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\installer\Build-Installer.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\installer\Start-OTA-Funnel.ps1 -RegisterStartup
```

---

## Copyright & License

**Copyright © 2026 BenniX (BenniX Acoustic Labs). All Rights Reserved.**

This repository is made public strictly for inspection and verification. **All Rights Reserved** — copying, redistribution, modification, derivative works, commercial use, or rebranding without explicit prior written permission from BenniX is strictly prohibited. See [LICENSE](LICENSE) for full legal terms.
