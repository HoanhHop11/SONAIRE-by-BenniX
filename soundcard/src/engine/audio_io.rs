//! Lock-free Dual-Bus WASAPI Audio Router (`cpal` + `rtrb`):
//! - Input Mic -> Lock-free ring buffers (ZERO alloc / ZERO mutex in audio callback!)
//! - Thread 1 (Fast Direct DSP Thread, 2.5 ms blocks): Ultra-low-latency Singer Monitor (<12ms!) with Full Studio EQ/Comp/Reverb/Echo + Karaoke Beat
//! - Thread 2 (SONAIRE Core 48 kHz + Bus A Thread): 100% Native Rust SONAIRE Core (10 ms MMSE-LSA + IMCRA + Dereverb + BenniX VoicePrint-48) + Studio FX + Latency-Synced Karaoke Beat -> Bus A Virtual Mic + WAV Recorder + Post-Core Monitor!

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};
use rtrb::RingBuffer;
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::dsp::dynamics::db_to_lin;
use crate::dsp::karaoke::{KaraokePlayer, KaraokeStatus, KaraokeTrack, decode_audio_to_48k_stereo};
use crate::dsp::{
    AiModelChoice, LiveMeters, MonitorSource, SoundcardParams, VocalStrip, block_peak_rms_db,
};
use crate::engine::neural_stem::{
    LiveNeuralStemStreamer, MdxModelKind, NeuralModelStatus, SonaireNeuralStemEngine,
    ensure_model_downloaded, separate_track_best_progressive,
};
use crate::engine::sonaire_core::{
    BenniXVoicePrint, CLEAN_HOP, STEM_HOP, SonaireCleanEngine, SonaireStemEngine,
};
use crate::system::updater::{UpdaterStatus, check_for_update_now};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageTelemetry {
    pub platform: String, // "youtube" | "ytmusic" | "spotify" | "local"
    pub title: String,
    pub artist: String,
    pub current_time: f32,
    pub duration: f32,
    pub paused: bool,
    pub capture_active: bool,
    pub drm_protected: bool,
    pub logged_in: bool,
    pub neural_delay_secs: f32,
    pub ads_blocked_script: u64,
    pub ads_blocked_net: u64,
}

impl Default for StageTelemetry {
    fn default() -> Self {
        Self {
            platform: "youtube".to_string(),
            title: String::new(),
            artist: String::new(),
            current_time: 0.0,
            duration: 0.0,
            paused: true,
            capture_active: false,
            drm_protected: false,
            logged_in: false,
            neural_delay_secs: 0.0,
            ads_blocked_script: 0,
            ads_blocked_net: 0,
        }
    }
}

const ENGINE_SR: u32 = 48_000;
const DIRECT_HOP: usize = 120; // 2.5 ms ultra-low-latency hop for singer monitoring!

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
    pub is_vb_cable: bool,
    pub is_usb_mic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceList {
    pub inputs: Vec<AudioDeviceInfo>,
    pub outputs: Vec<AudioDeviceInfo>,
    pub vb_cable_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingConfig {
    pub input_device: Option<String>,
    pub virtual_mic_device: Option<String>,
    pub monitor_device: Option<String>,
    pub ai_compute_device: String, // "GPU" | "CPU"
}

pub enum AudioCommand {
    SetVoicePrint {
        voiceprint: BenniXVoicePrint,
        mode: String,
    },
    ClearVoiceLock,
    ResetFx,
    ClearFeedbackNotches,
    LoadKaraokeTrack(KaraokeTrack),
    InstallKaraokeStems {
        vocals: Vec<f32>,
        backing: Vec<f32>,
    },
    InstallKaraokeStemChunk {
        start_frame: usize,
        vocals_chunk: Vec<f32>,
        backing_chunk: Vec<f32>,
        progress: f32,
        auto_play_on_first: bool,
    },
    KaraokePlay(bool),
    KaraokeSeek(f32),
    StartRecording(PathBuf),
    StopRecording,
    StartEnrollCapture,
}

/// Extract full Windows WASAPI Friendly Name (e.g., `Microphone (USB Condenser Microphone)`)
/// using cpal 0.17 `description()` instead of truncated `name()`.
fn device_friendly_name(d: &Device) -> Option<String> {
    let desc = d.description().ok()?;
    if let Some(ext) = desc.extended().first() {
        if !ext.trim().is_empty() {
            return Some(ext.clone());
        }
    }
    Some(desc.name().to_string())
}

pub fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "windows"
    }
}

pub fn recommended_virtual_driver() -> (&'static str, &'static str) {
    match current_platform() {
        "macos" => ("BlackHole 2ch", "brew install blackhole-2ch"),
        "linux" => (
            "PipeWire Virtual Mic",
            "pactl load-module module-null-sink sink_name=SonaireMic",
        ),
        _ => ("VB-Audio Virtual Cable", "VBCABLE_Setup_x64.exe"),
    }
}

pub fn open_os_sound_settings() -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "ms-settings:sound"])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.Sound-Settings.extension")
            .spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("pavucontrol")
            .spawn()
            .or_else(|_| std::process::Command::new("gnome-control-center").arg("sound").spawn());
    }
    Ok(())
}

fn is_virtual_cable_input_name(low: &str) -> bool {
    low.contains("cable output")
        || low.contains("vb-audio")
        || low.contains("blackhole")
        || low.contains("sonaire")
}

fn is_virtual_cable_output_name(low: &str) -> bool {
    (low.contains("cable input")
        || low.contains("blackhole")
        || low.contains("sonaire")
        || low.contains("vb-audio virtual cable"))
        && !low.contains("16ch")
}

fn is_any_virtual_cable_output_name(low: &str) -> bool {
    low.contains("cable input")
        || low.contains("vb-audio virtual cable")
        || low.contains("blackhole")
        || low.contains("sonaire")
}

pub fn enumerate_devices() -> DeviceList {
    let host = cpal::default_host();
    let def_in = host.default_input_device().and_then(|d| device_friendly_name(&d));
    let def_out = host.default_output_device().and_then(|d| device_friendly_name(&d));

    let mut inputs = Vec::new();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Some(name) = device_friendly_name(&d) {
                let low = name.to_lowercase();
                inputs.push(AudioDeviceInfo {
                    is_default: def_in.as_deref() == Some(&name),
                    is_vb_cable: is_virtual_cable_input_name(&low),
                    is_usb_mic: low.contains("usb") || low.contains("condenser"),
                    name,
                });
            }
        }
    }

    let mut outputs = Vec::new();
    let mut vb_installed = false;
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Some(name) = device_friendly_name(&d) {
                let low = name.to_lowercase();
                let is_vb = is_virtual_cable_output_name(&low);
                if is_vb {
                    vb_installed = true;
                }
                outputs.push(AudioDeviceInfo {
                    is_default: def_out.as_deref() == Some(&name),
                    is_vb_cable: is_vb,
                    is_usb_mic: false,
                    name,
                });
            }
        }
    }

    DeviceList {
        inputs,
        outputs,
        vb_cable_installed: vb_installed,
    }
}

fn find_input_device(name: Option<&str>) -> Option<Device> {
    let host = cpal::default_host();
    if let Some(target) = name {
        if let Ok(mut devs) = host.input_devices() {
            if let Some(d) = devs.find(|d| device_friendly_name(d).as_deref() == Some(target)) {
                return Some(d);
            }
        }
    }
    // Prefer USB Condenser Microphone automatically (never pick our own virtual mic!)
    if let Ok(devs) = host.input_devices() {
        let list: Vec<Device> = devs.collect();
        for d in &list {
            if let Some(n) = device_friendly_name(d) {
                let low = n.to_lowercase();
                if !is_virtual_cable_input_name(&low)
                    && (low.contains("usb") || low.contains("condenser"))
                {
                    return Some(d.clone());
                }
            }
        }
        // If Windows Default input was set to SONAIRE Studio Mic, pick the first real hardware mic instead!
        if let Some(def) = host.default_input_device() {
            let def_is_virt = device_friendly_name(&def)
                .map(|n| is_virtual_cable_input_name(&n.to_lowercase()))
                .unwrap_or(false);
            if !def_is_virt {
                return Some(def);
            }
        }
        for d in list {
            if let Some(n) = device_friendly_name(&d) {
                if !is_virtual_cable_input_name(&n.to_lowercase()) {
                    return Some(d);
                }
            }
        }
    }
    host.default_input_device()
}

fn find_output_device(name: Option<&str>, prefer_vb_cable: bool) -> Option<Device> {
    let host = cpal::default_host();
    if let Some(target) = name {
        if let Ok(mut devs) = host.output_devices() {
            if let Some(d) = devs.find(|d| device_friendly_name(d).as_deref() == Some(target)) {
                return Some(d);
            }
        }
    }
    if prefer_vb_cable {
        if let Ok(devs) = host.output_devices() {
            let list: Vec<Device> = devs.collect();
            // Always prefer standard stereo `CABLE Input` / `BlackHole 2ch` over `CABLE In 16ch`!
            for d in &list {
                if let Some(n) = device_friendly_name(d) {
                    if is_virtual_cable_output_name(&n.to_lowercase()) {
                        return Some(d.clone());
                    }
                }
            }
            for d in list {
                if let Some(n) = device_friendly_name(&d) {
                    if is_any_virtual_cable_output_name(&n.to_lowercase()) {
                        return Some(d);
                    }
                }
            }
        }
        return None;
    }
    // Always prefer Windows Default Playback Device (as long as it is not our own virtual cable!)
    if let Some(def) = host.default_output_device() {
        let is_virt = device_friendly_name(&def)
            .map(|n| is_any_virtual_cable_output_name(&n.to_lowercase()))
            .unwrap_or(false);
        if !is_virt {
            return Some(def);
        }
    }
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Some(n) = device_friendly_name(&d) {
                let low = n.to_lowercase();
                if low.contains("headphone") && !is_any_virtual_cable_output_name(&low) {
                    return Some(d);
                }
            }
        }
    }
    host.default_output_device()
}

