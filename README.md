<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="soundcard/assets/brand/logo-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="soundcard/assets/brand/logo-horizontal-light.svg">
    <img alt="SONAIRE by BenniX" src="soundcard/assets/brand/logo-horizontal-dark.svg" width="420">
  </picture>
</p>

<h3 align="center">100% Pure Native Rust Studio Soundcard · Apple Music Sing Lyrics + Studio Beat Karaoke · Multi-Platform Virtual Mic</h3>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/Edition-4.8%20(v4.8.0)-CEAE78?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Binary" src="https://img.shields.io/badge/Pure%20Rust-7.56%20MB%20%C2%B7%200%25%20GPU-22C55E?style=for-the-badge&labelColor=0F0E0E">
  <img alt="Latency" src="https://img.shields.io/badge/WASAPI%20EX%2BRAW-3.0%20ms%20Mic%20%C2%B7%207.4%20ms%20RT-3B82F6?style=for-the-badge&labelColor=0F0E0E">
  <img alt="License" src="https://img.shields.io/badge/License-All%20Rights%20Reserved-DC2626?style=for-the-badge&labelColor=0F0E0E">
</p>

---

**SONAIRE by BenniX (Edition 4.8 / v4.8.0)** is a 100% pure native **Rust** Windows desktop virtual soundcard, ultra-zero-latency Karaoke monitor (**`3.00 ms` WASAPI Exclusive 48 kHz Capture + Target-Padded `IAudioClient3 RAW` Render = `7.4 ms` live round-trip!**), real-time studio voice processor with **Phase-Locked Auto-Tune Pro v2 (Speaker-Bleed-Immune TD-PSOLA)**, **8-Channel Modulated Hadamard FDN Studio Vocal Reverb**, **5-Tier Sequential Auto-Key Pro**, **Full-Mix WASAPI Loopback Karaoke Recording (Music + Vocal)**, and **Apple Music Sing + Studio Beat Karaoke Stage** crafted by **BenniX (BenniX Acoustic Labs)**.

With **zero external ML runtimes**, **zero ONNX DLLs**, **zero GPU VRAM**, native Windows 10/11 **`WASAPI Exclusive` (`3.00 ms` native 48 kHz mic, zero resampling!) + Target-Padded `IAudioClient3 RAW` (`2.67 ms` wired render quantum, `7.4 ms` live measured round-trip!)**, real-time **Formant-Preserving TD-PSOLA Auto-Tune**, a built-in **48 kHz Stereo WAV Recordings Library**, and a **Zero-WebView Background Tray** architecture (`~8.9 MB` Private RAM, `<0.5%` CPU, `1` process while filtering your mic in the tray), SONAIRE transforms any USB or condenser microphone into a broadcast-grade studio mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) for **ChatGPT, Gemini, Claude, Zoom, Google Meet, Microsoft Teams, Discord, OBS**, and an ad-free **Apple Music Sing + Studio Beat Karaoke Stage**.

---

## What's New in Edition 4.8 (`v4.8.0`)

