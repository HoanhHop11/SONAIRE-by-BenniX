<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="soundcard/assets/brand/logo-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="soundcard/assets/brand/logo-horizontal-light.svg">
    <img alt="SONAIRE by BenniX" src="soundcard/assets/brand/logo-horizontal-dark.svg" width="420">
  </picture>
</p>

<h3 align="center">100% Pure Native Rust Studio Soundcard · Instant HD Karaoke Cinema · Multi-Platform Virtual Mic</h3>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Edition-4.0%20(v4.0.0)-CEAE78?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Binary" src="https://img.shields.io/badge/Pure%20Rust-7.15%20MB%20%C2%B7%200%25%20GPU-22C55E?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Latency" src="https://img.shields.io/badge/Mic%20Core-0.062%20ms%20(161x%20RT)-3B82F6?style=for-the-badge&labelColor=0F0E0E">
  <img alt="License" src="https://img.shields.io/badge/License-All%20Rights%20Reserved-DC2626?style=for-the-badge&labelColor=0F0E0E">
</p>

---

**SONAIRE by BenniX (Edition 4.0 / v4.0.0)** is a 100% pure native **Rust** Windows desktop virtual soundcard, real-time studio voice processor, and **Instant Full-Stage HD Karaoke Cinema** crafted by **BenniX (BenniX Acoustic Labs)**.

With **zero external ML runtimes**, **zero ONNX DLLs**, **zero GPU VRAM**, and a **Zero-WebView Background Tray** architecture (`~8.9 MB` Private RAM, `<0.5%` CPU, `1` process while filtering your mic in the tray), SONAIRE transforms any USB or condenser microphone into a broadcast-grade studio mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) for **ChatGPT, Gemini, Claude, Zoom, Google Meet, Microsoft Teams, Discord, OBS**, and an ad-free **Full-Stage HD Karaoke Cinema**.

---

## What's New in Edition 4.0 (`v4.0.0`)

1. **Smart Karaoke Filter Engine (`soundcard/src/server/yt_search.rs`)**:
   - Replaces slow/artifact-prone real-time vocal separation and mismatched external `.lrc` lyrics with **Smart Studio Karaoke Filtering** right from search:
     - **Tone Filters**: `Mọi tone` · `Tone Nam` · `Tone Nữ` · `Trầm` · `Song Ca`
     - **Arrangement Filters**: `Beat Chuẩn` · `Acoustic` · `Piano` · `Organ` · `Bolero` · `Remix` · `Quốc tế`
     - **Guide Mode**: `Beat 100% (Không lời)` · `Có ca sĩ mồi`
   - Automatically boosts trusted Vietnamese & Global Studio Karaoke channels (*TAS Beat, Karaoke Beat Chuẩn, Trần Lâm, Bo Music, Karaoke Gia Đình, Coda Music Acoustic, Trọng Hiếu, Minh Lý Organ, Sing King, KaraFun, Stingray Karaoke, Sing2Piano, Party Tyme*) and penalizes original MVs, Shorts, and megamixes.
   - Instant `~0.3s` start, studio-arranged instruments, **100% syllable-accurate sweep lyrics built right into the HD video**, and **`0%` vocal-separation CPU**.
2. **Full-Stage HD Karaoke Cinema & Slide-Out Song Drawer (`stage_bridge.rs`, `ui.html`)**:
   - **Full-Stage HD Cinema Mode**: Automatically hides all YouTube headers, sidebars, comments, end-screens, and ad overlays while blocking 100% of ads via native WebView2 network-layer `AddWebResourceRequestedFilter` + JS payload stripping.
   - **Slide-Out Smart Filter Drawer**: Opens side-by-side (`flex` split so the native child WebView2 HWND never overlaps UI controls) to search, filter, and manage the **KTV Auto-Advance Queue**, then collapses smoothly when a song starts for edge-to-edge cinema viewing.
   - **Live Cinema Control Dock**: Real-time **Key Transpose (`±6 st`)** via zero-latency stereo dual-head Hann granular DSP (`0%` extra CPU at `0 st`), pitch-preserved **Tempo (`0.85×–1.15×`)**, Music Volume, Mic Reverb presets, **Fullscreen KTV toggle**, and on-demand YouTube Login modal.
