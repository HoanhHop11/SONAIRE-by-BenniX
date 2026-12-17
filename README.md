<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="soundcard/assets/brand/logo-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="soundcard/assets/brand/logo-horizontal-light.svg">
    <img alt="SONAIRE by BenniX" src="soundcard/assets/brand/logo-horizontal-dark.svg" width="420">
  </picture>
</p>

<h3 align="center">Native Rust Studio Acoustic Core · Studio Neural Karaoke (MDX-Net) · Multi-Platform Virtual Mic</h3>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Edition-3.3%20(v3.3.2)-CEAE78?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Core" src="https://img.shields.io/badge/Tray%20RAM-8.9%20MB%20%C2%B7%200.49%25%20CPU-22C55E?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Latency" src="https://img.shields.io/badge/Mic%20Latency-10%20ms%20%C2%B7%200%25%20VRAM-3B82F6?style=for-the-badge&labelColor=0F0E0E">
  <img alt="License" src="https://img.shields.io/badge/License-All%20Rights%20Reserved-DC2626?style=for-the-badge&labelColor=0F0E0E">
</p>

---

**SONAIRE by BenniX (Edition 3.3 / v3.3.2)** is a flagship native Windows desktop virtual soundcard, real-time studio voice processor, and pure Apple-Music-Sing-inspired Karaoke Stage crafted in **Rust** by **BenniX (BenniX Acoustic Labs)**.

Designed with a zero-jitter, GPU-slim macOS 27 Satin Liquid Glass + brushed Champagne Gold (`#CEAE78`) aesthetic and a **Zero-WebView Background Tray** runtime (**`8.91 MB` Private RAM / `19.56 MB` Working Set / `0.49%` CPU / `0` WebView2 processes** while actively filtering your mic in the tray!), SONAIRE transforms any USB or condenser microphone into a broadcast-grade studio mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) for **ChatGPT, Gemini, Claude, Zoom, Google Meet, Microsoft Teams, Discord, OBS**, and live **Studio Karaoke**.

---

## What's New in Edition 3.3 (`v3.3.0`)

1. **Never-Fail 6-Tier Multi-Source Synced Lyrics + Acoustic MDX-Net Auto-Sync (`soundcard/src/server/lyrics.rs`)**:
   - **Cascading 6-Tier Open Sources** (never shows a dead-end "Not Found"):
     1. **LRCLIB Multi-Strategy + Duration-Aware Scorer** (smart `Artist - Title` / collab `x / ft. / &` parser, reversed-order fallback, Vietnamese diacritic folding, and duration proximity scoring).
     2. **NetEase Cloud Music Open Synced LRC** (`music.163.com` — broad V-Pop, K-Pop, C-Pop, J-Pop, US-UK `.lrc` coverage).
     3. **Local Embedded Audio Tags** (`USLT` / `LYRICS` / `©lyr` read directly from MP3/FLAC/M4A via Symphonia).
     4. **YouTube Music Official `MPLYt` Lyrics** (Musixmatch/LyricFind via Innertube `next -> browse`).
     5. **YouTube MV / Lyric Video Description Lyric Extractor** + **`Lyrics.ovh`** international mirror.
     6. **Pure-Rust Acoustic Vocal-Onset Auto-Sync Engine (`< 3 ms`)**: aligns ANY plain lyrics onto real singing phrases detected directly from the isolated **MDX-Net `vocals` stem** (skipping intro, guitar solos, and outro automatically), with a synced **SONAIRE Beat Guide** + 1-click **"Dán lời AI"** paste-to-sync for pure instrumentals & freestyles.
2. **Ultra-Light Zero-WebView Background Tray & Single-Context Architecture (`desktop.rs`, `audio_io.rs`)**:
   - Closing the window to the System Tray (or starting `--minimized` with Windows) **completely destroys WebView2**, dropping background footprint to **`1` single process (`SONAIRE.exe`), `8.91 MB` Private RAM (`19.56 MB` WS), `0.49%` CPU, and `0.0 MB` GPU VRAM** while keeping your Virtual Mic and pure-Rust Karaoke engine running at full 48 kHz!
   - **Single Shared `WebContext` + Ephemeral `stage_webview`**: Never spawns a second Chromium instance at boot; `stage_webview` is created lazily ONLY when signing into YouTube/Spotify or capturing an uncached M4A stream, and destroys itself immediately once done.
   - **Zero-Work Rust DSP Idle Optimization**: `params_rev` caching (0 heap clones/sec), Direct Monitor idle bypass in AI/Meeting modes, `Condvar`-driven stage separator (`0%` idle CPU + 45s ONNX auto-unload), compact `i16` Karaoke stems (3× less RAM per song), and GPU-slim Satin Glass CSS (removed 20+ redundant GPU blur layers + 3 extra 4K textures).