1. **Ultra-Zero-Latency `WASAPI Exclusive` Mic (`3.00 ms`) + Target-Padding Render (`wasapi_ll.rs`, `audio_io.rs`, `ui.html`)**:
   - **Event-Driven `AUDCLNT_SHAREMODE_EXCLUSIVE` Microphone Capture (`3.00 ms` @ native `48 kHz`)**: Opens physical USB/condenser microphones directly in native `48 kHz` Exclusive Mode (`144` frames / `3.00 ms` buffer, `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` auto-retry, zero resampling — `3.33×` faster period and `7.3×` smaller buffer than Windows `192 kHz` Shared Mode `10 ms` / `22 ms`!), with seamless automatic fallback to `IAudioClient3 RAW` Shared Mode if another app holds the mic. Speakers stay in Shared Mode so YouTube/Spotify Karaoke play simultaneously with zero conflicts!
   - **Target-Padding Render Loop (Fixes Hidden `+11.7 ms` Render Buffer Overfill)**: Primes and maintains only `1 period + 0.33–1.0 ms` safety margin (`target_pad = period + safety_pad`) instead of stuffing the full `2.2×` Windows Shared render buffer (`1056` frames = `22 ms` on HDMI/Display Audio, `280` frames = `5.83 ms` on wired jack) — shaving **`~11.7 ms`** of hidden software delay off 10 ms speakers and **`~2.8 ms`** off 2.67 ms headphones with **`0` Xruns**!
   - **Tight Asymmetric Ring Bounds (`1.33 ms` target)**: When a `3.00 ms` Exclusive mic feeds a `2.67–10.0 ms` speaker, clamps the lock-free SPSC ring queue to `64` samples (`1.33 ms` target) and `1.0 ms` startup flush instead of `11.3–26.0 ms` — slashing real-world software latency on `MP275 E14L` HDMI from **`~45 ms` (`22.6 ms` reported) → `14.4 ms`** and on `Headphones (Dolby Atmos)` to **`7.4 ms` (`WASAPI EX+RAW`)**!
   - **Honest HDMI / DisplayPort Monitor DAC Detection (`[Loa HDMI +20ms]` & `+HDMI` badge)**: Automatically detects Display Audio / HDMI / DP / NVIDIA / AMD monitor speakers (whose built-in hardware scaler/DAC adds `~15–25 ms` physically outside Windows) and shows an honest `+HDMI` notice guiding singers to wired `3.5mm` headphones/speakers (`[RAW 2.7ms]`) for ultra-tight `~7 ms` monitoring.
2. **SONAIRE Studio Auto-Tune Pro v2 — Phase-Locked TD-PSOLA & Speaker-Bleed Immunity (`soundcard/src/dsp/autotune.rs`, `dsp/mod.rs`, `ui.html`)**:
   - **Pro Console Signal Order**: Moved Auto-Tune **FIRST** right after HPF + Gate — **BEFORE** Anti-Feedback (Hilbert frequency shift), EQ, Compressor, and Tube Warmth! Hilbert shifting never breaks YIN periodicity, and vocal compression never pumps up speaker music bleed before pitch tracking.
   - **Continuous `0°`-Phase-Locked Glottal Pitch-Mark Tracker (`pm_ring`) + Hann LUT**: Tracks glottal closure instants continuously across pitch cycles so every overlapping TD-PSOLA grain aligns constructively at `0°` phase — eliminating phase combing, hollow warble, pitch-down tremolo, and dry/wet transition clicks, while cutting CPU time to **`0.3595 ms / 10 ms` (`28× RT` including full VocalStrip + 8-Ch FDN Reverb!)**.
   - **External Speaker Bleed Immunity (`🛡 Loa Ngoài` mode)**: Dedicated `95–900 Hz` 2nd-order Band-Pass analysis sidechain strips speaker 808 sub-bass (`<90 Hz`), kick drums, and cymbals from YIN (while audio remains 100% full-band 20 Hz–24 kHz); adaptive polyphonic bleed-floor tracker + 2-frame onset / 13 ms hang hysteresis + 3-frame median filter + wider note hysteresis (`0.22 st`) keep vocals rock-solid even in front of loud karaoke speakers!
3. **Full-Mix Stereo Karaoke Recording — Captures YouTube / Spotify / Local Music + Studio Vocal (`wasapi_ll.rs`, `audio_io.rs`, `ui.html`)**:
   - Real-time on-demand **Windows WASAPI Loopback Stereo Stream (`AUDCLNT_STREAMFLAGS_LOOPBACK`)** activates automatically when recording in Karaoke mode (`0%` idle CPU when not recording!), with automatic virtual-cable exclusion so it always taps the real physical speaker/headphone endpoint.
   - **Zero-Echo Smart Mix**: When Live Direct Monitor shares the active speaker/headphone endpoint, Loopback captures the exact sample-locked `YouTube/Spotify/Local Beat + Direct Studio Vocal` mix with **0 ms timing drift & zero double-voice**; when monitor is OFF or on a separate device, Loopback captures pure stereo music and mixes it cleanly with Bus A studio vocals through a dedicated `-0.5 dBFS` True-Peak Soft Limiter.
   - Dedicated **`Thu kèm nhạc nền`** switch in both the Recordings Library Modal and Pro Studio Master Dual-Bus, plus live `♪` indicator on the Record button and automatic Karaoke preset activation when entering Karaoke Stage.