3. **Local HD Video & Beat Deck (`GET /api/karaoke/local-media` + `dsp/karaoke.rs`)**:
   - Play offline **HD Karaoke Videos (`.mp4`, `.mkv`, `.webm`, `.mov`)** with HTTP `206 Partial Content` Range streaming and live WebAudio Key Transpose (`±6 st`) + Tempo (`0.85×–1.15×`), OR offline **Audio Beats (`.mp3`, `.wav`, `.flac`, `.ogg`, `.m4a`)** directly through SONAIRE's Dual-Bus 48 kHz Rust DSP.
4. **4× Smaller Pure Rust Footprint**:
   - Removed ONNX Runtime completely: `SONAIRE.exe` dropped from `28.86 MB` -> **`7.15 MB`**, and the complete Windows Setup installer dropped from `21.63 MB` -> **`10.42 MB`**!

---

## Core Architecture

### 1. SONAIRE Core 48 kHz (`soundcard/src/engine/sonaire_core.rs`)
- **Real-Time Bayesian Speech Enhancement**: 48 kHz, 960-FFT / 480-hop (**10.0 ms** algorithmic latency) combining **IMCRA** adaptive noise PSD tracking, **Decision-Directed Ephraim–Malah MMSE-LSA** gain estimation, **Late-Reverb Spectral Dereverb**, **Broadband Mechanical Keyboard/Click Killer**, 24-band **ERB perceptual smoothing**, and soft-clip **Gain Guard**.
- **BenniX VoicePrint-48 (Personal Speaker Lock)**: Enrolls your voice in 4 seconds (`12.49 ms` extraction) into a 48-dimensional peak-referenced log-ERB + YIN Step-4 $F_0$ + formant tilt acoustic identity to lock onto your voice (`keep`) or suppress background speakers.

### 2. Full Studio Vocal Channel Strip & Anti-Feedback ("Vang Số")
- Lock-free **Dual-Bus WASAPI** architecture (`cpal` + `rtrb` SPSC ring buffers, zero allocations / zero mutexes in audio callbacks):
  - **Bus A (Virtual Mic)**: Post-SONAIRE Core clean vocal + optional latency-synced karaoke beat -> Virtual Mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) + 48 kHz Stereo WAV Recorder.
  - **Bus B (Singer Monitor)**: Ultra-low-latency direct headphone/speaker monitor (`<12 ms`) with full studio FX and independent karaoke accompaniment monitoring.
- **Vang Số Anti-Feedback**: Hilbert SSB frequency shifter (`+4.5 Hz`) + 4-band adaptive surgical howling auto-notch detector (`64 ms` reaction) for condenser-mic singing in front of loudspeakers.
- **Studio FX Rack**: HPF, Smart Noise Gate, 4-Band Parametric EQ with interactive curve, De-Esser, Vocal Compressor, Tube Warmth, Stereo Reverb, Ping-Pong Echo, Pitch Shifter, and Soft Limiter.

### 3. Zero-WebView Tray Runtime, Silent GUI OTA Daemon & Provenance
- **Zero-WebView Background Tray**: Closing the window destroys WebView2 completely (`~8.9 MB` Private RAM, `<0.5%` CPU, `1` process) while keeping your 48 kHz Virtual Mic live.
- **Silent GUI OTA Release Daemon (`SONAIRE.exe --ota-serve`)**: Runs with zero console windows (`~3.5 MB` RAM) behind persistent Tailscale Funnel HTTPS updates with FIPS 180-4 **SHA-256** verification.
- **Cryptographic BenniX Provenance Seal**: Built-in SHA-256 authenticity ledger (`BNX-XXXX-XXXX`).

---