2. **Studio Neural Vocal Separation (`soundcard/src/engine/neural_stem.rs`)**:
   - Powered by statically linked **MIT ONNX Runtime CPU AVX** (`ort 2.0`) running MIT-licensed **UVR MDX-Net** architectures (`UVR_MDXNET_KARA_2.onnx` & `UVR-MDX-NET-Inst_HQ_3.onnx` — auto-downloaded locally on first Karaoke use, **0 model weights bundled in Git**).
   - **Progressive chunk-by-chunk overlap-add** (`~5.92 s` stereo chunk in **`3,028.9 ms` = `1.95×` real time** on CPU with `0 MB` GPU VRAM).
3. **Smart Native Karaoke Stage & On-Demand Login (`soundcard/src/server/yt_search.rs`, `ui.html`)**:
   - 100% native SONAIRE Liquid Glass Stage with built-in Rust YouTube search (`~300 ms`, `0%` ads), album art cards, queue, synced lyrics, and 6-Mode Vocal Sculptor; raw YouTube/Spotify webpage appears **ONLY** inside the on-demand login modal when requested.
4. **Zero-Jitter Responsive UI (`0 px` Verified) & 0-UAC Virtual Mic Branding (`SONAIRE Studio Mic (SONAIRE by BenniX)`)**.

---

## Core Architecture

### 1. SONAIRE Core 48 kHz (`soundcard/src/engine/sonaire_core.rs`)
- **Real-Time Bayesian Speech Enhancement**: 48 kHz, 960-FFT / 480-hop (**10.0 ms** algorithmic latency) combining **IMCRA** adaptive noise PSD tracking, **Decision-Directed Ephraim–Malah MMSE-LSA** gain estimation, **Late-Reverb Spectral Dereverb**, **Broadband Mechanical Keyboard/Click Killer**, 24-band **ERB perceptual smoothing**, and soft-clip **Gain Guard**.
- **BenniX VoicePrint-48 (Personal Speaker Lock)**: Enrolls your voice in 4 seconds (`8.16 ms` extraction) into a 48-dimensional peak-referenced log-ERB + YIN Step-4 $F_0$ + formant tilt acoustic identity to lock onto your voice (`keep`) or suppress background speakers.
- **Dual-Tier Karaoke Separation**: Primary **Studio Neural MDX-Net** (`KARA-2` / `Inst_HQ_3`, MIT License) with instant fallback to zero-latency **SONAIRE Stem Engine** (`2048-FFT / 512-hop`, `101× RT`).

### 2. Full Studio Vocal Channel Strip & Anti-Feedback ("Vang Số")
- Lock-free **Dual-Bus WASAPI** architecture (`cpal` + `rtrb` SPSC ring buffers, zero allocations / zero mutexes in audio callbacks):
  - **Bus A (Virtual Mic)**: Post-SONAIRE Core clean vocal + optional latency-synced karaoke beat -> Virtual Mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) + 48 kHz Stereo WAV Recorder.
  - **Bus B (Singer Monitor)**: Ultra-low-latency direct headphone/speaker monitor (`<12 ms`) with full studio FX and independent karaoke accompaniment monitoring.
- **Vang Số Anti-Feedback**: Hilbert SSB frequency shifter (`+4.5 Hz`) + 4-band adaptive surgical howling auto-notch detector (`64 ms` reaction) for condenser-mic singing in front of loudspeakers.
- **Studio FX Rack**: HPF, Smart Noise Gate, 4-Band Parametric EQ with interactive curve, De-Esser, Vocal Compressor, Tube Warmth, Stereo Reverb, Ping-Pong Echo, Pitch Shifter, and Soft Limiter.

### 3. Native Ad-Free Karaoke Stage, 6-Mode Vocal Sculptor & OTA Auto-Updater
- **Pure Native Stage + 2-Layer uBlock Ad-Shield**: Native Chromium `ICoreWebView2::AddWebResourceRequestedFilter` network-level ad blocking + JSON/scriptlet payload stripping on the hidden audio capture session, with on-demand login modal for YouTube / YT Music / Spotify.
- **Real-Time Synced Lyrics & 6-Mode Vocal Sculptor**: Live `.lrc` synced lyrics + real-time YIN Step-4 pitch/formant/rhythmic classifier supporting **Mute All Vocals**, **Mute Rap Only**, **Mute Singing Only**, **Mute Male Vocals**, and **Mute Female Vocals**.
- **System Tray Background Runtime & Tailscale Funnel OTA**: Closing the window hides smoothly to the Windows System Tray; built-in OTA checks HTTPS releases, verifies FIPS 180-4 **SHA-256**, and launches a silent upgrade cleanly.
- **Cryptographic BenniX Provenance Seal**: Built-in SHA-256 authenticity ledger (`BNX-XXXX-XXXX`).

---

## Verified Benchmarks (v3.2.0 Release Build)