4. **Studio Karaoke Vocal Quality Overhaul (`sonaire_core.rs`, `dsp/fx.rs`, `dsp/dynamics.rs`, `dsp/feedback.rs`, `dsp/mod.rs`)**:
   - **Zero-Click STFT Nyquist Fix (`sonaire_core.rs`)**: Strictly zeroes both DC and Nyquist bins before `realfft::ComplexToReal` so zero 10 ms frame rejections or boundary clicks can ever occur on loud singing peaks (`sonaire_clean_never_clicks_at_hop_boundaries_on_loud_singing` verified).
   - **Pure Singing Path**: All Karaoke presets default to `AiModelChoice::Bypass` so IMCRA speech-call noise suppression never degrades sustained vowels, vibrato, or upper vocal air (while AI Voice / Meeting / Podcast modes retain full 48 kHz speech denoising).
   - **8-Channel Modulated Hadamard FDN Studio Vocal Reverb (`fx.rs`)**: Replaces un-modulated Freeverb with a 4-stage input allpass diffuser, 8 mutually prime delay lines (`31–79 ms`) cross-coupled via an orthogonal `8×8` Hadamard matrix, zero-trig symplectic quadrature LFO modulation (zero metallic comb ringing, `53×` real-time!), and sidechain vocal ducking (`-3.5 dB` while articulating words, lush bloom on phrase tails).
   - **Opto/FET Hybrid RMS+Peak Vocal Compressor (`dynamics.rs`) & Re-Voiced Studio EQ**: Smooth 8 ms RMS loudness glue with 8 dB soft knee (`-22 dB` threshold, `+5.5 dB` makeup), USB condenser mud cleanup (`105 Hz` HPF, `-4.0 dB` @ `320 Hz`), studio clarity (`+3.5 dB` @ `3.2 kHz`, `+4.2 dB` Air @ `10 kHz`), and gentle `-56 dB` vocal gate (`260 ms` release).
   - **Harmonic-Aware Anti-Feedback ("Vang Số", `feedback.rs`)**: Raised howling floor to `850 Hz` and added `f/2, f/3, f/4, 2f` vocal harmonic-series rejection so Auto-Notch catches real speaker howling (`>20 dB`) while NEVER notching singing notes (`462–778 Hz`), reduced speaker shift to musical `+1.5 Hz`, and bypassed Anti-Feedback completely on Bus A / WAV recordings!
5. **SONAIRE Auto-Key Pro — 5-Tier Sequential Fallback Musical Key Detection (`soundcard/src/dsp/key_detect.rs`, `server/autokey.rs`, `wasapi_ll.rs`)**:
   - Automatically detects the exact **Key (`C..B`) + Scale (`Major / Minor`)** of any Karaoke song or beat and locks it directly into **US-UK Studio Auto-Tune** so pitch runs stay studio-tight and never hit off-key notes!
   - **Sequential 5-Tier Cascade** (fastest & highest beat-specific accuracy first):
     - **Tier 1 — Explicit Beat Title Parser (`0 ms`)**: Checked FIRST because transposed Vietnamese/International Karaoke beats declare their own key (`(Am)`, `[F#m]`, `Tone Nam ( C )`, `La thứ`, `Key: Dm`) with copyright `(C)` false-positive protection.
     - **Tier 2 — ReccoBeats Studio API (`~250 ms`)**: Official Spotify/EchoNest studio `key`, `mode`, and `tempo` (BPM) with Vietnamese diacritic-folding candidate scoring (`Cắt Đôi Nỗi Sầu → A Minor · 120 BPM`, `Blinding Lights → C# Major · 171 BPM`).
     - **Tier 3 — Deezer 30s Studio MP3 Preview → Pure Rust Parabolic-Peak HPCP Chromagram (`~0.88 s`)**: Fetches the 30-second studio preview, strips empty ID3v2.4 headers cleanly, decodes in-memory via `symphonia`, and extracts sub-bin (<2 cent) parabolic spectral peaks correlated against modern Pop/Trap/R&B/V-Pop Natural Minor & Major profiles (`W/n - 2 4 → G Major / E Minor`).
     - **Tier 4 — Direct Waveform Analysis (`<8 ms` local / `4.0 s` Live Speaker WASAPI Loopback)**: Automatically analyzes uploaded local audio beats (`MP3/WAV/FLAC/OGG/M4A`), plus a 1-tap **`🎧 Nghe beat 4s`** button (`POST /api/autokey/listen`) that captures 4 seconds of digital Windows speaker playback via **`AUDCLNT_STREAMFLAGS_LOOPBACK`** (smart preferred-device + default-render auto-fallback) to lock transposed YouTube/Spotify beats!
     - **Tier 5 — Beat Transpose Lockstep Sync (`±6 st`) + Safe Chromatic Fallback**: Raising or lowering the Karaoke Beat Key (`±6 st`) automatically shifts the locked Auto-Tune Key in exact lockstep (`A Minor + 2 st → B Minor (+2st)`) and preserves the locked key across vocal preset changes; safely falls back to `Chromatic` if unknown.