## Verified Benchmarks (`v4.0.0` Release Build)

Measured directly via `sonaire-cli bench` and `cargo test --release --lib` (`lto = "thin"`, `codegen-units = 1`, 48 kHz):

| Engine Component | Frame / Hop | Mean Time | P95 Time | Real-Time Factor (RTF) | Speed vs Real Time |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **SonaireCore 48k Studio** | 10.00 ms | **0.0621 ms** | 0.0853 ms | `0.00621` | **161× RT** |
| **SonaireCore 48k Pro Dereverb** | 10.00 ms | **0.0595 ms** | 0.0758 ms | `0.00595` | **168× RT** |
| **SonaireCore 48k Ultra-Light** | 10.00 ms | **0.0649 ms** | 0.1118 ms | `0.00649` | **154× RT** |
| **SonaireCore 48k VoiceLock-48** | 10.00 ms | **0.0921 ms** | 0.1512 ms | `0.00921` | **109× RT** |
| **VocalStrip Full Studio DSP** | 10.00 ms | **0.1864 ms** | — | `0.01864` | **54× RT** |

- **Benchmark Process RSS**: **`17.9 MB`**, **`0.0 MB` GPU VRAM**, VoicePrint-48 2s Enroll: **`12.49 ms`**
- **Self-Contained Pure Rust Binaries**: `SONAIRE.exe` (**`7.15 MB`**), `sonaire-cli.exe` (**`7.10 MB`**)
- **Complete Windows Setup Installer (`.exe`)**: **`10.42 MB`** (`12/12` unit tests passing in `0.03s`, `0` console errors, `0 px` layout jitter verified at `1420×880` and `1060×720`)

---

## Repository Layout

```text
SONAIRE-by-BenniX/
├── LICENSE                      # Proprietary Software License — All Rights Reserved
├── README.md                    # Documentation & Verified v4.0.0 Benchmarks
├── soundcard/                   # Pure Rust workspace (sonaire v4.0.0)
│   ├── Cargo.toml               # 100% Native Rust DSP + Axum + Wry/Tao (zero ONNX/ML deps)
│   ├── build.rs                 # Windows icon & BenniX version resources
│   ├── assets/                  # Official SONAIRE SVGs, app icons & mode wallpapers
│   └── src/
│       ├── engine/
│       │   ├── sonaire_core.rs  # SonaireCleanEngine & BenniXVoicePrint
│       │   ├── audio_io.rs      # Lock-free Dual-Bus WASAPI audio router
│       │   └── resampler.rs     # Kaiser-windowed sinc resampler
│       ├── dsp/                 # EQ, Gate, Comp, Tube, Reverb, Echo, AntiFeedback, Local Karaoke Deck
│       ├── server/              # Axum console, Smart Karaoke Filter (yt_search.rs), Cinema Bridge, UI
│       ├── system/              # 0-UAC Windows Virtual Mic branding & Tailscale Funnel OTA Updater
│       ├── provenance.rs        # FIPS 180-4 SHA-256 & BenniX authenticity seal
│       ├── main.rs              # sonaire-cli (serve, bench, devices, ota-serve)
│       └── bin/desktop.rs       # SONAIRE native WebView2 Cinema + Zero-WebView Tray + Silent OTA Daemon
├── installer/
│   ├── SONAIRE.iss              # Inno Setup 6 Windows installer script (single consolidated UAC)
│   ├── Build-Installer.ps1      # Stages pure Rust payload, compiles Setup .exe & writes latest.json
│   └── Start-OTA-Funnel.ps1     # Launches silent GUI OTA daemon + persistent Tailscale Funnel
└── brand/SONAIRE-by-BenniX/     # Official SONAIRE by BenniX brand kit
```

---

## Building from Source (Authorized Developers Only)

Requires **Rust 1.85+** (edition 2024) on Windows 10/11 x64 (with Microsoft Edge WebView2 Runtime):

```powershell
# Run all 12 unit tests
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