fn pick_best_config(device: &Device, is_input: bool) -> Result<(StreamConfig, SampleFormat)> {
    let default_cfg = if is_input {
        device.default_input_config()?
    } else {
        device.default_output_config()?
    };

    // Prefer 48 kHz F32 if supported so zero resampling is needed!
    let mut best_sr = default_cfg.sample_rate();
    let best_ch = default_cfg.channels();
    let best_fmt = default_cfg.sample_format();

    if is_input {
        if let Ok(ranges) = device.supported_input_configs() {
            for r in ranges {
                if r.min_sample_rate() <= ENGINE_SR
                    && r.max_sample_rate() >= ENGINE_SR
                    && r.sample_format() == SampleFormat::F32
                {
                    best_sr = ENGINE_SR;
                    return Ok((
                        StreamConfig {
                            channels: r.channels(),
                            sample_rate: best_sr,
                            buffer_size: cpal::BufferSize::Default,
                        },
                        SampleFormat::F32,
                    ));
                }
            }
        }
    } else if let Ok(ranges) = device.supported_output_configs() {
        for r in ranges {
            if r.channels() >= 2
                && r.min_sample_rate() <= ENGINE_SR
                && r.max_sample_rate() >= ENGINE_SR
                && r.sample_format() == SampleFormat::F32
            {
                return Ok((
                    StreamConfig {
                        channels: r.channels(),
                        sample_rate: ENGINE_SR,
                        buffer_size: cpal::BufferSize::Default,
                    },
                    SampleFormat::F32,
                ));
            }
        }
    }

    Ok((
        StreamConfig {
            channels: best_ch,
            sample_rate: best_sr,
            buffer_size: cpal::BufferSize::Default,
        },
        best_fmt,
    ))
}

struct StageAudioUpload {
    video_id: String,
    ext: String, // "m4a" | "pcm16"
    sample_rate: u32,
    channels: u16,
    data: Vec<u8>,
}

pub struct SoundcardRuntime {
    pub root_dir: PathBuf,
    pub recordings_dir: PathBuf,

    pub params: Arc<RwLock<SoundcardParams>>,
    pub meters: Arc<RwLock<LiveMeters>>,
    pub routing: Arc<RwLock<RoutingConfig>>,
    pub karaoke_status: Arc<RwLock<KaraokeStatus>>,
    pub enroll_status: Arc<RwLock<String>>,
    pub last_recording_path: Arc<RwLock<Option<String>>>,
    pub params_rev: Arc<AtomicU64>,
    pub stage_telemetry: Arc<RwLock<StageTelemetry>>,
    pub ads_blocked_net: Arc<AtomicU64>,
    pub updater: Arc<RwLock<UpdaterStatus>>,
    pub neural_status: Arc<RwLock<NeuralModelStatus>>,
    pub hq_sep_mode: Arc<AtomicBool>,
    pub active_yt_meta: Arc<RwLock<(String, String, String, String)>>, // (video_id, title, artist, thumb)
    pub active_ws_clients: Arc<AtomicUsize>,
    pub vocal_phrases: Arc<RwLock<Vec<(u64, u64)>>>,
    pub embedded_lyrics: Arc<RwLock<Option<String>>>,

    stage_pcm_in: Arc<Mutex<VecDeque<f32>>>,
    stage_pcm_cv: Arc<Condvar>,
    stage_stems_out: Arc<Mutex<VecDeque<(f32, f32, f32, f32)>>>,
    stage_preroll_open: Arc<AtomicBool>,
    stage_reset_flag: Arc<AtomicBool>,
    sep_cancel: Arc<Mutex<Arc<AtomicBool>>>,
    stem_engine_label: Arc<RwLock<String>>,
    stage_upload: Mutex<Option<StageAudioUpload>>,

    cmd_tx_direct: Arc<Mutex<Vec<AudioCommand>>>,
    cmd_tx_ai: Arc<Mutex<Vec<AudioCommand>>>,
    running: Arc<AtomicBool>,
    xruns: Arc<AtomicU64>,

    // Keep live CPAL streams & worker handles inside a restartable guard
    active_session: Mutex<Option<ActiveAudioSession>>,
}

struct ActiveAudioSession {
    stop_flag: Arc<AtomicBool>,
    _in_stream: Option<Stream>,
    _vmic_stream: Option<Stream>,
    _mon_stream: Option<Stream>,
    direct_thread: Option<JoinHandle<()>>,
    ai_thread: Option<JoinHandle<()>>,
}

impl Drop for ActiveAudioSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self._in_stream = None;
        self._vmic_stream = None;
        self._mon_stream = None;
        if let Some(h) = self.direct_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.ai_thread.take() {
            let _ = h.join();
        }
    }
}