6. **US-UK Studio Auto-Tune Engine (`soundcard/src/dsp/autotune.rs`, `ui.html`)**:
   - **Real-Time YIN (CMNDF) + Pitch-Mark-Aligned TD-PSOLA Synthesizer**: Pure native Rust (`0.429 ms / 10 ms hop` = `23× real time` including the full VocalStrip; `0` heap allocations; `0%` GPU). Uses 4:1 decimated + 48 kHz refined YIN with parabolic sub-sample interpolation (`<0.5 cent` accuracy), voicing confidence gating (consonants `s/t/k/ch` pass crystal clear), and natural formant preservation (zero robotic chipmunk distortion!).
   - **4 US-UK Artist Style Presets (1-Click)**:
     - **`Hard Trap`** (`0 ms` retune, `0%` humanize — Travis Scott / T-Pain liquid pitch snap)
     - **`Pop US-UK`** (`12 ms` retune, `22%` humanize — The Weeknd / Justin Bieber glassy studio sheen)
     - **`Tự nhiên` (`Natural Studio`)** (`38 ms` retune, `65%` humanize — preserves natural vibrato on held Ballad/Bolero notes)
     - **`Deep R&B`** (`12 ms` retune, `Throat -2.0 st` — deeper Drake / SZA vocal formant)
   - **12 Keys (`C..B`) × 6 Musical Scales** (`Chromatic`, `Major`, `Natural Minor`, `Harmonic Minor`, `Pentatonic Major`, `Pentatonic Minor`) + **Antares-style Live Correction Meter** (`Detected Note → Target Note` + live `-50¢..+50¢` deflection bar) across Pro Studio, Karaoke Stage Dock, and Simple Mode.
   - Runs automatically on **Live Speaker/Headphone Monitor (Bus B)**, **Virtual Mic (Bus A)**, and **48 kHz Stereo WAV Recordings**!
7. **Built-In 48 kHz Stereo WAV Recordings Library (`server/mod.rs`, `ui.html`)**:
   - Dedicated **`Bản thu`** toolbar button with live recording count badge opens an Apple macOS 27 Liquid Glass **Recordings Library** (`C:\Users\<User>\Music\SONAIRE by BenniX\Recordings`).
   - Instant **in-app playback** via HTTP `206 Partial Content` Range streaming (`GET /api/recordings/stream/{name}`), inline rename, 1-click delete, direct WAV download, and 1-click **Reveal in Windows Explorer** (`explorer.exe /select,...`).
   - Stopping a recording waits cleanly for WAV RIFF header finalization and displays a floating **Saved Toast** with **`▶ Nghe lại ngay`** and **`Mở thư mục`**.