Measured directly via `sonaire-cli bench` and `cargo test --release --lib` (`lto = "thin"`, `codegen-units = 1`, 48 kHz):

| Engine Component | Frame / Chunk | Mean Time | P95 Time | Real-Time Factor (RTF) | Speed vs Real Time |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Studio Neural MDX-Net (`KARA_2`, CPU 8T AVX)** | 5.92 s stereo | **3,028.9 ms** | — | `0.512` | **1.95× RT** |
| **SonaireCore 48k Studio** | 10.00 ms | **0.0776 ms** | 0.1330 ms | `0.00776` | **129× RT** |
| **SonaireCore 48k Pro Dereverb** | 10.00 ms | **0.1032 ms** | 0.2013 ms | `0.01032` | **97× RT** |
| **SonaireCore 48k Ultra-Light** | 10.00 ms | **0.1188 ms** | 0.2127 ms | `0.01188` | **84× RT** |
| **SonaireCore 48k VoiceLock-48** | 10.00 ms | **0.1797 ms** | 0.3567 ms | `0.01797` | **56× RT** |
| **SonaireStem 48k Stereo Split (Fallback)** | 10.67 ms | **0.1054 ms** | 0.2264 ms | `0.00988` | **101× RT** |
| **VocalStrip Full Studio DSP** | 10.00 ms | **0.3261 ms** | — | `0.03261` | **31× RT** |

- **Background Tray Mode (Live WASAPI Mic + SONAIRE Core 48 kHz Active)**: **`8.91 MB` Private RAM** (`19.56 MB` Working Set), **`0.49%` CPU** (16 logical cores), **`1` process** (`0` WebView2 processes), **`0.0 MB` GPU VRAM**
- **MDX-Net `KARA_2` Session Load Time**: `614.8 ms`
- **VoicePrint-48 Enrollment (2s clip)**: `8.16 ms`
- **Self-Contained Single-File Native Binaries (ONNX Runtime statically linked)**: `SONAIRE.exe` (`28.86 MB`), `sonaire-cli.exe` (`28.87 MB`)
- **Silent GUI OTA Release Daemon (`SONAIRE.exe --ota-serve`)**: **`3.54 MB` Private RAM**, **`0` console windows**, auto-starts silently on Windows boot alongside persistent Tailscale Funnel HTTPS updates
- **Complete Windows Setup Installer (`.exe`)**: **`21.63 MB`** (`20/20` unit tests passing, `0 px` layout jitter verified at `1420×880` and `1060×720`)

---

## Repository Layout

```text
SONAIRE-by-BenniX/
├── LICENSE                      # Proprietary Software License — All Rights Reserved
├── README.md                    # Documentation & Verified v3.1.0 Benchmarks
├── soundcard/                   # Rust workspace (sonaire v3.1.0)
│   ├── Cargo.toml               # Native Rust DSP + MIT ort 2.0 (static CPU AVX)
│   ├── build.rs                 # Windows icon & BenniX version resources
│   ├── assets/                  # Official SONAIRE SVGs, app icons & mode wallpapers
│   └── src/
│       ├── engine/
│       │   ├── neural_stem.rs   # Studio Neural MDX-Net (KARA_2 / Inst_HQ_3, progressive chunks)
│       │   ├── sonaire_core.rs  # SonaireCleanEngine, BenniXVoicePrint, SonaireStemEngine
│       │   ├── audio_io.rs      # Lock-free Dual-Bus WASAPI audio router & progressive stem mixer
│       │   └── resampler.rs     # Kaiser-windowed sinc resampler
│       ├── dsp/                 # EQ, Gate, Comp, Tube, Reverb, Echo, AntiFeedback, VocalSculptor
│       ├── server/              # Axum console, Native YT Search (yt_search.rs), uBlock Bridge, Lyrics, Zero-Jitter UI
│       ├── system/              # 0-UAC Windows Virtual Mic branding & Tailscale Funnel OTA Updater
│       ├── provenance.rs        # FIPS 180-4 SHA-256 & BenniX authenticity seal
│       ├── main.rs              # sonaire-cli (serve, bench, devices, ota-serve)
│       └── bin/desktop.rs       # SONAIRE native WebView2 + On-Demand Login Modal + System Tray app
├── installer/
│   ├── SONAIRE.iss              # Inno Setup 6 Windows installer script (single consolidated UAC)
│   ├── Build-Installer.ps1      # Stages payload, compiles Setup .exe & writes latest.json
│   └── Start-OTA-Funnel.ps1     # Launches detached read-only OTA server + Tailscale Funnel
└── brand/SONAIRE-by-BenniX/     # Official SONAIRE by BenniX brand kit
```

---

## Building from Source (Authorized Developers Only)

Requires **Rust 1.85+** (edition 2024) on Windows 10/11 x64 (with Microsoft Edge WebView2 Runtime):

```powershell
# Run all 16 unit tests (including MDX-Net KARA-2 verification)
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