impl SoundcardRuntime {
    pub fn new(root_dir: PathBuf) -> Arc<Self> {
        let recordings_dir = std::env::var_os("USERPROFILE")
            .map(|u| PathBuf::from(u).join("Music").join("SONAIRE by BenniX").join("Recordings"))
            .unwrap_or_else(|| root_dir.join("recordings"));
        let _ = std::fs::create_dir_all(&recordings_dir);

        // Zero-UAC auto-branding on startup: if VB-Cable is installed but still shows raw "CABLE Output",
        // Layer 1 (exact KEY_SET_VALUE) immediately brands it to "SONAIRE Studio Mic (SONAIRE by BenniX)"!
        let pre_brand = crate::system::mic_brand::inspect_mic_branding();
        if pre_brand.driver_installed && !pre_brand.is_branded {
            let _ = crate::system::mic_brand::apply_sonaire_mic_branding(false);
        }

        let devs = enumerate_devices();
        let default_in = devs
            .inputs
            .iter()
            .find(|d| d.is_usb_mic && !d.is_vb_cable)
            .or_else(|| devs.inputs.iter().find(|d| d.is_default && !d.is_vb_cable))
            .or_else(|| devs.inputs.iter().find(|d| !d.is_vb_cable))
            .map(|d| d.name.clone());
        let default_vmic = devs
            .outputs
            .iter()
            .find(|d| d.is_vb_cable)
            .map(|d| d.name.clone());
        let default_mon = devs
            .outputs
            .iter()
            .find(|d| d.is_default && !d.is_vb_cable)
            .or_else(|| devs.outputs.iter().find(|d| d.name.to_lowercase().contains("headphone") && !d.is_vb_cable))
            .or_else(|| devs.outputs.iter().find(|d| !d.is_vb_cable))
            .map(|d| d.name.clone());

        let routing = RoutingConfig {
            input_device: default_in,
            virtual_mic_device: default_vmic,
            monitor_device: default_mon,
            ai_compute_device: "NATIVE".to_string(),
        };

        let rt = Arc::new(Self {
            root_dir,
            recordings_dir,
            params: Arc::new(RwLock::new(SoundcardParams::default())),
            meters: Arc::new(RwLock::new(LiveMeters::default())),
            routing: Arc::new(RwLock::new(routing)),
            karaoke_status: Arc::new(RwLock::new(KaraokeStatus::default())),
            enroll_status: Arc::new(RwLock::new("Chưa đăng ký giọng".to_string())),
            last_recording_path: Arc::new(RwLock::new(None)),
            params_rev: Arc::new(AtomicU64::new(1)),
            stage_telemetry: Arc::new(RwLock::new(StageTelemetry::default())),
            ads_blocked_net: Arc::new(AtomicU64::new(0)),
            updater: Arc::new(RwLock::new(UpdaterStatus::default())),
            neural_status: Arc::new(RwLock::new(NeuralModelStatus::default())),
            hq_sep_mode: Arc::new(AtomicBool::new(false)),
            active_yt_meta: Arc::new(RwLock::new((String::new(), String::new(), String::new(), String::new()))),
            active_ws_clients: Arc::new(AtomicUsize::new(0)),
            vocal_phrases: Arc::new(RwLock::new(Vec::new())),
            embedded_lyrics: Arc::new(RwLock::new(None)),
            // Lazy 0-byte deques until live stage streaming actually begins!
            stage_pcm_in: Arc::new(Mutex::new(VecDeque::new())),
            stage_pcm_cv: Arc::new(Condvar::new()),
            stage_stems_out: Arc::new(Mutex::new(VecDeque::new())),
            stage_preroll_open: Arc::new(AtomicBool::new(false)),
            stage_reset_flag: Arc::new(AtomicBool::new(false)),
            sep_cancel: Arc::new(Mutex::new(Arc::new(AtomicBool::new(false)))),
            stem_engine_label: Arc::new(RwLock::new(String::new())),
            stage_upload: Mutex::new(None),
            cmd_tx_direct: Arc::new(Mutex::new(Vec::new())),
            cmd_tx_ai: Arc::new(Mutex::new(Vec::new())),
            running: Arc::new(AtomicBool::new(true)),
            xruns: Arc::new(AtomicU64::new(0)),
            active_session: Mutex::new(None),
        });

        // Start ultra-light background telemetry updater:
        // ZERO OS process scans when UI is closed to tray (`active_ws_clients == 0`),
        // and lean 2.5s refresh when console window is visible!
        let rt_sys = Arc::clone(&rt);
        let _ = thread::Builder::new()
            .name("sonaire-telemetry".into())
            .spawn(move || {
                let mut sys: Option<System> = None;
                let pid = Pid::from_u32(std::process::id());
                let n_cpus = thread::available_parallelism()
                    .map(|n| n.get() as f32)
                    .unwrap_or(1.0)
                    .max(1.0);
                while rt_sys.running.load(Ordering::Relaxed) {
                    if rt_sys.active_ws_clients.load(Ordering::Relaxed) == 0 {
                        // Drop System snapshot while in tray so zero handles/memory linger!
                        sys = None;
                        thread::sleep(Duration::from_millis(600));
                        continue;
                    }
                    let s = sys.get_or_insert_with(System::new);
                    s.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
                    if let Some(p) = s.process(pid) {
                        let ram_mb = p.memory() as f32 / (1024.0 * 1024.0);
                        let cpu_pct = p.cpu_usage() / n_cpus;
                        if let Ok(mut m) = rt_sys.meters.write() {
                            m.ram_mb = (ram_mb * 10.0).round() / 10.0;
                            m.cpu_pct = (cpu_pct * 10.0).round() / 10.0;
                            m.xruns = rt_sys.xruns.load(Ordering::Relaxed);
                        }
                    }
                    for _ in 0..5 {
                        if !rt_sys.running.load(Ordering::Relaxed)
                            || rt_sys.active_ws_clients.load(Ordering::Relaxed) == 0
                        {
                            break;
                        }
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            });

        // Event-driven Live Stage Studio Neural Separator worker (Condvar = 0.000% CPU & 0 wakeups when idle!)
        // Also automatically releases ONNX Runtime session after 45s of silence to return ~180 MB RAM to OS!
        let rt_stage = Arc::clone(&rt);
        let _ = thread::Builder::new()
            .name("sonaire-stage-sep".into())
            .spawn(move || {
                let mut neural_streamer: Option<LiveNeuralStemStreamer> = None;
                let mut neural_attempted = false;
                let mut fallback_engine: Option<SonaireStemEngine> = None;
                let hop_floats = STEM_HOP * 2;
                let mut in_blk = vec![0.0_f32; hop_floats];
                let mut out_v = vec![0.0_f32; hop_floats];
                let mut out_b = vec![0.0_f32; hop_floats];
                let mut neural_out: Vec<(f32, f32, f32, f32)> = Vec::new();

                while rt_stage.running.load(Ordering::Relaxed) {
                    let chunk: Vec<f32> = {
                        let mut q = rt_stage.stage_pcm_in.lock().unwrap();
                        if q.len() < hop_floats {
                            let (guard, timeout) = rt_stage
                                .stage_pcm_cv
                                .wait_timeout(q, Duration::from_secs(45))
                                .unwrap();
                            q = guard;
                            if timeout.timed_out() && q.is_empty() {
                                // Release idle ONNX session & buffers back to the OS!
                                neural_streamer = None;
                                neural_attempted = false;
                                fallback_engine = None;
                                neural_out = Vec::new();
                                q.shrink_to_fit();
                                continue;
                            }
                        }
                        if q.len() < hop_floats {
                            Vec::new()
                        } else {
                            let take = q.len().min(16_384) & !1;
                            let mut v = Vec::with_capacity(take);
                            for _ in 0..take {
                                if let Some(s) = q.pop_front() {
                                    v.push(s);
                                }
                            }
                            v
                        }
                    };
                    if chunk.is_empty() {
                        continue;
                    }

                    if rt_stage.stage_reset_flag.swap(false, Ordering::SeqCst) {
                        if let Some(ref mut ns) = neural_streamer {
                            ns.reset();
                        }
                    }

                    if neural_streamer.is_none() && !neural_attempted {
                        neural_attempted = true;
                        if let Ok(mp) = ensure_model_downloaded(MdxModelKind::Kara2, Some(&rt_stage.neural_status)) {
                            if let Ok(eng) = SonaireNeuralStemEngine::load(MdxModelKind::Kara2, &mp) {
                                if let Ok(mut st) = rt_stage.neural_status.write() {
                                    st.provider = eng.provider_label.clone();
                                    st.state = "ready".to_string();
                                }
                                neural_streamer = Some(LiveNeuralStemStreamer::new(eng));
                                if let Ok(mut t) = rt_stage.stage_telemetry.write() {
                                    t.neural_delay_secs = 9.2;
                                }
                            }
                        }
                    }

                    if let Some(ref mut ns) = neural_streamer {
                        neural_out.clear();
                        let was_active = ns.is_active();
                        if !was_active {
                            let bp = ns.buffer_progress();
                            let pct = (0.10 + bp * 0.85).clamp(0.10, 0.95);
                            let rem_s = ((1.0 - bp) * 7.4 + 1.8).ceil() as u32;
                            let msg = format!("Đang đệm & tách lời Studio MDX-Net ({:.0}% · ~{}s)...", pct * 100.0, rem_s);
                            rt_stage.set_stage_download_progress(pct, &msg);
                        }
                        if ns.push_48k_interleaved(&chunk, &mut neural_out).is_ok() && !neural_out.is_empty() {
                            if let Ok(mut out_q) = rt_stage.stage_stems_out.lock() {
                                while out_q.len() > 48_000 * 14 {
                                    out_q.pop_front();
                                }
                                out_q.extend(neural_out.iter().copied());
                            }
                            if let Ok(mut l) = rt_stage.stem_engine_label.write() {
                                *l = "Studio Neural MDX-Net KARA-2 (Live)".to_string();
                            }
                            if let Ok(mut ks) = rt_stage.karaoke_status.write() {
                                ks.separating = false;
                                ks.separate_progress = 1.0;
                                ks.has_stems = true;
                                ks.stage_stream_active = true;
                                ks.stem_engine_label = "Studio Neural MDX-Net KARA-2 (Live)".to_string();
                            }
                        }
                    } else {
                        // Offline fallback only when MDX-Net is unavailable
                        let eng = fallback_engine.get_or_insert_with(SonaireStemEngine::new);
                        for slice in chunk.chunks_exact(hop_floats) {
                            in_blk.copy_from_slice(slice);
                            eng.process_stereo_hop(&in_blk, &mut out_v, &mut out_b);
                            if let Ok(mut out_q) = rt_stage.stage_stems_out.lock() {
                                while out_q.len() > 16_000 {
                                    out_q.pop_front();
                                }
                                for f in 0..STEM_HOP {
                                    let idx = f * 2;
                                    out_q.push_back((out_b[idx], out_b[idx + 1], out_v[idx], out_v[idx + 1]));
                                }
                            }
                        }
                    }
                }
            });

        // Start lightweight background OTA auto-update checker (+5s after boot, then every 30 min)
        let rt_upd = Arc::clone(&rt);
        let _ = thread::Builder::new()
            .name("sonaire-ota-checker".into())
            .spawn(move || {
                // Wait 5s cleanly so audio & UI startup take 100% priority
                for _ in 0..50 {
                    if !rt_upd.running.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                while rt_upd.running.load(Ordering::Relaxed) {
                    let should_check = rt_upd
                        .updater
                        .read()
                        .map(|u| u.auto_check)
                        .unwrap_or(true);
                    if should_check {
                        let _ = check_for_update_now(&rt_upd.updater);
                    }
                    // Sleep 30 minutes in 1s slices for instant clean shutdown
                    for _ in 0..1800 {
                        if !rt_upd.running.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            });

        rt
    }

    pub fn push_stage_pcm(&self, interleaved_stereo: &[f32]) {
        if let Ok(mut q) = self.stage_pcm_in.lock() {
            // Allow up to 8s stereo input queue so 5.92s MDX-Net chunks never drop samples!
            while q.len() > 48_000 * 16 {
                q.pop_front();
            }
            q.extend(interleaved_stereo.iter().copied());
            self.stage_pcm_cv.notify_one();
        }
    }

    pub fn clear_stage_audio(&self) {
        self.stage_preroll_open.store(false, Ordering::SeqCst);
        self.stage_reset_flag.store(true, Ordering::SeqCst);
        if let Ok(mut q) = self.stage_pcm_in.lock() {
            q.clear();
            q.shrink_to_fit();
        }
        if let Ok(mut q) = self.stage_stems_out.lock() {
            q.clear();
            q.shrink_to_fit();
        }
    }

    pub fn push_direct_cmd(&self, cmd: AudioCommand) {
        if let Ok(mut q) = self.cmd_tx_direct.lock() {
            q.push(cmd);
        }
    }

    pub fn push_ai_cmd(&self, cmd: AudioCommand) {
        if let Ok(mut q) = self.cmd_tx_ai.lock() {
            q.push(cmd);
        }
    }

    pub fn bump_params_rev(&self) -> u64 {
        self.params_rev.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn stop_audio(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.stage_pcm_cv.notify_all();
        if let Ok(mut guard) = self.active_session.lock() {
            *guard = None;
        }
    }

    pub fn start_or_restart_audio(self: &Arc<Self>) -> Result<()> {
        // Stop any existing streams cleanly first
        {
            let mut guard = self.active_session.lock().unwrap();
            *guard = None;
        }

        let routing = self.routing.read().unwrap().clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let xruns = Arc::clone(&self.xruns);

        // Lock-free SPSC ring buffers
        let (mut mic_direct_tx, mut mic_direct_rx) = RingBuffer::<f32>::new(48_000 / 2);
        let (mut mic_ai_tx, mut mic_ai_rx) = RingBuffer::<f32>::new(48_000 * 2);
        let (mut mon_direct_tx, mut mon_direct_rx) = RingBuffer::<f32>::new(48_000 / 2);
        let (mut mon_ai_tx, mut mon_ai_rx) = RingBuffer::<f32>::new(48_000 * 2);
        let (mut vmic_tx, mut vmic_rx) = RingBuffer::<f32>::new(48_000 * 2);
        // Music feed from direct player to AI thread for exact synced Bus A mixing
        let (mut music_sync_tx, mut music_sync_rx) = RingBuffer::<f32>::new(48_000 * 2);

        // 1. Open Input Mic Stream
        let in_dev = find_input_device(routing.input_device.as_deref());
        let in_stream = if let Some(dev) = in_dev {
            let dev_name = device_friendly_name(&dev).unwrap_or_default();
            let (cfg, fmt) = pick_best_config(&dev, true)?;
            tracing::info!(
                "Opening Input Mic: '{}' ({} Hz, {} ch, {:?})",
                dev_name,
                cfg.sample_rate,
                cfg.channels,
                fmt
            );
            let ch = cfg.channels as usize;
            let xr = Arc::clone(&xruns);
            let err_fn = |err| tracing::error!("Input stream error: {}", err);

            let stream = match fmt {
                SampleFormat::F32 => dev.build_input_stream(
                    &cfg,
                    move |data: &[f32], _| {
                        for frame in data.chunks_exact(ch) {
                            let s = frame[0];
                            let _ = mic_direct_tx.push(s);
                            if mic_ai_tx.push(s).is_err() {
                                xr.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                SampleFormat::I16 => dev.build_input_stream(
                    &cfg,
                    move |data: &[i16], _| {
                        for frame in data.chunks_exact(ch) {
                            let s = frame[0] as f32 / 32768.0;
                            let _ = mic_direct_tx.push(s);
                            if mic_ai_tx.push(s).is_err() {
                                xr.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                _ => return Err(anyhow!("Unsupported input sample format {:?}", fmt)),
            };
            stream.play()?;
            Some(stream)
        } else {
            tracing::warn!("No microphone device detected!");
            None
        };

        // 2. Open Bus A Virtual Mic Output Stream (VB-Cable `CABLE Input`)
        let vmic_dev = find_output_device(routing.virtual_mic_device.as_deref(), true);
        let vmic_stream = if let Some(dev) = vmic_dev {
            let dev_name = device_friendly_name(&dev).unwrap_or_default();
            let (cfg, fmt) = pick_best_config(&dev, false)?;
            tracing::info!(
                "Opening Bus A Virtual Mic Output: '{}' ({} Hz, {} ch, {:?})",
                dev_name,
                cfg.sample_rate,
                cfg.channels,
                fmt
            );
            let ch = cfg.channels as usize;
            let err_fn = |err| tracing::error!("Virtual mic stream error: {}", err);

            let stream = match fmt {
                SampleFormat::F32 => dev.build_output_stream(
                    &cfg,
                    move |out: &mut [f32], _| {
                        for frame in out.chunks_exact_mut(ch) {
                            let l = vmic_rx.pop().unwrap_or(0.0);
                            let r = vmic_rx.pop().unwrap_or(l);
                            frame[0] = l;
                            if ch > 1 {
                                frame[1] = r;
                            }
                            for c in 2..ch {
                                frame[c] = 0.0;
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                SampleFormat::I16 => dev.build_output_stream(
                    &cfg,
                    move |out: &mut [i16], _| {
                        for frame in out.chunks_exact_mut(ch) {
                            let l = vmic_rx.pop().unwrap_or(0.0);
                            let r = vmic_rx.pop().unwrap_or(l);
                            frame[0] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                            if ch > 1 {
                                frame[1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                            }
                            for c in 2..ch {
                                frame[c] = 0;
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                _ => return Err(anyhow!("Unsupported vmic format {:?}", fmt)),
            };
            stream.play()?;
            Some(stream)
        } else {
            tracing::info!("VB-Cable not installed/selected yet — Bus A Virtual Mic standby.");
            None
        };

        // 3. Open Bus B Singer Headphone Monitor Stream (`Headphones (Dolby Atmos)`)
        let mon_dev = find_output_device(routing.monitor_device.as_deref(), false);
        let mon_params = Arc::clone(&self.params);
        let mon_stream = if let Some(dev) = mon_dev {
            let dev_name = device_friendly_name(&dev).unwrap_or_default();
            let (cfg, fmt) = pick_best_config(&dev, false)?;
            tracing::info!(
                "Opening Bus B Monitor Output: '{}' ({} Hz, {} ch, {:?})",
                dev_name,
                cfg.sample_rate,
                cfg.channels,
                fmt
            );
            let ch = cfg.channels as usize;
            let err_fn = |err| tracing::error!("Monitor stream error: {}", err);

            let stream = match fmt {
                SampleFormat::F32 => dev.build_output_stream(
                    &cfg,
                    move |out: &mut [f32], _| {
                        let use_post_ai = mon_params
                            .try_read()
                            .map(|p| p.monitor_source == MonitorSource::PostAi)
                            .unwrap_or(false);
                        // Drain whichever buffer is active (and discard idle buffer to avoid stale buildup)
                        if use_post_ai {
                            while mon_direct_rx.pop().is_ok() {}
                        } else {
                            while mon_ai_rx.pop().is_ok() {}
                        }
                        for frame in out.chunks_exact_mut(ch) {
                            let (l, r) = if use_post_ai {
                                let l = mon_ai_rx.pop().unwrap_or(0.0);
                                let r = mon_ai_rx.pop().unwrap_or(l);
                                (l, r)
                            } else {
                                let l = mon_direct_rx.pop().unwrap_or(0.0);
                                let r = mon_direct_rx.pop().unwrap_or(l);
                                (l, r)
                            };
                            frame[0] = l;
                            if ch > 1 {
                                frame[1] = r;
                            }
                            for c in 2..ch {
                                frame[c] = 0.0;
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                SampleFormat::I16 => dev.build_output_stream(
                    &cfg,
                    move |out: &mut [i16], _| {
                        let use_post_ai = mon_params
                            .try_read()
                            .map(|p| p.monitor_source == MonitorSource::PostAi)
                            .unwrap_or(false);
                        if use_post_ai {
                            while mon_direct_rx.pop().is_ok() {}
                        } else {
                            while mon_ai_rx.pop().is_ok() {}
                        }
                        for frame in out.chunks_exact_mut(ch) {
                            let (l, r) = if use_post_ai {
                                let l = mon_ai_rx.pop().unwrap_or(0.0);
                                let r = mon_ai_rx.pop().unwrap_or(l);
                                (l, r)
                            } else {
                                let l = mon_direct_rx.pop().unwrap_or(0.0);
                                let r = mon_direct_rx.pop().unwrap_or(l);
                                (l, r)
                            };
                            frame[0] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                            if ch > 1 {
                                frame[1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                            }
                            for c in 2..ch {
                                frame[c] = 0;
                            }
                        }
                    },
                    err_fn,
                    None,
                )?,
                _ => return Err(anyhow!("Unsupported monitor format {:?}", fmt)),
            };
            stream.play()?;
            Some(stream)
        } else {
            None
        };

        // 4. Spawn Fast Direct DSP + Karaoke Player Thread (2.5 ms blocks -> <15ms Monitor!)
        let rt_direct = Arc::clone(self);
        let stop_direct = Arc::clone(&stop_flag);
        let has_mic_input = in_stream.is_some();
        let direct_thread = thread::Builder::new()
            .name("dsp-direct-monitor".into())
            .spawn(move || {
                let mut strip = VocalStrip::new(ENGINE_SR as f32);
                let mut karaoke = KaraokePlayer::new(ENGINE_SR as f32);
                let mut raw_blk = [0.0_f32; DIRECT_HOP];
                let mut enrolling = false;
                let mut enroll_buf = Vec::<f32>::new();
                let mut last_meter_push = Instant::now();
                let mut next_no_mic_tick = Instant::now();
                let mut local_params = rt_direct.params.read().unwrap().clone();
                let mut local_rev = rt_direct.params_rev.load(Ordering::Relaxed);
                let mut prev_karaoke_active = false;
                strip.sync_filters(&local_params);

                while !stop_direct.load(Ordering::Relaxed) {
                    // Process UI commands (avoid allocating Vec when empty)
                    let cmds: Vec<AudioCommand> = rt_direct
                        .cmd_tx_direct
                        .lock()
                        .map(|mut q| if q.is_empty() { Vec::new() } else { std::mem::take(&mut *q) })
                        .unwrap_or_default();
                    if !cmds.is_empty() {
                        for cmd in cmds {
                            match cmd {
                                AudioCommand::ResetFx => strip.reset_fx(),
                                AudioCommand::ClearFeedbackNotches => strip.clear_feedback_notches(),
                                AudioCommand::LoadKaraokeTrack(t) => karaoke.load_track(t),
                                AudioCommand::InstallKaraokeStems { vocals, backing } => {
                                    karaoke.install_stems(vocals, backing)
                                }
                                AudioCommand::InstallKaraokeStemChunk {
                                    start_frame,
                                    vocals_chunk,
                                    backing_chunk,
                                    progress,
                                    auto_play_on_first,
                                } => {
                                    karaoke.install_stem_chunk(
                                        start_frame,
                                        &vocals_chunk,
                                        &backing_chunk,
                                        progress,
                                        auto_play_on_first,
                                    );
                                }
                                AudioCommand::KaraokePlay(play) => karaoke.playing = play,
                                AudioCommand::KaraokeSeek(s) => karaoke.seek_secs(s),
                                AudioCommand::StartEnrollCapture => {
                                    enrolling = true;
                                    enroll_buf.clear();
                                    enroll_buf.reserve(48_000 * 4);
                                    if let Ok(mut st) = rt_direct.enroll_status.write() {
                                        *st = "Đang ghi 4 giây giọng bạn... Hãy nói bình thường!".into();
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    // Sync cached SoundcardParams ONLY when user actually changed a knob/preset! (0 clones/sec idle!)
                    let cur_rev = rt_direct.params_rev.load(Ordering::Relaxed);
                    if cur_rev != local_rev {
                        if let Ok(p_guard) = rt_direct.params.read() {
                            local_params = p_guard.clone();
                            local_rev = cur_rev;
                            strip.sync_filters(&local_params);
                        }
                    }
                    let p = &local_params;

                    // Peek if live stage audio is waiting
                    let has_stage_ready = rt_direct
                        .stage_stems_out
                        .try_lock()
                        .map(|sq| {
                            let open = rt_direct.stage_preroll_open.load(Ordering::Relaxed);
                            (!open && sq.len() >= 4_800) || (open && sq.len() >= DIRECT_HOP)
                        })
                        .unwrap_or(false);

                    let direct_needed = (p.monitor_enabled && p.monitor_source == MonitorSource::DirectLowLatency)
                        || karaoke.playing
                        || has_stage_ready
                        || enrolling;

                    // ULTRA-LIGHT IDLE BYPASS (AI Voice / Meeting / Background Tray):
                    // Skip ALL VocalStrip / Reverb / Echo / Karaoke DSP & sleep 6ms instead of 1ms spin!
                    if !direct_needed {
                        let avail = mic_direct_rx.slots();
                        if avail < CLEAN_HOP {
                            thread::sleep(Duration::from_millis(6));
                            continue;
                        }
                        let mut pk = 0.0_f32;
                        let mut sum_sq = 0.0_f32;
                        let in_gain = if p.input_mute { 0.0 } else { db_to_lin(p.input_gain_db) };
                        let ui_open = rt_direct.active_ws_clients.load(Ordering::Relaxed) > 0;
                        let n_drain = avail.min(CLEAN_HOP * 2);
                        for _ in 0..n_drain {
                            let s = mic_direct_rx.pop().unwrap_or(0.0);
                            if ui_open {
                                let x = (s * in_gain).clamp(-1.0, 1.0);
                                pk = pk.max(x.abs());
                                sum_sq += x * x;
                            }
                        }
                        if ui_open && last_meter_push.elapsed() >= Duration::from_millis(50) {
                            last_meter_push = Instant::now();
                            let rms = (sum_sq / (n_drain.max(1) as f32)).sqrt();
                            if let Ok(mut m) = rt_direct.meters.write() {
                                m.in_peak_db = crate::dsp::dynamics::lin_to_db(pk);
                                m.in_rms_db = crate::dsp::dynamics::lin_to_db(rms);
                                m.dsp_ms = 0.0;
                            }
                            if let Ok(mut ks) = rt_direct.karaoke_status.write() {
                                let prev_sep = ks.separating;
                                let prev_prog = ks.separate_progress;
                                let lbl = rt_direct.stem_engine_label.read().map(|s| s.clone()).unwrap_or_default();
                                *ks = karaoke.status();
                                ks.separating = prev_sep;
                                ks.separate_progress = prev_prog;
                                ks.stem_engine_label = lbl;
                            }
                        }
                        continue;
                    }

                    if has_mic_input {
                        // Strictly pace Karaoke & Direct Monitor to the 48 kHz hardware mic clock
                        // so we NEVER over-drain `stage_stems_out` or `karaoke` between 10ms WASAPI bursts!
                        if mic_direct_rx.slots() < DIRECT_HOP {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        // Keep latency ultra-low: if backlog > 20ms, drop oldest mic samples
                        while mic_direct_rx.slots() > DIRECT_HOP * 8 {
                            let _ = mic_direct_rx.pop();
                        }
                        for s in &mut raw_blk {
                            *s = mic_direct_rx.pop().unwrap_or(0.0);
                        }
                    } else {
                        // No physical mic attached: pace Karaoke precisely at 48 kHz (2.5 ms / 120 frames)
                        let now = Instant::now();
                        if now < next_no_mic_tick {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        next_no_mic_tick = if now.duration_since(next_no_mic_tick) > Duration::from_millis(50) {
                            now + Duration::from_micros(2500)
                        } else {
                            next_no_mic_tick + Duration::from_micros(2500)
                        };
                        raw_blk.fill(0.0);
                    }

                    let in_gain = if p.input_mute {
                        0.0
                    } else {
                        db_to_lin(p.input_gain_db) * if p.phase_invert { -1.0 } else { 1.0 }
                    };

                    // Capture 4 seconds of clean dry mic for Voice Lock enrollment
                    if enrolling {
                        for &s in &raw_blk {
                            enroll_buf.push((s * in_gain).clamp(-1.0, 1.0));
                        }
                        let pct = ((enroll_buf.len() as f32 / (48_000.0 * 4.0)) * 100.0).min(100.0);
                        if let Ok(mut st) = rt_direct.enroll_status.write() {
                            *st = format!("Đang ghi giọng bạn... {:.0}%", pct);
                        }
                        if enroll_buf.len() >= 48_000 * 4 {
                            enrolling = false;
                            let captured = std::mem::take(&mut enroll_buf);
                            let rt_enc = Arc::clone(&rt_direct);
                            let mode = p.ai_voice_lock_mode.clone();
                            thread::spawn(move || {
                                if let Ok(mut st) = rt_enc.enroll_status.write() {
                                    *st = "Đang trích xuất vân tay giọng BenniX VoicePrint-48...".into();
                                }
                                match BenniXVoicePrint::enroll_from_pcm_48k(&captured) {
                                    Some(vp) => {
                                        let summary = format!(
                                            "Đã khóa giọng bạn (BenniX VoicePrint-48 · F0 ≈ {:.0} Hz · {} khung!)",
                                            vp.f0_median_hz, vp.enrolled_frames
                                        );
                                        rt_enc.push_ai_cmd(AudioCommand::SetVoicePrint {
                                            voiceprint: vp,
                                            mode,
                                        });
                                        if let Ok(mut st) = rt_enc.enroll_status.write() {
                                            *st = summary;
                                        }
                                        if let Ok(mut m) = rt_enc.meters.write() {
                                            m.voice_lock_enrolled = true;
                                        }
                                    }
                                    None => {
                                        if let Ok(mut st) = rt_enc.enroll_status.write() {
                                            *st = "Chưa thu đủ giọng rõ trong 4 giây — hãy nói to rõ hơn gần micro!".into();
                                        }
                                    }
                                }
                            });
                        }
                    }

                    let t_dsp = Instant::now();
                    let mon_gain = if p.monitor_enabled {
                        db_to_lin(p.monitor_volume_db)
                    } else {
                        0.0
                    };
                    let ai_sync_samples = if p.music_latency_sync && p.ai_model != AiModelChoice::Bypass {
                        CLEAN_HOP // exact 10.0 ms SONAIRE Core 48 kHz OLA latency!
                    } else {
                        0
                    };

                    let mut in_scaled = [0.0_f32; DIRECT_HOP];
                    let mut mon_peak_l = 0.0_f32;
                    let mut mon_peak_r = 0.0_f32;

                    // Smooth anti-stutter jitter absorber on live separated Stage frames (100ms pre-roll!)
                    let mut stage_blk: [Option<(f32, f32, f32, f32)>; DIRECT_HOP] = [None; DIRECT_HOP];
                    let mut has_stage_audio = false;
                    if let Ok(mut sq) = rt_direct.stage_stems_out.try_lock() {
                        let open = rt_direct.stage_preroll_open.load(Ordering::Relaxed);
                        if (!open && sq.len() >= 4_800) || (open && sq.len() >= DIRECT_HOP) {
                            if !open {
                                rt_direct.stage_preroll_open.store(true, Ordering::Relaxed);
                            }
                            has_stage_audio = true;
                            for slot in &mut stage_blk {
                                *slot = sq.pop_front();
                            }
                        } else if open && sq.is_empty() {
                            rt_direct.stage_preroll_open.store(false, Ordering::Relaxed);
                        }
                    }
                    let music_mon_gain = db_to_lin(p.monitor_volume_db);
                    let karaoke_active = karaoke.playing || has_stage_audio;
                    // Seed a 20 ms stereo cushion on karaoke start so `sonaire-core-worker` never races ahead by 0.5 ms!
                    if karaoke_active && !prev_karaoke_active {
                        for _ in 0..(960 * 2) {
                            let _ = music_sync_tx.push(0.0);
                        }
                    }
                    prev_karaoke_active = karaoke_active;

                    for i in 0..DIRECT_HOP {
                        let x = (raw_blk[i] * in_gain).clamp(-1.0, 1.0);
                        in_scaled[i] = x;

                        let (vl, vr) = strip.process_vocal(x, &p);
                        let ((ml, mr), (sml, smr)) = karaoke.next_frame(
                            p.music_volume_db,
                            p.music_vocal_guide,
                            p.music_key_semitones,
                            p.music_ducking,
                            x.abs(),
                            ai_sync_samples,
                            p.vocal_filter_mode,
                            p.vocal_filter_sensitivity,
                            stage_blk[i],
                        );

                        // Send synced karaoke beat to Bus A AI thread
                        let _ = music_sync_tx.push(sml);
                        let _ = music_sync_tx.push(smr);

                        if p.monitor_source == MonitorSource::DirectLowLatency {
                            let mus_g = if p.monitor_enabled || karaoke_active {
                                music_mon_gain
                            } else {
                                0.0
                            };
                            let mix_l = vl * mon_gain + ml * mus_g;
                            let mix_r = vr * mon_gain + mr * mus_g;
                            let (ol, or) = strip.limiter.process_stereo(mix_l, mix_r, p.limiter_ceiling_db);
                            mon_peak_l = mon_peak_l.max(ol.abs());
                            mon_peak_r = mon_peak_r.max(or.abs());
                            let _ = mon_direct_tx.push(ol);
                            let _ = mon_direct_tx.push(or);
                        }
                    }

                    let dsp_ms = t_dsp.elapsed().as_secs_f32() * 1000.0;

                    if last_meter_push.elapsed() >= Duration::from_millis(50)
                        && (rt_direct.active_ws_clients.load(Ordering::Relaxed) > 0 || karaoke_active)
                    {
                        last_meter_push = Instant::now();
                        let (in_pk, in_rms) = block_peak_rms_db(&in_scaled);
                        if let Ok(mut m) = rt_direct.meters.write() {
                            m.in_peak_db = in_pk;
                            m.in_rms_db = in_rms;
                            m.dsp_ms = (dsp_ms * 100.0).round() / 100.0;
                            if p.monitor_source == MonitorSource::DirectLowLatency {
                                m.gate_open = strip.gate_open();
                                m.comp_gr_db = strip.comp_gr_db();
                                m.feedback_locked_hz = strip.feedback_locked_hz();
                                m.mon_peak_l_db = crate::dsp::dynamics::lin_to_db(mon_peak_l);
                                m.mon_peak_r_db = crate::dsp::dynamics::lin_to_db(mon_peak_r);
                                m.monitor_latency_ms = 11.5;
                            }
                        }
                        if let Ok(mut ks) = rt_direct.karaoke_status.write() {
                            let prev_sep = ks.separating;
                            let prev_prog = ks.separate_progress;
                            let lbl = rt_direct
                                .stem_engine_label
                                .read()
                                .map(|s| s.clone())
                                .unwrap_or_default();
                            *ks = karaoke.status();
                            ks.separating = prev_sep;
                            ks.separate_progress = prev_prog;
                            ks.stem_engine_label = lbl;
                        }
                    }
                }
            })?;

        // 5. Spawn 100% Native Rust SONAIRE Core 48 kHz + Bus A Virtual Mic + Recorder Thread
        let rt_ai = Arc::clone(self);
        let stop_ai = Arc::clone(&stop_flag);
        let ai_thread = thread::Builder::new()
            .name("sonaire-core-worker".into())
            .spawn(move || {
                let mut strip = VocalStrip::new(ENGINE_SR as f32);
                let mut clean_engine = SonaireCleanEngine::new();
                let mut active_mode: Option<AiModelChoice> = None;

                let mut recent_ms: VecDeque<f32> = VecDeque::with_capacity(64);
                let mut recorder: Option<(hound::WavWriter<std::io::BufWriter<std::fs::File>>, u64)> = None;
                let mut accum_48k: Vec<f32> = Vec::with_capacity(CLEAN_HOP * 4);
                let mut cleaned_48k = [0.0_f32; CLEAN_HOP];
                let mut silent_hops = 0_u32;
                let mut local_params = rt_ai.params.read().unwrap().clone();
                let mut local_rev = rt_ai.params_rev.load(Ordering::Relaxed);
                let mut last_meter_push = Instant::now();
                strip.sync_filters(&local_params);

                while !stop_ai.load(Ordering::Relaxed) {
                    let needed_48k = CLEAN_HOP; // 480 samples = 10.0 ms ultra-low latency!
                    while accum_48k.len() < needed_48k {
                        if let Ok(s) = mic_ai_rx.pop() {
                            accum_48k.push(s);
                        } else {
                            break;
                        }
                    }

                    // Process pending commands promptly even while waiting for audio
                    let cmds: Vec<AudioCommand> = rt_ai
                        .cmd_tx_ai
                        .lock()
                        .map(|mut q| if q.is_empty() { Vec::new() } else { std::mem::take(&mut *q) })
                        .unwrap_or_default();

                    for cmd in cmds {
                        match cmd {
                            AudioCommand::ResetFx => {
                                strip.reset_fx();
                                clean_engine.reset();
                            }
                            AudioCommand::ClearFeedbackNotches => strip.clear_feedback_notches(),
                            AudioCommand::SetVoicePrint { voiceprint, mode } => {
                                clean_engine.set_voiceprint(Some(voiceprint), mode);
                            }
                            AudioCommand::ClearVoiceLock => {
                                clean_engine.set_voiceprint(None, "neutral".to_string());
                            }
                            AudioCommand::StartRecording(path) => {
                                let spec = hound::WavSpec {
                                    channels: 2,
                                    sample_rate: ENGINE_SR,
                                    bits_per_sample: 16,
                                    sample_format: hound::SampleFormat::Int,
                                };
                                match hound::WavWriter::create(&path, spec) {
                                    Ok(w) => {
                                        recorder = Some((w, 0));
                                        if let Ok(mut lp) = rt_ai.last_recording_path.write() {
                                            *lp = Some(path.display().to_string());
                                        }
                                    }
                                    Err(e) => tracing::error!("Failed to start recording: {}", e),
                                }
                            }
                            AudioCommand::StopRecording => {
                                if let Some((w, _)) = recorder.take() {
                                    let _ = w.finalize();
                                }
                                if let Ok(mut m) = rt_ai.meters.write() {
                                    m.recording = false;
                                }
                            }
                            _ => {}
                        }
                    }

                    if accum_48k.len() < needed_48k {
                        // Even when no physical mic stream is producing samples, keep Karaoke music playing smoothly!
                        if music_sync_rx.slots() >= needed_48k * 2 {
                            accum_48k.resize(needed_48k, 0.0);
                        } else {
                            // Adaptive sleep cuts wakeups by 4x compared to 1ms spin!
                            let rem = needed_48k - accum_48k.len();
                            let sleep_ms = if rem > 240 { 4 } else { 2 };
                            thread::sleep(Duration::from_millis(sleep_ms));
                            continue;
                        }
                    }

                    // Sync cached SoundcardParams ONLY when params_rev changes! (0 heap clones/sec idle!)
                    let cur_rev = rt_ai.params_rev.load(Ordering::Relaxed);
                    if cur_rev != local_rev {
                        if let Ok(p_guard) = rt_ai.params.read() {
                            local_params = p_guard.clone();
                            local_rev = cur_rev;
                            strip.sync_filters(&local_params);
                        }
                    }
                    let p = &local_params;

                    // Instant zero-stall profile switching on SONAIRE Core 48 kHz
                    if active_mode.as_ref() != Some(&p.ai_model) {
                        active_mode = Some(p.ai_model.clone());
                        let (lbl, lat_ms) = match p.ai_model {
                            AiModelChoice::SeBase48k => ("SONAIRE Core 48k · Studio (10 ms)", 12.0),
                            AiModelChoice::SePro48k => ("SONAIRE Core 48k · Pro Dereverb (10 ms)", 12.0),
                            AiModelChoice::Base16k => ("SONAIRE Ultra-Light 48k · Eco (<0.3% CPU)", 12.0),
                            AiModelChoice::VoiceLock16k => ("SONAIRE VoiceLock-48 · Khóa giọng riêng", 12.0),
                            AiModelChoice::Bypass => ("Bypass (0 ms · Direct Studio DSP)", 10.0),
                        };
                        tracing::info!("SONAIRE Core profile active: {}", lbl);
                        if let Ok(mut m) = rt_ai.meters.write() {
                            m.active_model_label = lbl.to_string();
                            m.total_latency_ms = lat_ms;
                            if p.ai_model == AiModelChoice::Bypass {
                                m.ai_infer_ms = 0.0;
                                m.ai_p95_ms = 0.0;
                            }
                        }
                    }

                    // Zero-work mute fast path when mic is muted & no music/recording needed!
                    if p.input_mute && !p.send_music_to_virtual_mic && recorder.is_none() && music_sync_rx.slots() == 0 {
                        accum_48k.drain(..needed_48k);
                        for _ in 0..needed_48k {
                            let _ = vmic_tx.push(0.0);
                            let _ = vmic_tx.push(0.0);
                        }
                        if last_meter_push.elapsed() >= Duration::from_millis(50)
                            && rt_ai.active_ws_clients.load(Ordering::Relaxed) > 0
                        {
                            last_meter_push = Instant::now();
                            if let Ok(mut m) = rt_ai.meters.write() {
                                m.ai_peak_db = -96.0;
                                m.vmic_peak_l_db = -96.0;
                                m.vmic_peak_r_db = -96.0;
                            }
                        }
                        continue;
                    }

                    // Apply input gain & mute before SONAIRE Core
                    let in_gain = if p.input_mute {
                        0.0
                    } else {
                        db_to_lin(p.input_gain_db) * if p.phase_invert { -1.0 } else { 1.0 }
                    };
                    let mut peak_raw = 0.0_f32;
                    for s in &mut accum_48k[..needed_48k] {
                        *s = (*s * in_gain).clamp(-1.0, 1.0);
                        peak_raw = peak_raw.max(s.abs());
                    }

                    // Smart idle power-save check (if enabled and mic is muted/dead silent > 1.2s)
                    if peak_raw < 1e-4 {
                        silent_hops = silent_hops.saturating_add(1);
                    } else {
                        silent_hops = 0;
                    }
                    let skip_ai_idle = p.ai_idle_power_save && silent_hops > 120;

                    let mut hop_ms = 0.0_f32;
                    let mut vl_activity = 0.0_f32;

                    if p.ai_model == AiModelChoice::Bypass {
                        cleaned_48k.copy_from_slice(&accum_48k[..needed_48k]);
                    } else if skip_ai_idle {
                        cleaned_48k.fill(0.0);
                    } else {
                        if clean_engine.voice_lock_mode != p.ai_voice_lock_mode {
                            clean_engine.voice_lock_mode = p.ai_voice_lock_mode.clone();
                        }
                        let (dereverb, enable_vl) = match p.ai_model {
                            AiModelChoice::SeBase48k => (0.35, false),
                            AiModelChoice::SePro48k => (0.72, false),
                            AiModelChoice::Base16k => (0.0, false),
                            AiModelChoice::VoiceLock16k => (0.25, true),
                            AiModelChoice::Bypass => (0.0, false),
                        };
                        let eff_sup = match p.ai_attenuation_limit_db {
                            Some(lim) => p.ai_suppression_pct.min((lim / 40.0) * 100.0),
                            None => p.ai_suppression_pct,
                        };
                        let t0 = Instant::now();
                        clean_engine.process_hop(
                            &accum_48k[..needed_48k],
                            &mut cleaned_48k,
                            eff_sup,
                            dereverb,
                            enable_vl,
                            p.ai_input_gain_guard,
                        );
                        hop_ms = t0.elapsed().as_secs_f32() * 1000.0;
                        vl_activity = clean_engine.last_voice_lock_activity;
                        if recent_ms.len() >= 40 {
                            recent_ms.pop_front();
                        }
                        recent_ms.push_back(hop_ms);
                    }

                    accum_48k.drain(..needed_48k);

                    // Run Studio Vocal Strip on Post-AI clean vocal + mix Latency-Synced Karaoke Beat!
                    let vmic_gain = if p.virtual_mic_enabled {
                        db_to_lin(p.virtual_mic_volume_db)
                    } else {
                        0.0
                    };
                    let mon_gain = if p.monitor_enabled {
                        db_to_lin(p.monitor_volume_db)
                    } else {
                        0.0
                    };
                    // Karaoke music ALWAYS plays cleanly through headphones/speakers even when mic self-monitor is off!
                    let music_mon_gain = db_to_lin(p.monitor_volume_db);

                    let (ai_pk, _) = block_peak_rms_db(&cleaned_48k);
                    let mut v_pk_l = 0.0_f32;
                    let mut v_pk_r = 0.0_f32;
                    let mut pm_pk_l = 0.0_f32;
                    let mut pm_pk_r = 0.0_f32;

                    for &x in &cleaned_48k {
                        let (vl, vr) = strip.process_vocal(x, &p);
                        let sml = music_sync_rx.pop().unwrap_or(0.0);
                        let smr = music_sync_rx.pop().unwrap_or(0.0);

                        let (ml, mr) = if p.send_music_to_virtual_mic {
                            (sml, smr)
                        } else {
                            (0.0, 0.0)
                        };

                        let (ol, or) = strip.limiter.process_stereo(
                            (vl + ml) * vmic_gain,
                            (vr + mr) * vmic_gain,
                            p.limiter_ceiling_db,
                        );
                        v_pk_l = v_pk_l.max(ol.abs());
                        v_pk_r = v_pk_r.max(or.abs());

                        let _ = vmic_tx.push(ol);
                        let _ = vmic_tx.push(or);

                        if p.monitor_source == MonitorSource::PostAi {
                            let (pm_l, pm_r) = strip.limiter.process_stereo(
                                vl * mon_gain + sml * music_mon_gain,
                                vr * mon_gain + smr * music_mon_gain,
                                p.limiter_ceiling_db,
                            );
                            pm_pk_l = pm_pk_l.max(pm_l.abs());
                            pm_pk_r = pm_pk_r.max(pm_r.abs());
                            let _ = mon_ai_tx.push(pm_l);
                            let _ = mon_ai_tx.push(pm_r);
                        }

                        if let Some((ref mut w, ref mut frames_written)) = recorder {
                            let _ = w.write_sample((ol.clamp(-1.0, 1.0) * 32767.0) as i16);
                            let _ = w.write_sample((or.clamp(-1.0, 1.0) * 32767.0) as i16);
                            *frames_written += 1;
                        }
                    }

                    // Update live telemetry meters ONLY at 20Hz when UI is open OR karaoke/recorder active!
                    if last_meter_push.elapsed() >= Duration::from_millis(50)
                        && (rt_ai.active_ws_clients.load(Ordering::Relaxed) > 0 || recorder.is_some() || pm_pk_l > 0.001)
                    {
                        last_meter_push = Instant::now();
                        let p95 = if recent_ms.is_empty() {
                            0.0
                        } else {
                            let mut sorted: Vec<f32> = recent_ms.iter().copied().collect();
                            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                            sorted[((sorted.len() as f32 * 0.95) as usize).min(sorted.len() - 1)]
                        };

                        if let Ok(mut m) = rt_ai.meters.write() {
                            m.ai_peak_db = ai_pk;
                            m.ai_infer_ms = (hop_ms * 100.0).round() / 100.0;
                            m.ai_p95_ms = (p95 * 100.0).round() / 100.0;
                            m.vmic_peak_l_db = crate::dsp::dynamics::lin_to_db(v_pk_l);
                            m.vmic_peak_r_db = crate::dsp::dynamics::lin_to_db(v_pk_r);
                            m.voice_lock_activity = vl_activity;
                            if p.monitor_source == MonitorSource::PostAi {
                                m.gate_open = strip.gate_open();
                                m.comp_gr_db = strip.comp_gr_db();
                                m.mon_peak_l_db = crate::dsp::dynamics::lin_to_db(pm_pk_l);
                                m.mon_peak_r_db = crate::dsp::dynamics::lin_to_db(pm_pk_r);
                                m.monitor_latency_ms = m.total_latency_ms;
                            }
                            if let Some((_, fw)) = &recorder {
                                m.recording = true;
                                m.recording_secs = *fw as f32 / ENGINE_SR as f32;
                            }
                        }
                    }
                }

                if let Some((w, _)) = recorder.take() {
                    let _ = w.finalize();
                }
            })?;

        let mut guard = self.active_session.lock().unwrap();
        *guard = Some(ActiveAudioSession {
            stop_flag,
            _in_stream: in_stream,
            _vmic_stream: vmic_stream,
            _mon_stream: mon_stream,
            direct_thread: Some(direct_thread),
            ai_thread: Some(ai_thread),
        });
        Ok(())
    }

    /// Decode a karaoke audio file (MP3/WAV/FLAC/OGG/M4A) and run Studio MDX-Net progressive separation!
    pub fn load_karaoke_file(self: &Arc<Self>, path: &Path, auto_separate: bool) -> Result<String> {
        self.load_karaoke_file_with_meta(path, None, None, None, auto_separate, true)
    }

    pub fn load_karaoke_file_with_meta(
        self: &Arc<Self>,
        path: &Path,
        title_override: Option<String>,
        artist_override: Option<String>,
        thumb_override: Option<String>,
        auto_separate: bool,
        auto_play_on_first: bool,
    ) -> Result<String> {
        let mut track = decode_audio_to_48k_stereo(path)?;
        if let Some(t) = title_override {
            if !t.trim().is_empty() {
                track.name = t;
            }
        }
        if let Some(a) = artist_override {
            track.artist = a;
        }
        if let Some(th) = thumb_override {
            track.thumbnail = th;
        }
        let name = track.name.clone();
        if let Ok(mut el) = self.embedded_lyrics.write() {
            *el = track.embedded_lyrics.clone();
        }
        // Quick initial phrase map (refined with pure MDX-Net isolated vocals once separation completes!)
        let init_phrases = crate::server::lyrics::detect_vocal_phrases_48k(&track.original);
        if let Ok(mut vp) = self.vocal_phrases.write() {
            *vp = init_phrases;
        }
        let original_copy = if auto_separate {
            Some(track.original.clone())
        } else {
            None
        };
        self.clear_stage_audio();
        self.push_direct_cmd(AudioCommand::LoadKaraokeTrack(track));

        if let Some(orig) = original_copy {
            self.trigger_karaoke_separation_from_buf(orig, auto_play_on_first);
        } else if auto_play_on_first {
            self.push_direct_cmd(AudioCommand::KaraokePlay(true));
        }
        Ok(name)
    }

    pub fn trigger_karaoke_separation_from_buf(
        self: &Arc<Self>,
        orig_interleaved: Vec<f32>,
        auto_play_on_first: bool,
    ) {
        // Cancel any previous in-flight track separation immediately
        let new_cancel = Arc::new(AtomicBool::new(false));
        {
            let mut guard = self.sep_cancel.lock().unwrap();
            guard.store(true, Ordering::SeqCst);
            *guard = Arc::clone(&new_cancel);
        }

        let rt = Arc::clone(self);
        let prefer_hq = self.hq_sep_mode.load(Ordering::Relaxed);
        thread::spawn(move || {
            if let Ok(mut ks) = rt.karaoke_status.write() {
                ks.separating = true;
                ks.separate_progress = 0.02;
            }
            let total_steps_50ms = (orig_interleaved.len() / 2) / 2_400;
            let mut vocal_rms_50ms = vec![0.0_f32; total_steps_50ms];
            let engine_label = separate_track_best_progressive(
                &orig_interleaved,
                prefer_hq,
                Some(&rt.neural_status),
                &new_cancel,
                |prog, start_frame, voc_chunk, bak_chunk| {
                    if new_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    // Capture 50 ms RMS directly from MDX-Net isolated vocals stem (~16 KB, <0.5 ms!)
                    let n_frames = voc_chunk.len() / 2;
                    let mut f = 0usize;
                    while f + 2_400 <= n_frames {
                        let step_idx = (start_frame + f) / 2_400;
                        if step_idx < vocal_rms_50ms.len() {
                            let mut sum_sq = 0.0_f32;
                            for k in 0..2_400 {
                                let base = (f + k) * 2;
                                let m = 0.5 * (voc_chunk[base] + voc_chunk[base + 1]);
                                sum_sq += m * m;
                            }
                            vocal_rms_50ms[step_idx] = (sum_sq / 2_400.0).sqrt();
                        }
                        f += 2_400;
                    }
                    rt.push_direct_cmd(AudioCommand::InstallKaraokeStemChunk {
                        start_frame,
                        vocals_chunk: voc_chunk,
                        backing_chunk: bak_chunk,
                        progress: prog,
                        auto_play_on_first,
                    });
                    if let Ok(mut ks) = rt.karaoke_status.write() {
                        ks.separating = prog < 0.999;
                        ks.separate_progress = prog;
                        ks.has_stems = true;
                    }
                },
            );
            if !new_cancel.load(Ordering::Relaxed) {
                let exact_phrases = crate::server::lyrics::detect_vocal_phrases_from_rms_50ms(&vocal_rms_50ms);
                if !exact_phrases.is_empty() {
                    if let Ok(mut vp) = rt.vocal_phrases.write() {
                        *vp = exact_phrases;
                    }
                }
                if let Ok(mut l) = rt.stem_engine_label.write() {
                    *l = engine_label;
                }
                if let Ok(mut ks) = rt.karaoke_status.write() {
                    ks.separating = false;
                    ks.separate_progress = 1.0;
                    ks.has_stems = true;
                }
            }
        });
    }

    /// Cache directory for downloaded authenticated YouTube Karaoke tracks.
    fn karaoke_cache_dir(&self) -> PathBuf {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("SONAIRE by BenniX").join("karaoke_cache"))
            .unwrap_or_else(|| self.root_dir.join("karaoke_cache"));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn youtube_cache_path(&self, video_id: &str) -> PathBuf {
        self.karaoke_cache_dir().join(format!("yt_{}.m4a", video_id))
    }

    /// Check if this YouTube track is already cached locally (`.m4a` or Chromium-decoded `.wav`).
    pub fn find_cached_youtube_track(&self, video_id: &str) -> Option<PathBuf> {
        let dir = self.karaoke_cache_dir();
        for ext in ["m4a", "wav"] {
            let p = dir.join(format!("yt_{}.{}", video_id, ext));
            if let Ok(meta) = std::fs::metadata(&p) {
                if meta.len() >= 40_000 {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn set_stage_download_progress(&self, pct: f32, msg: &str) {
        if let Ok(mut l) = self.stem_engine_label.write() {
            *l = msg.to_string();
        }
        if let Ok(mut ks) = self.karaoke_status.write() {
            ks.separating = true;
            ks.separate_progress = pct.clamp(0.02, 0.95);
            ks.stem_engine_label = msg.to_string();
        }
    }

    pub fn begin_stage_audio_upload(&self, video_id: &str, ext: &str, sample_rate: u32, channels: u16) {
        if let Ok(mut g) = self.stage_upload.lock() {
            *g = Some(StageAudioUpload {
                video_id: video_id.to_string(),
                ext: ext.to_string(),
                sample_rate,
                channels,
                data: Vec::with_capacity(4 * 1024 * 1024),
            });
        }
    }

    pub fn append_stage_audio_chunk(&self, video_id: &str, chunk: &[u8]) {
        if let Ok(mut g) = self.stage_upload.lock() {
            if let Some(ref mut up) = *g {
                if up.video_id == video_id {
                    up.data.extend_from_slice(chunk);
                }
            }
        }
    }

    /// Finalize in-browser authenticated audio upload (M4A or Chromium-decoded 48 kHz PCM16 WAV),
    /// destroy the ephemeral WebView2 immediately (0 MB Chrome RAM!), and start MDX-Net progressive playback!
    pub fn finish_stage_audio_upload<F>(self: &Arc<Self>, video_id: String, on_done: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let upload = self
            .stage_upload
            .lock()
            .ok()
            .and_then(|mut g| {
                if g.as_ref().map(|u| u.video_id == video_id).unwrap_or(false) {
                    g.take()
                } else {
                    None
                }
            });
        let Some(up) = upload else { return };
        if up.data.len() < 16_000 {
            return;
        }

        let rt = Arc::clone(self);
        thread::spawn(move || {
            let (expected_vid, title, artist, thumb) = rt
                .active_yt_meta
                .read()
                .map(|m| m.clone())
                .unwrap_or_default();
            if !expected_vid.is_empty() && expected_vid != up.video_id {
                return;
            }

            let dir = rt.karaoke_cache_dir();
            let dst = if up.ext == "pcm16" {
                let wav_path = dir.join(format!("yt_{}.wav", up.video_id));
                let part_path = dir.join(format!("yt_{}.wav.part", up.video_id));
                let spec = hound::WavSpec {
                    channels: up.channels.max(1),
                    sample_rate: up.sample_rate.max(8_000),
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                match hound::WavWriter::create(&part_path, spec) {
                    Ok(mut w) => {
                        for pair in up.data.chunks_exact(2) {
                            let s = i16::from_le_bytes([pair[0], pair[1]]);
                            let _ = w.write_sample(s);
                        }
                        if w.finalize().is_ok() {
                            let _ = std::fs::remove_file(&wav_path);
                            if std::fs::rename(&part_path, &wav_path).is_err() {
                                let _ = std::fs::remove_file(&part_path);
                                return;
                            }
                        } else {
                            let _ = std::fs::remove_file(&part_path);
                            return;
                        }
                    }
                    Err(e) => {
                        tracing::error!("Failed creating cached WAV: {}", e);
                        return;
                    }
                }
                wav_path
            } else {
                let m4a_path = dir.join(format!("yt_{}.m4a", up.video_id));
                let part_path = dir.join(format!("yt_{}.m4a.part", up.video_id));
                if std::fs::write(&part_path, &up.data).is_err() {
                    return;
                }
                let _ = std::fs::remove_file(&m4a_path);
                if std::fs::rename(&part_path, &m4a_path).is_err() {
                    let _ = std::fs::remove_file(&part_path);
                    return;
                }
                m4a_path
            };

            // Destroy ephemeral stage WebView immediately -> 0% Chrome CPU & 0 MB YouTube RAM!
            on_done();
            rt.set_stage_download_progress(0.12, "Đang tách lời Studio Neural MDX-Net (~2.5 giây)...");

            let t_opt = if title.is_empty() { None } else { Some(title) };
            let a_opt = if artist.is_empty() { None } else { Some(artist) };
            let th_opt = if thumb.is_empty() { None } else { Some(thumb) };
            if let Err(e) = rt.load_karaoke_file_with_meta(&dst, t_opt, a_opt, th_opt, true, true) {
                tracing::error!("Failed decoding in-browser captured track {:?}: {}", dst, e);
            }
        });
    }

    /// Download an authenticated `googlevideo.com` M4A stream captured from hidden WebView2,
    /// stop hidden WebView2 immediately (0% Chromium CPU!), and run Studio MDX-Net progressive playback!
    pub fn ingest_youtube_audio_url<F>(
        self: &Arc<Self>,
        video_id: String,
        url: String,
        user_agent: String,
        on_stop_hidden: F,
    ) where
        F: FnOnce() + Send + 'static,
    {
        let rt = Arc::clone(self);
        thread::spawn(move || {
            let (expected_vid, title, artist, thumb) = rt
                .active_yt_meta
                .read()
                .map(|m| m.clone())
                .unwrap_or_default();
            if !expected_vid.is_empty() && expected_vid != video_id {
                return;
            }
            let dst = rt.youtube_cache_path(&video_id);
            if !dst.is_file() {
                if let Err(e) = crate::server::yt_search::download_stream_to_file(&url, &user_agent, &dst) {
                    tracing::warn!("Direct M4A capture fallback to live neural stream: {}", e);
                    return;
                }
            }
            // Stop hidden YouTube <video> immediately so zero duplicate sound & 0% Chrome CPU!
            on_stop_hidden();
            let t_opt = if title.is_empty() { None } else { Some(title) };
            let a_opt = if artist.is_empty() { None } else { Some(artist) };
            let th_opt = if thumb.is_empty() { None } else { Some(thumb) };
            if let Err(e) = rt.load_karaoke_file_with_meta(&dst, t_opt, a_opt, th_opt, true, true) {
                tracing::error!("Failed decoding cached M4A {:?}: {}", dst, e);
            }
        });
    }

    pub fn start_recording_now(&self) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = self.recordings_dir.join(format!("SONAIRE_by_BenniX_{}.wav", ts));
        self.push_ai_cmd(AudioCommand::StartRecording(path.clone()));
        path
    }
}