8. **Ultra-Low-Latency Windows `IAudioClient3 RAW` + Zero-Hop Direct Monitor (`wasapi_ll.rs`, `audio_io.rs`)**:
   - **Native `IAudioClient3 RAW` Engine**: Uses `SetClientProperties(AUDCLNT_STREAMOPTIONS_RAW)` to bypass heavy Windows Spatial / Dolby Atmos / Realtek enhancement APOs (`+25–45 ms` saved immediately!) and opens hardware at its exact minimum shared period (`InitializeSharedAudioStream`: **`2.67 ms` / `128` frames** on wired audio, verified live!) while staying in **Shared Mode** so YouTube Karaoke music plays simultaneously with zero conflicts!
   - **True Zero-Hop In-Callback VocalStrip**: Eliminated the intermediate monitoring thread, Windows `15.6 ms` `thread::sleep(1ms)` timer stall, and unclamped 2nd ring buffer. `VocalStrip` now runs directly inside the **`Pro Audio` MMCSS** hardware render callback with click-free asymmetric slip-trimming (0 ms startup lag, 0 ms crystal drift over hours of singing) and 0-latency boxcar anti-alias decimation for `192 kHz` USB condenser microphones!
   - **Real Measured Latency Readout & Smart Bluetooth Guard**: Displays live measured hardware + ring + DSP latency right on the Karaoke Dock (`⚡ -- ms RAW`), automatically prioritizes wired speakers/headphones over Bluetooth on startup, and clearly warns if a Bluetooth headset (`~150–250 ms` wireless codec delay) is selected.
9. **Apple Music Sing Champagne-Gold Lyrics Stage (`soundcard/src/server/lyrics.rs`, `ui.html`)**:
   - Restores the luxury **Apple Music Sing Champagne-Gold 60fps sweeping Lyrics Stage** as the **default stage view** on top of clean, ad-free Studio Karaoke beats (zero slow/artifact-prone AI vocal separation!).
   - **Millisecond-Accurate Official Lyrics Engine (`GET /api/lyrics/search`)**:
     - **Smart Karaoke Title Cleaner**: Automatically strips `(Karaoke)`, `[Beat Chuẩn]`, `Tone Nam/Nữ`, `Nhạc Sống`, `Organ`, `Acoustic`, `4K`, `(song 24)`, and `| Channel` tags before querying.
     - **Tier 1 (Primary)**: Official **YouTube Music `ANDROID_MUSIC` (`timedLyricsData`)** backed by **Musixmatch / LyricFind** with full-track duration matching (parses real track length from YTM subtitles so instrumental outros never mis-rank tracks) and semantic official-alias ranking (e.g., `W/n - a b c d x y z n m a s a d` -> official `"2 4"` 41-line Musixmatch sync).
     - **Tier 2**: Duration-aware **LRCLIB** synced `.lrc` fallback.
   - **3-Mode Instant Stage Switcher**: Switch effortlessly from the bottom dock between **`✦ Lời Apple Sing`** (default full-stage lyrics with off-screen active beat audio), **`◫ Chia đôi`** (44% HD Video left + 56% Lyrics right, zero overlap), and **`▶ Video gốc`** (100% full-stage Cinema HD Video).
   - **1-Tap Beat Alignment**: Double-click any lyric line (or hover **`⚡ Khớp ở đây`**) to instantly snap the entire song's lyrics to the beat's exact intro offset, plus `±0.2s / ±0.5s` fine-tune controls and a manual **`Đổi lời`** override bar.
10. **Smart Karaoke Filter Engine (`soundcard/src/server/yt_search.rs`)**:
   - Filter straight to Studio Beat Karaoke tracks from search:
     - **Tone Filters**: `Mọi tone` · `Tone Nam` · `Tone Nữ` · `Trầm` · `Song Ca`
     - **Arrangement Filters**: `Beat Chuẩn` · `Acoustic` · `Piano` · `Organ` · `Bolero` · `Remix` · `Quốc tế`
     - **Guide Mode**: `Beat 100% (Không lời)` · `Có ca sĩ mồi`
   - Automatically boosts trusted Vietnamese & Global Studio Karaoke channels (*TAS Beat, Karaoke Beat Chuẩn, Trần Lâm, Bo Music, Karaoke Gia Đình, Coda Music Acoustic, Trọng Hiếu, Minh Lý Organ, Sing King, KaraFun, Stingray Karaoke, Sing2Piano, Party Tyme*) and penalizes original MVs, Shorts, and megamixes.
11. **Ad-Free Cinema KTV Bridge & Local HD Video / Beat Deck (`stage_bridge.rs`, `dsp/karaoke.rs`)**:
   - 2-layer ad shield (native WebView2 network-layer `AddWebResourceRequestedFilter` + JS payload stripping), 150 ms clock telemetry for silky lyric sync, real-time **Key Transpose (`±6 st`)**, pitch-preserved **Tempo (`0.85×–1.15×`)**, KTV Auto-Advance Queue, and offline **HD Video (`.mp4/.mkv/.webm/.mov`) + Audio Beat (`.mp3/.wav/.flac/.ogg/.m4a`)** playback.
12. **Ultra-Light Pure Rust Footprint**:
   - Zero ONNX/ML bloat: `SONAIRE.exe` is **`7.56 MB`**, `sonaire-cli.exe` is **`7.52 MB`**, and the silent GUI OTA Release Daemon (`sonaire-ota-daemon.exe`) runs at **`~2.5 MB` Private RAM** with zero console windows.

---

## Core Architecture

### 1. SONAIRE Core 48 kHz (`soundcard/src/engine/sonaire_core.rs`)
- **Real-Time Bayesian Speech Enhancement**: 48 kHz, 960-FFT / 480-hop (**10.0 ms** algorithmic latency) combining **IMCRA** adaptive noise PSD tracking, **Decision-Directed Ephraim–Malah MMSE-LSA** gain estimation, **Late-Reverb Spectral Dereverb**, **Broadband Mechanical Keyboard/Click Killer**, 24-band **ERB perceptual smoothing**, and soft-clip **Gain Guard**.
- **BenniX VoicePrint-48 (Personal Speaker Lock)**: Enrolls your voice in 4 seconds (`12.49 ms` extraction) into a 48-dimensional peak-referenced log-ERB + YIN Step-4 $F_0$ + formant tilt acoustic identity to lock onto your voice (`keep`) or suppress background speakers.

### 2. Full Studio Vocal Channel Strip & Anti-Feedback ("Vang Số")
- Lock-free **Dual-Bus WASAPI** architecture (`cpal` + `rtrb` SPSC ring buffers, zero allocations / zero mutexes in audio callbacks):
  - **Bus A (Virtual Mic)**: Post-SONAIRE Core clean vocal + optional latency-synced karaoke beat -> Virtual Mic (`SONAIRE Studio Mic (SONAIRE by BenniX)`) + 48 kHz Stereo WAV Recorder.
  - **Bus B (Singer Monitor)**: Ultra-low-latency direct headphone/speaker monitor (`<12 ms`) with full studio FX and independent karaoke accompaniment monitoring.
- **Vang Số Anti-Feedback**: Musical Hilbert SSB frequency shifter (`+1.5 Hz`) + 4-band harmonic-aware surgical howling auto-notch detector (`>= 850 Hz`, `f/2, f/3, f/4, 2f` vocal rejection) for condenser-mic singing in front of loudspeakers, bypassed completely on Bus A / WAV recordings.
- **Studio FX Rack**: HPF, Smart Noise Gate, 4-Band Parametric EQ with interactive curve, De-Esser, Vocal Compressor, Tube Warmth, Stereo Reverb, Ping-Pong Echo, Pitch Shifter, and Soft Limiter.

### 3. Zero-WebView Tray Runtime, Silent GUI OTA Daemon & Provenance
- **Zero-WebView Background Tray**: Closing the window destroys WebView2 completely (`~8.9 MB` Private RAM, `<0.5%` CPU, `1` process) while keeping your 48 kHz Virtual Mic live.
- **Silent GUI OTA Release Daemon (`SONAIRE.exe --ota-serve`)**: Runs with zero console windows (`~3.5 MB` RAM) behind persistent Tailscale Funnel HTTPS updates with FIPS 180-4 **SHA-256** verification.
- **Cryptographic BenniX Provenance Seal**: Built-in SHA-256 authenticity ledger (`BNX-XXXX-XXXX`).

---

## Verified Benchmarks (`v4.8.0` Release Build)

Measured directly via `sonaire-cli bench` and `cargo test --release --lib` (`lto = "thin"`, `codegen-units = 1`, 48 kHz):

| Engine Component | Frame / Hop | Mean Time | P95 Time | Real-Time Factor (RTF) | Speed vs Real Time |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **SonaireCore 48k Studio** | 10.00 ms | **0.0415 ms** | 0.0506 ms | `0.00415` | **241× RT** |
| **SonaireCore 48k Pro Dereverb** | 10.00 ms | **0.0394 ms** | 0.0502 ms | `0.00394` | **254× RT** |
| **SonaireCore 48k Ultra-Light** | 10.00 ms | **0.0390 ms** | 0.0483 ms | `0.00390` | **256× RT** |
| **SonaireCore 48k VoiceLock-48** | 10.00 ms | **0.0622 ms** | 0.0781 ms | `0.00622` | **161× RT** |
| **VocalStrip + 8-Ch FDN Reverb** | 10.00 ms | **0.1325 ms** | — | `0.01325` | **75× RT** |
| **VocalStrip + FDN + Auto-Tune v2** | 10.00 ms | **0.3595 ms** | — | `0.03595` | **28× RT** |

- **Benchmark Process RSS**: **`11.3 MB`**, **`0.0 MB` GPU VRAM**, VoicePrint-48 2s Enroll: **`5.69 ms`**
- **Hardware `WASAPI EX+RAW` Periods Verified Live**: USB Condenser Mic **`3.00 ms` (`144` frames @ native `48 kHz` WASAPI Exclusive, zero resampling!)** + Wired Headphones/Speakers **`2.67 ms` (`128` frames @ `48 kHz` Target-Padded `IAudioClient3 RAW`)** = **`7.4 ms` live round-trip (`0` Xruns, `0.4%` CPU)**; HDMI Display Audio (`MP275 E14L` `10.0 ms` period) software delay cut from **`~45 ms` (`22.6 ms` reported) → `14.4 ms` (`0` Xruns)**!
- **Self-Contained Pure Rust Binaries**: `SONAIRE.exe` (**`7.56 MB`**), `sonaire-cli.exe` (**`7.52 MB`**), `32/32` unit tests passing in `0.04s`, `0` compiler warnings, `0` console errors verified live

---

## Repository Layout

```text
SONAIRE-by-BenniX/
├── LICENSE                      # Proprietary Software License — All Rights Reserved
├── README.md                    # Documentation & Verified v4.8.0 Benchmarks
├── soundcard/                   # Pure Rust workspace (sonaire v4.8.0)
│   ├── Cargo.toml               # 100% Native Rust DSP + WASAPI IAudioClient3 + Axum + Wry/Tao
│   ├── build.rs                 # Windows icon & BenniX version resources
│   ├── assets/                  # Official SONAIRE SVGs, app icons & mode wallpapers
│   └── src/
│       ├── engine/
│       │   ├── wasapi_ll.rs     # Native Windows 10/11 IAudioClient3 RAW + WASAPI Loopback + Pro Audio MMCSS
│       │   ├── sonaire_core.rs  # SonaireCleanEngine & BenniXVoicePrint
│       │   ├── audio_io.rs      # Zero-Hop In-Callback Direct Monitor & Lock-Free Dual-Bus Router
│       │   └── resampler.rs     # Kaiser-windowed sinc resampler
│       ├── dsp/                 # Auto-Tune (TD-PSOLA), Auto-Key HPCP (key_detect.rs), EQ, Gate, Comp, Reverb, Echo, Local Deck
│       ├── server/              # Axum console, Auto-Key 5-Tier (autokey.rs), Lyrics (lyrics.rs), Smart Filter, Cinema Bridge, UI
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
# Run all 32 unit tests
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
