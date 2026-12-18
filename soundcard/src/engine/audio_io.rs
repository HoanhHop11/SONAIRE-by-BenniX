//! Lock-free Dual-Bus WASAPI Audio Router (`IAudioClient3 RAW` + `cpal` + `rtrb`):
//! - Input Mic (`IAudioClient3 RAW`, Pro Audio MMCSS): pushes directly to lock-free SPSC rings (0 alloc / 0 mutex!)
//! - Bus B Live Singer Monitor (ZERO-HOP IN-CALLBACK `IAudioClient3 RAW` Pro Audio):
//!   Runs `VocalStrip` directly inside the hardware render callback with click-free adaptive backlog
//!   clamping (eliminating intermediate thread hop, Windows 15.6 ms sleep jitter, 2nd ring buffer,
//!   and Dolby/Realtek spatial APO overhead -> true measured 6-14 ms round-trip on wired speakers!)
//! - Thread 1 (`sonaire-aux-worker`): handles offline MP3/WAV KaraokePlayer & 4s VoicePrint enrollment (0% CPU when idle).
//! - Thread 2 (`sonaire-core-worker`): 100% Native Rust SONAIRE Core 48 kHz (10 ms MMSE-LSA + IMCRA + Dereverb + VoicePrint-48) -> Bus A Virtual Mic + WAV Recorder + Post-AI Monitor.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, InterfaceType, SampleFormat, Stream, StreamConfig};
use rtrb::RingBuffer;
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::dsp::dynamics::db_to_lin;
use crate::dsp::karaoke::{
    KaraokePlayer, KaraokeStatus, KaraokeTrack, analyze_karaoke_track_key,
    decode_audio_to_48k_stereo,
};
use crate::dsp::key_detect::DetectedKeyResult;
use crate::dsp::{
    AiModelChoice, LiveMeters, MonitorSource, SoundcardParams, VocalStrip, block_peak_rms_db,
};
use crate::engine::sonaire_core::{BenniXVoicePrint, CLEAN_HOP, SonaireCleanEngine};
#[cfg(target_os = "windows")]
use crate::engine::wasapi_ll::{self, WasapiLoopbackStream, WasapiLowLatencyStream};
use crate::system::updater::{UpdaterStatus, check_for_update_now};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageTelemetry {
    pub platform: String, // "youtube" | "local_video" | "local_audio" | "idle"
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub current_time: f32,
    pub duration: f32,
    pub paused: bool,
    pub ended: bool,
    pub key_semitones: f32,
    pub tempo_rate: f32,
    pub volume: f32,
    pub logged_in: bool,
    pub ads_blocked_script: u64,
    pub ads_blocked_net: u64,
}

impl Default for StageTelemetry {
    fn default() -> Self {
        Self {
            platform: "idle".to_string(),
            video_id: String::new(),
            title: String::new(),
            artist: String::new(),
            current_time: 0.0,
            duration: 0.0,
            paused: true,
            ended: false,
            key_semitones: 0.0,
            tempo_rate: 1.0,
            volume: 0.9,
            logged_in: false,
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
    pub is_bluetooth: bool,
    #[serde(default)]
    pub is_display_audio: bool,
    pub min_period_ms: Option<f32>,
    pub raw_supported: bool,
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
    UnloadKaraoke,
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

fn is_bluetooth_device(d: &Device, name: &str) -> bool {
    if let Ok(desc) = d.description() {
        if desc.interface_type() == InterfaceType::Bluetooth {
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    {
        wasapi_ll::is_bluetooth_device_name(name, None)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let low = name.to_lowercase();
        low.contains("bluetooth") || low.contains("bt-") || low.contains("airpods")
    }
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
                let mut is_bt = is_bluetooth_device(&d, &name);
                #[cfg(target_os = "windows")]
                let (min_period_ms, raw_supported) =
                    if let Some(info) = wasapi_ll::probe_device_latency(&name, true) {
                        is_bt = is_bt || info.is_bluetooth;
                        (Some((info.period_ms() * 100.0).round() / 100.0), info.raw_mode)
                    } else {
                        (None, false)
                    };
                #[cfg(not(target_os = "windows"))]
                let (min_period_ms, raw_supported) = (None, false);

                inputs.push(AudioDeviceInfo {
                    is_default: def_in.as_deref() == Some(&name),
                    is_vb_cable: is_virtual_cable_input_name(&low),
                    is_usb_mic: low.contains("usb") || low.contains("condenser"),
                    is_bluetooth: is_bt,
                    is_display_audio: false,
                    min_period_ms,
                    raw_supported,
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
                let mut is_bt = is_bluetooth_device(&d, &name);
                #[cfg(target_os = "windows")]
                let (min_period_ms, raw_supported) = if !is_any_virtual_cable_output_name(&low) {
                    if let Some(info) = wasapi_ll::probe_device_latency(&name, false) {
                        is_bt = is_bt || info.is_bluetooth;
                        (Some((info.period_ms() * 100.0).round() / 100.0), info.raw_mode)
                    } else {
                        (None, false)
                    }
                } else {
                    (None, false)
                };
                #[cfg(not(target_os = "windows"))]
                let (min_period_ms, raw_supported) = (None, false);

                #[cfg(target_os = "windows")]
                let is_disp = wasapi_ll::is_display_audio_device_name(&name);
                #[cfg(not(target_os = "windows"))]
                let is_disp = low.contains("hdmi") || low.contains("display audio");

                outputs.push(AudioDeviceInfo {
                    is_default: def_out.as_deref() == Some(&name),
                    is_vb_cable: is_vb,
                    is_usb_mic: false,
                    is_bluetooth: is_bt,
                    is_display_audio: is_disp,
                    min_period_ms,
                    raw_supported,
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
    // Strongly prefer WIRED headphones/speakers over Bluetooth (~180ms wireless latency!)
    if let Ok(devs) = host.output_devices() {
        let list: Vec<Device> = devs.collect();
        for d in &list {
            if let Some(n) = device_friendly_name(d) {
                let low = n.to_lowercase();
                if !is_any_virtual_cable_output_name(&low)
                    && !is_bluetooth_device(d, &n)
                    && (low.contains("headphone") || low.contains("speaker") || low.contains("realtek"))
                {
                    return Some(d.clone());
                }
            }
        }
        for d in &list {
            if let Some(n) = device_friendly_name(d) {
                let low = n.to_lowercase();
                if !is_any_virtual_cable_output_name(&low) && !is_bluetooth_device(d, &n) {
                    return Some(d.clone());
                }
            }
        }
        for d in list {
            if let Some(n) = device_friendly_name(&d) {
                if !is_any_virtual_cable_output_name(&n.to_lowercase()) {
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
    pub active_ws_clients: Arc<AtomicUsize>,
    pub local_media_path: Arc<RwLock<Option<PathBuf>>>,
    pub active_monitor_name: Arc<RwLock<Option<String>>>,

    cmd_tx_direct: Arc<Mutex<Vec<AudioCommand>>>,
    cmd_tx_ai: Arc<Mutex<Vec<AudioCommand>>>,
    reset_direct_fx: Arc<AtomicBool>,
    clear_direct_notches: Arc<AtomicBool>,
    enrolling_active: Arc<AtomicBool>,
    local_karaoke_playing: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    xruns: Arc<AtomicU64>,

    // Keep live WASAPI IAudioClient3 RAW / CPAL streams & worker handles inside a restartable guard
    active_session: Mutex<Option<ActiveAudioSession>>,
}

#[allow(dead_code)]
enum AudioStreamHandle {
    #[cfg(target_os = "windows")]
    WasapiLowLatency(WasapiLowLatencyStream),
    Cpal(Stream),
}

struct ActiveAudioSession {
    stop_flag: Arc<AtomicBool>,
    _in_stream: Option<AudioStreamHandle>,
    _vmic_stream: Option<Stream>,
    _mon_stream: Option<AudioStreamHandle>,
    aux_thread: Option<JoinHandle<()>>,
    ai_thread: Option<JoinHandle<()>>,
}

impl Drop for ActiveAudioSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self._in_stream = None;
        self._vmic_stream = None;
        self._mon_stream = None;
        if let Some(h) = self.aux_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.ai_thread.take() {
            let _ = h.join();
        }
    }
}

/// Zero-latency phase-continuous rate adapter (0.00 ms bypass when `src_sr == dst_sr`,
/// boxcar anti-alias decimation when downsampling e.g. 192 kHz USB mic -> 48 kHz, linear interp when upsampling).
struct MonoRateAdapter {
    src_sr: u32,
    dst_sr: u32,
    phase: f64,
    prev: f32,
    curr: f32,
    dec_acc: f32,
    dec_cnt: u32,
    primed: bool,
}

impl MonoRateAdapter {
    fn new(src_sr: u32, dst_sr: u32) -> Self {
        Self {
            src_sr: src_sr.max(1),
            dst_sr: dst_sr.max(1),
            phase: 0.0,
            prev: 0.0,
            curr: 0.0,
            dec_acc: 0.0,
            dec_cnt: 0,
            primed: false,
        }
    }

    #[inline(always)]
    fn push_block(&mut self, input: &[f32], mut emit: impl FnMut(f32)) {
        if self.src_sr == self.dst_sr {
            for &s in input {
                emit(s);
            }
            return;
        }
        let step = self.src_sr as f64 / self.dst_sr as f64;
        if step > 1.05 {
            // Downsampling (e.g., 192 kHz or 96 kHz USB Condenser Mic -> 48 kHz):
            // 0-latency boxcar anti-alias average prevents ultrasonic USB preamp noise folding into vocal band!
            for &s in input {
                self.dec_acc += s;
                self.dec_cnt += 1;
                self.phase += 1.0;
                if self.phase >= step {
                    emit(self.dec_acc / self.dec_cnt.max(1) as f32);
                    self.dec_acc = 0.0;
                    self.dec_cnt = 0;
                    self.phase -= step;
                }
            }
            return;
        }
        for &s in input {
            if !self.primed {
                self.prev = s;
                self.curr = s;
                self.primed = true;
                continue;
            }
            self.prev = self.curr;
            self.curr = s;
            while self.phase < 1.0 {
                let t = self.phase as f32;
                emit(self.prev + (self.curr - self.prev) * t);
                self.phase += step;
            }
            self.phase -= 1.0;
        }
    }

    #[inline(always)]
    fn pull_one(&mut self, mut next_src: impl FnMut() -> Option<f32>) -> f32 {
        if self.src_sr == self.dst_sr {
            return next_src().unwrap_or(0.0);
        }
        if !self.primed {
            self.prev = next_src().unwrap_or(0.0);
            self.curr = next_src().unwrap_or(self.prev);
            self.primed = true;
        }
        let step = self.src_sr as f64 / self.dst_sr as f64;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.prev = self.curr;
            self.curr = next_src().unwrap_or(self.prev);
        }
        let t = self.phase as f32;
        let out = self.prev + (self.curr - self.prev) * t;
        self.phase += step;
        out
    }
}

/// Real-time zero-hop Direct Monitor processor running directly inside the `Pro Audio` render callback!
struct DirectMonitorProcessor {
    strip: VocalStrip,
    out_sr: u32,
    out_raw: bool,
    out_is_bt: bool,
    out_is_disp: bool,
    rt: Arc<SoundcardRuntime>,
    in_period_x100: Arc<AtomicU32>,
    in_raw_active: Arc<AtomicBool>,
    in_exclusive_active: Arc<AtomicBool>,
    mic_direct_rx: rtrb::Consumer<f32>,
    mon_ai_rx: rtrb::Consumer<f32>,
    local_music_mon_rx: rtrb::Consumer<f32>,
    rate_48k_to_out: MonoRateAdapter,
    local_params: SoundcardParams,
    local_rev: u64,
    prev_enabled: bool,
    prev_mic_sample: f32,
    xfade_from: f32,
    xfade_rem: usize,
    ema_queue_samples: f32,
    last_meter_push: Instant,
}

impl DirectMonitorProcessor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        out_sr: u32,
        out_raw: bool,
        out_is_bt: bool,
        out_is_disp: bool,
        rt: Arc<SoundcardRuntime>,
        in_period_x100: Arc<AtomicU32>,
        in_raw_active: Arc<AtomicBool>,
        in_exclusive_active: Arc<AtomicBool>,
        mic_direct_rx: rtrb::Consumer<f32>,
        mon_ai_rx: rtrb::Consumer<f32>,
        local_music_mon_rx: rtrb::Consumer<f32>,
    ) -> Self {
        let local_params = rt.params.read().map(|g| g.clone()).unwrap_or_default();
        let local_rev = rt.params_rev.load(Ordering::Relaxed);
        let mut strip = VocalStrip::new(out_sr as f32);
        strip.sync_filters(&local_params);
        Self {
            strip,
            out_sr,
            out_raw,
            out_is_bt,
            out_is_disp,
            rt,
            in_period_x100,
            in_raw_active,
            in_exclusive_active,
            mic_direct_rx,
            mon_ai_rx,
            local_music_mon_rx,
            rate_48k_to_out: MonoRateAdapter::new(ENGINE_SR, out_sr),
            local_params,
            local_rev,
            prev_enabled: false,
            prev_mic_sample: 0.0,
            xfade_from: 0.0,
            xfade_rem: 0,
            ema_queue_samples: 0.0,
            last_meter_push: Instant::now(),
        }
    }

    fn render_stereo(&mut self, out_lr: &mut [f32], period_frames: u32) {
        let n_frames = out_lr.len() / 2;
        if n_frames == 0 {
            return;
        }

        // 1. Lock-free parameter & command sync (1 atomic load when idle!)
        let cur_rev = self.rt.params_rev.load(Ordering::Relaxed);
        if cur_rev != self.local_rev {
            if let Ok(p_guard) = self.rt.params.try_read() {
                self.local_params = p_guard.clone();
                self.local_rev = cur_rev;
                self.strip.sync_filters(&self.local_params);
            }
        }
        if self.rt.reset_direct_fx.swap(false, Ordering::AcqRel) {
            self.strip.reset_fx();
        }
        if self.rt.clear_direct_notches.swap(false, Ordering::AcqRel) {
            self.strip.clear_feedback_notches();
        }

        let p = &self.local_params;

        // 2. Post-AI Monitor mode (cleanly bounded backlog so it never drifts!)
        if p.monitor_source == MonitorSource::PostAi {
            self.prev_enabled = false;
            while self.mic_direct_rx.pop().is_ok() {}
            while self.local_music_mon_rx.pop().is_ok() {}

            let max_ai_samples = (n_frames + CLEAN_HOP + 192) * 2;
            let target_ai_samples = (n_frames + 96) * 2;
            let avail = self.mon_ai_rx.slots();
            if avail > max_ai_samples {
                let drop_n = ((avail - target_ai_samples) / 2) * 2;
                for _ in 0..drop_n {
                    let _ = self.mon_ai_rx.pop();
                }
            }
            for f in 0..n_frames {
                let l = self.mon_ai_rx.pop().unwrap_or(0.0);
                let r = self.mon_ai_rx.pop().unwrap_or(l);
                out_lr[f * 2] = l;
                out_lr[f * 2 + 1] = r;
            }
            return;
        }

        // Discard unused Post-AI monitor buffer cleanly
        while self.mon_ai_rx.pop().is_ok() {}

        let karaoke_local = self.rt.local_karaoke_playing.load(Ordering::Relaxed);
        let active = p.monitor_enabled || karaoke_local;

        // 3. Zero-work idle bypass when monitor is OFF (AI Voice / Meeting / Background Tray):
        //    Drain mic_direct_rx so zero stale latency builds up and feed input VU meters only when UI is open!
        if !active {
            self.prev_enabled = false;
            let ui_open = self.rt.active_ws_clients.load(Ordering::Relaxed) > 0;
            let in_gain = if p.input_mute { 0.0 } else { db_to_lin(p.input_gain_db) };
            let mut pk = 0.0_f32;
            let mut sum_sq = 0.0_f32;
            let mut cnt = 0usize;
            while let Ok(s) = self.mic_direct_rx.pop() {
                if ui_open {
                    let x = (s * in_gain).clamp(-1.0, 1.0);
                    pk = pk.max(x.abs());
                    sum_sq += x * x;
                    cnt += 1;
                }
            }
            while self.local_music_mon_rx.pop().is_ok() {}
            out_lr.fill(0.0);
            if ui_open && cnt > 0 && self.last_meter_push.elapsed() >= Duration::from_millis(60) {
                self.last_meter_push = Instant::now();
                let rms = (sum_sq / cnt as f32).sqrt();
                let in_q_ms = self.in_period_x100.load(Ordering::Relaxed) as f32 / 100.0;
                let out_q_ms = period_frames as f32 * 1000.0 / self.out_sr.max(1) as f32;
                let in_raw = self.in_raw_active.load(Ordering::Relaxed);
                let in_ex = self.in_exclusive_active.load(Ordering::Relaxed);
                let mode_lbl = format!(
                    "{} · {:.1}+{:.1}ms",
                    if in_ex && self.out_raw {
                        "WASAPI EX+RAW"
                    } else if self.out_raw {
                        "WASAPI RAW"
                    } else {
                        "WASAPI Shared"
                    },
                    in_q_ms,
                    out_q_ms
                );
                if let Ok(mut m) = self.rt.meters.try_write() {
                    m.in_peak_db = crate::dsp::dynamics::lin_to_db(pk);
                    m.in_rms_db = crate::dsp::dynamics::lin_to_db(rms);
                    m.dsp_ms = 0.0;
                    m.monitor_latency_ms = ((in_q_ms + out_q_ms + 1.2) * 10.0).round() / 10.0;
                    m.monitor_engine_mode = mode_lbl;
                    m.monitor_raw_bypass = self.out_raw && in_raw;
                    m.monitor_is_bluetooth = self.out_is_bt;
                    m.monitor_is_display_audio = self.out_is_disp;
                }
            }
            return;
        }

        // 4. ULTRA-LOW-LATENCY ZERO-HOP DIRECT MONITOR (Singing Karaoke to Wired Speakers/Headphones!)
        let t_dsp = Instant::now();
        let need_48k = ((n_frames as f64) * (ENGINE_SR as f64 / self.out_sr.max(1) as f64)).ceil() as usize;
        let in_q_ms = self.in_period_x100.load(Ordering::Relaxed) as f32 / 100.0;
        let (target_q, max_q) = compute_asymmetric_backlog_bounds(in_q_ms, period_frames);

        let avail_before = self.mic_direct_rx.slots();
        if !self.prev_enabled {
            // Instant startup flush when user switches Monitor ON (keep just 1.0 ms jitter cushion!)
            let init_keep = need_48k + 48;
            if avail_before > init_keep {
                let drop_n = avail_before - init_keep;
                for _ in 0..drop_n {
                    let _ = self.mic_direct_rx.pop();
                }
            }
            self.prev_enabled = true;
            self.xfade_rem = 0;
            self.ema_queue_samples = self.mic_direct_rx.slots() as f32;
        } else if avail_before > need_48k + max_q {
            // Click-free adaptive slip-trimming prevents ANY quartz crystal drift over hours of singing
            // while NEVER false-dropping legitimate capture bursts (e.g. 10ms USB mic -> 2.67ms speaker)!
            let drop_n = avail_before - (need_48k + target_q);
            self.xfade_from = self.prev_mic_sample;
            self.xfade_rem = 16;
            for _ in 0..drop_n {
                let _ = self.mic_direct_rx.pop();
            }
        }

        // Clamp offline MP3/WAV beat ring similarly so local music stays locked too
        if karaoke_local {
            let m_avail = self.local_music_mon_rx.slots();
            let m_max = (n_frames + 384) * 2;
            if m_avail > m_max {
                let drop_m = ((m_avail - (n_frames + 96) * 2) / 2) * 2;
                for _ in 0..drop_m {
                    let _ = self.local_music_mon_rx.pop();
                }
            }
        } else {
            while self.local_music_mon_rx.pop().is_ok() {}
        }

        let in_gain = if p.input_mute {
            0.0
        } else {
            db_to_lin(p.input_gain_db) * if p.phase_invert { -1.0 } else { 1.0 }
        };
        let mon_gain = if p.monitor_enabled {
            db_to_lin(p.monitor_volume_db)
        } else {
            0.0
        };
        let music_mon_gain = db_to_lin(p.monitor_volume_db);

        let mut in_pk = 0.0_f32;
        let mut in_sum_sq = 0.0_f32;
        let mut mon_pk_l = 0.0_f32;
        let mut mon_pk_r = 0.0_f32;

        for f in 0..n_frames {
            let mut raw = self.rate_48k_to_out.pull_one(|| self.mic_direct_rx.pop().ok());
            if self.xfade_rem > 0 {
                let alpha = (17 - self.xfade_rem) as f32 / 16.0;
                raw = self.xfade_from * (1.0 - alpha) + raw * alpha;
                self.xfade_rem -= 1;
            }
            self.prev_mic_sample = raw;

            let x = (raw * in_gain).clamp(-1.0, 1.0);
            in_pk = in_pk.max(x.abs());
            in_sum_sq += x * x;

            let (vl, vr) = if p.monitor_enabled {
                self.strip.process_vocal(x, p)
            } else {
                (0.0, 0.0)
            };

            let (ml, mr) = if karaoke_local {
                let l = self.local_music_mon_rx.pop().unwrap_or(0.0);
                let r = self.local_music_mon_rx.pop().unwrap_or(l);
                (l, r)
            } else {
                (0.0, 0.0)
            };

            let mix_l = vl * mon_gain + ml * music_mon_gain;
            let mix_r = vr * mon_gain + mr * music_mon_gain;
            let (ol, or) = self.strip.limiter.process_stereo(mix_l, mix_r, p.limiter_ceiling_db);
            mon_pk_l = mon_pk_l.max(ol.abs());
            mon_pk_r = mon_pk_r.max(or.abs());
            out_lr[f * 2] = ol;
            out_lr[f * 2 + 1] = or;
        }

        let dsp_ms = t_dsp.elapsed().as_secs_f32() * 1000.0;
        let remaining_q = self.mic_direct_rx.slots();
        self.ema_queue_samples = if self.ema_queue_samples <= 0.1 {
            remaining_q as f32
        } else {
            self.ema_queue_samples * 0.88 + (remaining_q as f32) * 0.12
        };

        // 5. Push REAL live measured hardware + ring + DSP latency (never blocks audio thread!)
        if self.last_meter_push.elapsed() >= Duration::from_millis(60)
            && (self.rt.active_ws_clients.load(Ordering::Relaxed) > 0 || karaoke_local)
        {
            self.last_meter_push = Instant::now();
            let in_rms = (in_sum_sq / n_frames.max(1) as f32).sqrt();
            let out_q_ms = period_frames as f32 * 1000.0 / self.out_sr.max(1) as f32;
            let queue_ms = self.ema_queue_samples * 1000.0 / ENGINE_SR as f32;
            let real_ms = (in_q_ms + queue_ms + out_q_ms + dsp_ms).max(1.0);
            let in_raw = self.in_raw_active.load(Ordering::Relaxed);
            let in_ex = self.in_exclusive_active.load(Ordering::Relaxed);
            let mode_lbl = format!(
                "{} · {:.1}+{:.1}ms",
                if in_ex && self.out_raw {
                    "WASAPI EX+RAW"
                } else if self.out_raw {
                    "WASAPI RAW"
                } else {
                    "WASAPI Shared"
                },
                in_q_ms,
                out_q_ms
            );

            if let Ok(mut m) = self.rt.meters.try_write() {
                m.in_peak_db = crate::dsp::dynamics::lin_to_db(in_pk);
                m.in_rms_db = crate::dsp::dynamics::lin_to_db(in_rms);
                m.dsp_ms = (dsp_ms * 100.0).round() / 100.0;
                m.gate_open = self.strip.gate_open();
                m.comp_gr_db = self.strip.comp_gr_db();
                m.feedback_locked_hz = self.strip.feedback_locked_hz();
                m.mon_peak_l_db = crate::dsp::dynamics::lin_to_db(mon_pk_l);
                m.mon_peak_r_db = crate::dsp::dynamics::lin_to_db(mon_pk_r);
                m.monitor_latency_ms = (real_ms * 10.0).round() / 10.0;
                m.monitor_engine_mode = mode_lbl;
                m.monitor_raw_bypass = self.out_raw && in_raw;
                m.monitor_is_bluetooth = self.out_is_bt;
                m.monitor_is_display_audio = self.out_is_disp;
                let (at_v, at_det, at_tgt, at_c) = self.strip.autotune_telemetry();
                m.autotune_voiced = at_v;
                m.autotune_detected_note = at_det;
                m.autotune_target_note = at_tgt;
                m.autotune_correction_cents = at_c;
            }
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
            .find(|d| d.is_default && !is_any_virtual_cable_output_name(&d.name.to_lowercase()))
            .or_else(|| {
                // Strongly prefer WIRED speakers/headphones over Bluetooth (~180ms wireless latency!)
                devs.outputs.iter().find(|d| {
                    let low = d.name.to_lowercase();
                    !is_any_virtual_cable_output_name(&low)
                        && !d.is_bluetooth
                        && (low.contains("headphone") || low.contains("speaker") || low.contains("realtek"))
                })
            })
            .or_else(|| {
                devs.outputs.iter().find(|d| {
                    let low = d.name.to_lowercase();
                    !is_any_virtual_cable_output_name(&low) && !d.is_bluetooth
                })
            })
            .or_else(|| {
                devs.outputs
                    .iter()
                    .find(|d| !is_any_virtual_cable_output_name(&d.name.to_lowercase()))
            })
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
            active_ws_clients: Arc::new(AtomicUsize::new(0)),
            local_media_path: Arc::new(RwLock::new(None)),
            active_monitor_name: Arc::new(RwLock::new(None)),
            cmd_tx_direct: Arc::new(Mutex::new(Vec::new())),
            cmd_tx_ai: Arc::new(Mutex::new(Vec::new())),
            reset_direct_fx: Arc::new(AtomicBool::new(false)),
            clear_direct_notches: Arc::new(AtomicBool::new(false)),
            enrolling_active: Arc::new(AtomicBool::new(false)),
            local_karaoke_playing: Arc::new(AtomicBool::new(false)),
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

    pub fn push_direct_cmd(&self, cmd: AudioCommand) {
        match &cmd {
            AudioCommand::ResetFx => {
                self.reset_direct_fx.store(true, Ordering::Release);
                return;
            }
            AudioCommand::ClearFeedbackNotches => {
                self.clear_direct_notches.store(true, Ordering::Release);
                return;
            }
            AudioCommand::StartEnrollCapture => {
                self.enrolling_active.store(true, Ordering::Release);
            }
            _ => {}
        }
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

        // Lock-free SPSC ring buffers:
        // - `mic_direct` goes straight from Capture Callback -> Render Callback (ZERO intermediate thread!)
        // - `local_music_mon` feeds offline MP3/WAV beats into Render Callback when playing local audio
        // - `mic_aux` feeds 4s VoicePrint enrollment ONLY while enrolling
        let (mic_direct_tx, mic_direct_rx) = RingBuffer::<f32>::new(48_000 / 4);
        let (mic_ai_tx, mut mic_ai_rx) = RingBuffer::<f32>::new(48_000 * 2);
        let (mic_aux_tx, mut mic_aux_rx) = RingBuffer::<f32>::new(48_000 / 2);
        let (mut mon_ai_tx, mon_ai_rx) = RingBuffer::<f32>::new(48_000 * 2);
        let (mut local_music_mon_tx, local_music_mon_rx) = RingBuffer::<f32>::new(48_000 / 2);
        let (mut vmic_tx, mut vmic_rx) = RingBuffer::<f32>::new(48_000 * 2);
        let (mut music_sync_tx, mut music_sync_rx) = RingBuffer::<f32>::new(48_000 * 2);

        let in_period_x100 = Arc::new(AtomicU32::new(300)); // default 3.00 ms until input opens
        let in_raw_active = Arc::new(AtomicBool::new(false));
        let in_exclusive_active = Arc::new(AtomicBool::new(false));
        self.local_karaoke_playing.store(false, Ordering::Relaxed);

        // 1. Open Bus B Live Monitor Output FIRST (IAudioClient3 RAW Zero-Hop Pro Audio!)
        //    Opening Render BEFORE Capture guarantees 0 ms startup ring-buffer buildup!
        let mon_dev = find_output_device(routing.monitor_device.as_deref(), false);
        if let Ok(mut am) = self.active_monitor_name.write() {
            *am = mon_dev.as_ref().and_then(device_friendly_name);
        }
        let mon_consumers = Arc::new(Mutex::new(Some((mic_direct_rx, mon_ai_rx, local_music_mon_rx))));
        let mon_stream: Option<AudioStreamHandle> = if let Some(dev) = mon_dev {
            let dev_name = device_friendly_name(&dev).unwrap_or_default();
            let dev_is_bt = is_bluetooth_device(&dev, &dev_name);
            #[cfg(target_os = "windows")]
            let dev_is_disp = wasapi_ll::is_display_audio_device_name(&dev_name);
            #[cfg(not(target_os = "windows"))]
            let dev_is_disp = dev_name.to_lowercase().contains("hdmi");

            #[cfg(target_os = "windows")]
            let try_wasapi = {
                let c_slot = Arc::clone(&mon_consumers);
                let rt_m = Arc::clone(self);
                let in_p_ref = Arc::clone(&in_period_x100);
                let in_raw_ref = Arc::clone(&in_raw_active);
                let in_ex_ref = Arc::clone(&in_exclusive_active);
                let mut proc_opt: Option<DirectMonitorProcessor> = None;

                // Probe device metadata so DirectMonitorProcessor knows RAW/BT flags accurately
                let probed = wasapi_ll::probe_device_latency(&dev_name, false);
                let out_raw_hint = probed.as_ref().map(|p| p.raw_mode).unwrap_or(false);
                let out_bt_hint = dev_is_bt || probed.as_ref().map(|p| p.is_bluetooth).unwrap_or(false);

                match WasapiLowLatencyStream::start_output(
                    dev_name.clone(),
                    move |out_lr: &mut [f32], sr: u32, period_frames: u32| {
                        let proc = proc_opt.get_or_insert_with(|| {
                            let (m_rx, ai_rx, loc_rx) = c_slot
                                .lock()
                                .unwrap()
                                .take()
                                .expect("monitor consumers already taken");
                            DirectMonitorProcessor::new(
                                sr,
                                out_raw_hint,
                                out_bt_hint,
                                dev_is_disp,
                                Arc::clone(&rt_m),
                                Arc::clone(&in_p_ref),
                                Arc::clone(&in_raw_ref),
                                Arc::clone(&in_ex_ref),
                                m_rx,
                                ai_rx,
                                loc_rx,
                            )
                        });
                        proc.render_stereo(out_lr, period_frames);
                    },
                ) {
                    Ok(ws) => {
                        tracing::info!(
                            "Opened Bus B Zero-Hop Monitor [IAudioClient3 {}]: '{}' ({} Hz, {} ch, period={} frames [{:.2} ms], buf={} frames [{:.2} ms], bt={})",
                            if ws.info.raw_mode { "RAW" } else { "Shared" },
                            ws.info.device_name,
                            ws.info.sample_rate,
                            ws.info.channels,
                            ws.info.period_frames,
                            ws.info.period_ms(),
                            ws.info.buffer_frames,
                            ws.info.buffer_ms(),
                            ws.info.is_bluetooth,
                        );
                        Some(AudioStreamHandle::WasapiLowLatency(ws))
                    }
                    Err(e) => {
                        tracing::warn!(
                            "IAudioClient3 low-latency render unavailable for '{}' ({}), falling back to CPAL",
                            dev_name,
                            e
                        );
                        None
                    }
                }
            };
            #[cfg(not(target_os = "windows"))]
            let try_wasapi: Option<AudioStreamHandle> = None;

            if let Some(h) = try_wasapi {
                Some(h)
            } else if let Some((m_rx, ai_rx, loc_rx)) = mon_consumers.lock().unwrap().take() {
                let (cfg, fmt) = pick_best_config(&dev, false)?;
                tracing::info!(
                    "Opening Bus B Monitor Output [CPAL Fallback]: '{}' ({} Hz, {} ch, {:?})",
                    dev_name,
                    cfg.sample_rate,
                    cfg.channels,
                    fmt
                );
                let ch = cfg.channels as usize;
                let sr = cfg.sample_rate;
                let err_fn = |err| tracing::error!("Monitor stream error: {}", err);
                let mut proc = DirectMonitorProcessor::new(
                    sr,
                    false,
                    dev_is_bt,
                    dev_is_disp,
                    Arc::clone(self),
                    Arc::clone(&in_period_x100),
                    Arc::clone(&in_raw_active),
                    Arc::clone(&in_exclusive_active),
                    m_rx,
                    ai_rx,
                    loc_rx,
                );
                let mut stereo_buf = Vec::<f32>::with_capacity(2048);

                let stream = match fmt {
                    SampleFormat::F32 => dev.build_output_stream(
                        &cfg,
                        move |out: &mut [f32], _| {
                            let n_frames = out.len() / ch;
                            stereo_buf.resize(n_frames * 2, 0.0);
                            proc.render_stereo(&mut stereo_buf[..n_frames * 2], n_frames as u32);
                            for (f, frame) in out.chunks_exact_mut(ch).enumerate() {
                                frame[0] = stereo_buf[f * 2];
                                if ch > 1 {
                                    frame[1] = stereo_buf[f * 2 + 1];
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
                            let n_frames = out.len() / ch;
                            stereo_buf.resize(n_frames * 2, 0.0);
                            proc.render_stereo(&mut stereo_buf[..n_frames * 2], n_frames as u32);
                            for (f, frame) in out.chunks_exact_mut(ch).enumerate() {
                                frame[0] = (stereo_buf[f * 2].clamp(-1.0, 1.0) * 32767.0) as i16;
                                if ch > 1 {
                                    frame[1] = (stereo_buf[f * 2 + 1].clamp(-1.0, 1.0) * 32767.0) as i16;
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
                Some(AudioStreamHandle::Cpal(stream))
            } else {
                None
            }
        } else {
            None
        };

        // 2. Open Bus A Virtual Mic Output Stream (VB-Cable `SONAIRE Acoustic Bus`)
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

        // 3. Open Input Mic Stream LAST (IAudioClient3 RAW Pro Audio -> pushes straight to Bus B + Bus A!)
        let in_dev = find_input_device(routing.input_device.as_deref());
        let in_producers = Arc::new(Mutex::new(Some((mic_direct_tx, mic_ai_tx, mic_aux_tx))));
        let in_stream: Option<AudioStreamHandle> = if let Some(dev) = in_dev {
            let dev_name = device_friendly_name(&dev).unwrap_or_default();

            #[cfg(target_os = "windows")]
            let try_wasapi_in = {
                let p_slot = Arc::clone(&in_producers);
                let xr = Arc::clone(&xruns);
                let enroll_flag = Arc::clone(&self.enrolling_active);
                let mut state_opt: Option<(
                    rtrb::Producer<f32>,
                    rtrb::Producer<f32>,
                    rtrb::Producer<f32>,
                    MonoRateAdapter,
                )> = None;

                match WasapiLowLatencyStream::start_input(dev_name.clone(), move |mono: &[f32], sr: u32| {
                    let (d_tx, a_tx, aux_tx, rate_ad) = state_opt.get_or_insert_with(|| {
                        let (d, a, aux) = p_slot
                            .lock()
                            .unwrap()
                            .take()
                            .expect("input producers already taken");
                        (d, a, aux, MonoRateAdapter::new(sr, ENGINE_SR))
                    });
                    let enrolling = enroll_flag.load(Ordering::Relaxed);
                    rate_ad.push_block(mono, |s| {
                        let _ = d_tx.push(s);
                        if a_tx.push(s).is_err() {
                            xr.fetch_add(1, Ordering::Relaxed);
                        }
                        if enrolling {
                            let _ = aux_tx.push(s);
                        }
                    });
                }) {
                    Ok(ws) => {
                        in_period_x100.store((ws.info.period_ms() * 100.0).round() as u32, Ordering::Relaxed);
                        in_raw_active.store(ws.info.raw_mode, Ordering::Relaxed);
                        in_exclusive_active.store(ws.info.exclusive_mode, Ordering::Relaxed);
                        tracing::info!(
                            "Opened Input Mic [{}]: '{}' ({} Hz, {} ch, period={} frames [{:.2} ms], buf={} frames [{:.2} ms])",
                            if ws.info.exclusive_mode {
                                "WASAPI EXCLUSIVE"
                            } else if ws.info.raw_mode {
                                "IAudioClient3 RAW"
                            } else {
                                "IAudioClient3 Shared"
                            },
                            ws.info.device_name,
                            ws.info.sample_rate,
                            ws.info.channels,
                            ws.info.period_frames,
                            ws.info.period_ms(),
                            ws.info.buffer_frames,
                            ws.info.buffer_ms(),
                        );
                        Some(AudioStreamHandle::WasapiLowLatency(ws))
                    }
                    Err(e) => {
                        tracing::warn!(
                            "IAudioClient3 low-latency capture unavailable for '{}' ({}), falling back to CPAL",
                            dev_name,
                            e
                        );
                        None
                    }
                }
            };
            #[cfg(not(target_os = "windows"))]
            let try_wasapi_in: Option<AudioStreamHandle> = None;

            if let Some(h) = try_wasapi_in {
                Some(h)
            } else if let Some((mut d_tx, mut a_tx, mut aux_tx)) = in_producers.lock().unwrap().take() {
                let (cfg, fmt) = pick_best_config(&dev, true)?;
                in_period_x100.store(1000, Ordering::Relaxed);
                in_raw_active.store(false, Ordering::Relaxed);
                tracing::info!(
                    "Opening Input Mic [CPAL Fallback]: '{}' ({} Hz, {} ch, {:?})",
                    dev_name,
                    cfg.sample_rate,
                    cfg.channels,
                    fmt
                );
                let ch = cfg.channels as usize;
                let mut rate_ad = MonoRateAdapter::new(cfg.sample_rate, ENGINE_SR);
                let xr = Arc::clone(&xruns);
                let enroll_flag = Arc::clone(&self.enrolling_active);
                let err_fn = |err| tracing::error!("Input stream error: {}", err);

                let stream = match fmt {
                    SampleFormat::F32 => dev.build_input_stream(
                        &cfg,
                        move |data: &[f32], _| {
                            let enrolling = enroll_flag.load(Ordering::Relaxed);
                            let mut mono = [0.0_f32; 1];
                            for frame in data.chunks_exact(ch) {
                                mono[0] = frame[0];
                                rate_ad.push_block(&mono, |s| {
                                    let _ = d_tx.push(s);
                                    if a_tx.push(s).is_err() {
                                        xr.fetch_add(1, Ordering::Relaxed);
                                    }
                                    if enrolling {
                                        let _ = aux_tx.push(s);
                                    }
                                });
                            }
                        },
                        err_fn,
                        None,
                    )?,
                    SampleFormat::I16 => dev.build_input_stream(
                        &cfg,
                        move |data: &[i16], _| {
                            let enrolling = enroll_flag.load(Ordering::Relaxed);
                            let mut mono = [0.0_f32; 1];
                            for frame in data.chunks_exact(ch) {
                                mono[0] = frame[0] as f32 / 32768.0;
                                rate_ad.push_block(&mono, |s| {
                                    let _ = d_tx.push(s);
                                    if a_tx.push(s).is_err() {
                                        xr.fetch_add(1, Ordering::Relaxed);
                                    }
                                    if enrolling {
                                        let _ = aux_tx.push(s);
                                    }
                                });
                            }
                        },
                        err_fn,
                        None,
                    )?,
                    _ => return Err(anyhow!("Unsupported input sample format {:?}", fmt)),
                };
                stream.play()?;
                Some(AudioStreamHandle::Cpal(stream))
            } else {
                None
            }
        } else {
            tracing::warn!("No microphone device detected!");
            None
        };

        // 4. Spawn Ultra-Light Aux Thread (handles ONLY offline MP3/WAV KaraokePlayer & 4s VoicePrint enroll!)
        //    Live microphone Karaoke monitoring runs ZERO-HOP directly inside the `wasapi-ll-render` callback!
        let rt_aux = Arc::clone(self);
        let stop_aux = Arc::clone(&stop_flag);
        let aux_thread = thread::Builder::new()
            .name("sonaire-aux-worker".into())
            .spawn(move || {
                let mut karaoke = KaraokePlayer::new(ENGINE_SR as f32);
                let mut enrolling = false;
                let mut enroll_buf = Vec::<f32>::new();
                let mut last_status_push = Instant::now();
                let mut next_beat_tick = Instant::now();
                let mut local_params = rt_aux.params.read().unwrap().clone();
                let mut local_rev = rt_aux.params_rev.load(Ordering::Relaxed);
                let mut prev_karaoke_active = false;

                while !stop_aux.load(Ordering::Relaxed) {
                    let cmds: Vec<AudioCommand> = rt_aux
                        .cmd_tx_direct
                        .lock()
                        .map(|mut q| if q.is_empty() { Vec::new() } else { std::mem::take(&mut *q) })
                        .unwrap_or_default();
                    for cmd in cmds {
                        match cmd {
                            AudioCommand::LoadKaraokeTrack(t) => {
                                karaoke.load_track(t);
                                rt_aux.local_karaoke_playing.store(karaoke.playing, Ordering::Relaxed);
                                next_beat_tick = Instant::now();
                            }
                            AudioCommand::UnloadKaraoke => {
                                karaoke.unload();
                                rt_aux.local_karaoke_playing.store(false, Ordering::Relaxed);
                            }
                            AudioCommand::KaraokePlay(play) => {
                                karaoke.playing = play;
                                rt_aux.local_karaoke_playing.store(play, Ordering::Relaxed);
                                next_beat_tick = Instant::now();
                            }
                            AudioCommand::KaraokeSeek(s) => karaoke.seek_secs(s),
                            AudioCommand::StartEnrollCapture => {
                                enrolling = true;
                                enroll_buf.clear();
                                enroll_buf.reserve(48_000 * 4);
                                while mic_aux_rx.pop().is_ok() {}
                                rt_aux.enrolling_active.store(true, Ordering::Release);
                                if let Ok(mut st) = rt_aux.enroll_status.write() {
                                    *st = "Đang ghi 4 giây giọng bạn... Hãy nói bình thường!".into();
                                }
                            }
                            _ => {}
                        }
                    }

                    let cur_rev = rt_aux.params_rev.load(Ordering::Relaxed);
                    if cur_rev != local_rev {
                        if let Ok(p_guard) = rt_aux.params.read() {
                            local_params = p_guard.clone();
                            local_rev = cur_rev;
                        }
                    }
                    let p = &local_params;
                    let karaoke_active = karaoke.playing;
                    rt_aux.local_karaoke_playing.store(karaoke_active, Ordering::Relaxed);

                    if !karaoke_active && !enrolling {
                        prev_karaoke_active = false;
                        while mic_aux_rx.pop().is_ok() {}
                        if rt_aux.active_ws_clients.load(Ordering::Relaxed) > 0
                            && last_status_push.elapsed() >= Duration::from_millis(250)
                        {
                            last_status_push = Instant::now();
                            if let Ok(mut ks) = rt_aux.karaoke_status.write() {
                                *ks = karaoke.status();
                            }
                        }
                        thread::sleep(Duration::from_millis(20));
                        continue;
                    }

                    // Handle 4-second dry mic enrollment for BenniX VoicePrint-48
                    if enrolling {
                        let in_gain = if p.input_mute { 0.0 } else { db_to_lin(p.input_gain_db) };
                        while let Ok(s) = mic_aux_rx.pop() {
                            enroll_buf.push((s * in_gain).clamp(-1.0, 1.0));
                            if enroll_buf.len() >= 48_000 * 4 {
                                break;
                            }
                        }
                        let pct = ((enroll_buf.len() as f32 / (48_000.0 * 4.0)) * 100.0).min(100.0);
                        if let Ok(mut st) = rt_aux.enroll_status.write() {
                            *st = format!("Đang ghi giọng bạn... {:.0}%", pct);
                        }
                        if enroll_buf.len() >= 48_000 * 4 {
                            enrolling = false;
                            rt_aux.enrolling_active.store(false, Ordering::Release);
                            let captured = std::mem::take(&mut enroll_buf);
                            let rt_enc = Arc::clone(&rt_aux);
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

                    // Pump offline MP3/WAV Karaoke beat smoothly at 48 kHz (2.5 ms blocks)
                    if karaoke_active {
                        let now = Instant::now();
                        if now < next_beat_tick {
                            thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        if karaoke_active && !prev_karaoke_active {
                            for _ in 0..(960 * 2) {
                                let _ = music_sync_tx.push(0.0);
                            }
                        }
                        prev_karaoke_active = true;
                        let ai_sync_samples = if p.music_latency_sync && p.ai_model != AiModelChoice::Bypass {
                            CLEAN_HOP
                        } else {
                            0
                        };
                        let mut blocks = 0usize;
                        while next_beat_tick <= now && blocks < 6 {
                            for _ in 0..DIRECT_HOP {
                                let ((ml, mr), (sml, smr)) = karaoke.next_frame(
                                    p.music_volume_db,
                                    p.music_key_semitones,
                                    p.music_ducking,
                                    0.0,
                                    ai_sync_samples,
                                );
                                let _ = local_music_mon_tx.push(ml);
                                let _ = local_music_mon_tx.push(mr);
                                let _ = music_sync_tx.push(sml);
                                let _ = music_sync_tx.push(smr);
                            }
                            next_beat_tick += Duration::from_micros(2500);
                            blocks += 1;
                        }
                        if now.duration_since(next_beat_tick) > Duration::from_millis(60) {
                            next_beat_tick = now + Duration::from_micros(2500);
                        }
                        if last_status_push.elapsed() >= Duration::from_millis(80) {
                            last_status_push = Instant::now();
                            if let Ok(mut ks) = rt_aux.karaoke_status.write() {
                                *ks = karaoke.status();
                            }
                        }
                    } else {
                        thread::sleep(Duration::from_millis(5));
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
                #[cfg(target_os = "windows")]
                let mut rec_loopback: Option<(WasapiLoopbackStream, rtrb::Consumer<f32>, bool)> = None;
                let mut rec_limiter = crate::dsp::dynamics::SoftLimiter::new(ENGINE_SR as f32);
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
                                        rec_limiter = crate::dsp::dynamics::SoftLimiter::new(ENGINE_SR as f32);
                                        if let Ok(mut lp) = rt_ai.last_recording_path.write() {
                                            *lp = Some(path.display().to_string());
                                        }
                                        #[cfg(target_os = "windows")]
                                        {
                                            rec_loopback = None;
                                            let include_music = rt_ai
                                                .params
                                                .read()
                                                .map(|gp| gp.record_include_music)
                                                .unwrap_or(true);
                                            if include_music {
                                                let mon_active = rt_ai
                                                    .active_monitor_name
                                                    .read()
                                                    .ok()
                                                    .and_then(|g| g.clone());
                                                let def_render = wasapi_ll::default_render_device_name();
                                                // Never tap a virtual cable (VB-Cable / SONAIRE Acoustic Bus) as music loopback if a real physical monitor exists!
                                                let def_is_virtual = def_render
                                                    .as_deref()
                                                    .map(|s| is_any_virtual_cable_output_name(&s.to_lowercase()))
                                                    .unwrap_or(false);
                                                let target_lb = if def_is_virtual {
                                                    mon_active.clone().or(def_render.clone())
                                                } else {
                                                    def_render.clone().or(mon_active.clone())
                                                };
                                                let (mut lb_tx, lb_rx) = RingBuffer::<f32>::new(ENGINE_SR as usize * 2);
                                                let mut rate_l: Option<MonoRateAdapter> = None;
                                                let mut rate_r: Option<MonoRateAdapter> = None;
                                                let mut tmp_l = Vec::<f32>::with_capacity(1024);
                                                let mut tmp_r = Vec::<f32>::with_capacity(1024);
                                                match WasapiLoopbackStream::start(target_lb, move |stereo: &[f32], sr: u32| {
                                                    let rl = rate_l.get_or_insert_with(|| MonoRateAdapter::new(sr, ENGINE_SR));
                                                    let rr = rate_r.get_or_insert_with(|| MonoRateAdapter::new(sr, ENGINE_SR));
                                                    let nf = stereo.len() / 2;
                                                    if sr == ENGINE_SR {
                                                        for i in 0..nf {
                                                            let _ = lb_tx.push(stereo[i * 2]);
                                                            let _ = lb_tx.push(stereo[i * 2 + 1]);
                                                        }
                                                    } else {
                                                        tmp_l.clear();
                                                        tmp_r.clear();
                                                        for i in 0..nf {
                                                            tmp_l.push(stereo[i * 2]);
                                                            tmp_r.push(stereo[i * 2 + 1]);
                                                        }
                                                        let mut out_l = Vec::with_capacity(nf + 16);
                                                        let mut out_r = Vec::with_capacity(nf + 16);
                                                        rl.push_block(&tmp_l, |s| out_l.push(s));
                                                        rr.push_block(&tmp_r, |s| out_r.push(s));
                                                        let n = out_l.len().min(out_r.len());
                                                        for i in 0..n {
                                                            let _ = lb_tx.push(out_l[i]);
                                                            let _ = lb_tx.push(out_r[i]);
                                                        }
                                                    }
                                                }) {
                                                    Ok(stream) => {
                                                        let same_mon = mon_active
                                                            .as_deref()
                                                            .map(|m| m.eq_ignore_ascii_case(&stream.device_name))
                                                            .unwrap_or(false);
                                                        tracing::info!(
                                                            "Recording Karaoke Full-Mix Loopback active on '{}' ({} Hz, same_as_monitor={})",
                                                            stream.device_name,
                                                            stream.sample_rate,
                                                            same_mon
                                                        );
                                                        rec_loopback = Some((stream, lb_rx, same_mon));
                                                    }
                                                    Err(e) => {
                                                        tracing::warn!("Loopback recorder unavailable ({}), recording vocal-only", e);
                                                    }
                                                }
                                            }
                                            if let Ok(mut m) = rt_ai.meters.write() {
                                                m.recording = true;
                                                m.recording_secs = 0.0;
                                                m.recording_with_music = rec_loopback.is_some();
                                            }
                                        }
                                    }
                                    Err(e) => tracing::error!("Failed to start recording: {}", e),
                                }
                            }
                            AudioCommand::StopRecording => {
                                #[cfg(target_os = "windows")]
                                {
                                    rec_loopback = None;
                                }
                                if let Some((w, _)) = recorder.take() {
                                    let _ = w.finalize();
                                }
                                if let Ok(mut m) = rt_ai.meters.write() {
                                    m.recording = false;
                                    m.recording_with_music = false;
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

                    // Keep loopback ring backlog tightly bounded (~20..50 ms) so music+vocal NEVER drift over long sessions
                    #[cfg(target_os = "windows")]
                    if let Some((_, ref mut lb_rx, _)) = rec_loopback {
                        while lb_rx.slots() > 4800 {
                            let _ = lb_rx.pop();
                            let _ = lb_rx.pop();
                        }
                    }

                    for &x in &cleaned_48k {
                        // Bus A / Recorder NEVER applies speaker-feedback Hilbert frequency shifting or feedback notches!
                        let (vl, vr) = strip.process_vocal_bus(x, &p, false);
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
                            let (mut rl, mut rr) = (ol, or);
                            #[cfg(target_os = "windows")]
                            if p.record_include_music {
                                if let Some((_, ref mut lb_rx, same_mon)) = rec_loopback {
                                    let lb_l = lb_rx.pop().unwrap_or(0.0);
                                    let lb_r = lb_rx.pop().unwrap_or(0.0);
                                    if p.monitor_enabled && same_mon {
                                        // Same-device Direct Monitor: WASAPI Loopback ALREADY holds sample-locked
                                        // (YouTube/Spotify/Local Stereo Music + Direct Studio Vocal) with ZERO double-voice!
                                        (rl, rr) = rec_limiter.process_stereo(lb_l, lb_r, p.limiter_ceiling_db);
                                    } else {
                                        // Monitor OFF or separate render device: Loopback is 100% pure stereo music ->
                                        // master-mix cleanly with Bus A studio vocal!
                                        (rl, rr) = rec_limiter.process_stereo(
                                            lb_l * 0.85 + vl,
                                            lb_r * 0.85 + vr,
                                            p.limiter_ceiling_db,
                                        );
                                    }
                                }
                            }
                            let _ = w.write_sample((rl.clamp(-1.0, 1.0) * 32767.0) as i16);
                            let _ = w.write_sample((rr.clamp(-1.0, 1.0) * 32767.0) as i16);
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
                                let (at_v, at_det, at_tgt, at_c) = strip.autotune_telemetry();
                                m.autotune_voiced = at_v;
                                m.autotune_detected_note = at_det;
                                m.autotune_target_note = at_tgt;
                                m.autotune_correction_cents = at_c;
                            }
                            if let Some((_, fw)) = &recorder {
                                m.recording = true;
                                m.recording_secs = *fw as f32 / ENGINE_SR as f32;
                                #[cfg(target_os = "windows")]
                                {
                                    m.recording_with_music = p.record_include_music && rec_loopback.is_some();
                                }
                            }
                        }
                    }
                }

                #[cfg(target_os = "windows")]
                drop(rec_loopback.take());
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
            aux_thread: Some(aux_thread),
            ai_thread: Some(ai_thread),
        });
        Ok(())
    }

    /// Decode a local karaoke beat audio file (MP3/WAV/FLAC/OGG/M4A), analyze its musical Key (<8 ms),
    /// and start playback immediately!
    pub fn load_karaoke_file(self: &Arc<Self>, path: &Path) -> Result<(String, DetectedKeyResult)> {
        let track = decode_audio_to_48k_stereo(path)?;
        let detected_key = analyze_karaoke_track_key(&track);
        let name = track.name.clone();
        self.push_direct_cmd(AudioCommand::LoadKaraokeTrack(track));
        Ok((name, detected_key))
    }

    pub fn unload_karaoke(&self) {
        self.push_direct_cmd(AudioCommand::UnloadKaraoke);
        if let Ok(mut ks) = self.karaoke_status.write() {
            *ks = KaraokeStatus::default();
        }
    }

    pub fn local_media_dir(&self) -> PathBuf {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("SONAIRE by BenniX").join("local_media"))
            .unwrap_or_else(|| self.root_dir.join("local_media"));
        let _ = std::fs::create_dir_all(&dir);
        dir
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

/// Compute ultra-tight click-free asymmetric capture/render backlog limits `(target_q, max_q)` in 48 kHz samples.
/// - When `in_frames <= out_frames` (e.g. 3.0 ms Exclusive USB mic -> 10.0 ms speaker): keeps ring queue ultra-low (~1.3 ms target)!
/// - When `in_frames > out_frames` (e.g. 10.0 ms Shared mic -> 2.67 ms wired headphones): absorbs 1 capture burst with zero drops!
fn compute_asymmetric_backlog_bounds(in_period_ms: f32, out_period_frames: u32) -> (usize, usize) {
    let in_frames = ((in_period_ms.max(2.0) * ENGINE_SR as f32) / 1000.0).ceil() as usize;
    let in_frames = in_frames.clamp(96, 960);
    let out_frames = (out_period_frames as usize).clamp(64, 960);
    if in_frames <= out_frames {
        let target_q = 64; // 1.33 ms
        let max_q = in_frames + 128; // 1 capture quantum + 2.67 ms drift cushion
        (target_q, max_q)
    } else {
        let target_q = in_frames + 48;
        let max_q = in_frames + out_frames + 144;
        (target_q, max_q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asymmetric_backlog_bounds_absorb_10ms_usb_bursts_into_2_67ms_speakers() {
        let (target_q, max_q) = compute_asymmetric_backlog_bounds(10.0, 128);
        assert!(528 < 128 + max_q, "Legitimate 10ms USB burst must never trigger false drop");
        assert!(target_q <= 540, "Target backlog should remain tightly bounded (~11ms), got {}", target_q);
        assert!(max_q <= 800, "Hard drift cap must remain <= ~16.7ms, got {}", max_q);

        // 3.0 ms Exclusive USB mic -> 10.0 ms HDMI speaker keeps ring queue razor-thin (~1.3 ms target)!
        let (ex_t, ex_m) = compute_asymmetric_backlog_bounds(3.0, 480);
        assert!(ex_t <= 80, "3ms->10ms Exclusive target should be <= 80 samples (1.6ms), got {}", ex_t);
        assert!(ex_m <= 300, "3ms->10ms Exclusive cap should be <= 300 samples (6.2ms), got {}", ex_m);

        // Symmetric low-latency (3.0ms Exclusive mic -> 2.67ms RAW headphones) stays super tight!
        let (sym_t, sym_m) = compute_asymmetric_backlog_bounds(3.0, 128);
        assert!(sym_t <= 210, "Symmetric 3.0ms target should be <= 210 samples, got {}", sym_t);
        assert!(sym_m <= 450, "Symmetric 3.0ms cap should be <= 450 samples, got {}", sym_m);
    }

    #[test]
    fn rate_adapter_bypasses_identical_rates_and_converts_44k1_to_48k() {
        let mut bypass = MonoRateAdapter::new(48_000, 48_000);
        let src = [0.1_f32, -0.25, 0.5, -0.75];
        let mut out = Vec::new();
        bypass.push_block(&src, |s| out.push(s));
        assert_eq!(out, src);

        let mut up = MonoRateAdapter::new(44_100, 48_000);
        let in_44k1 = vec![0.5_f32; 441];
        let mut out_48k = Vec::new();
        up.push_block(&in_44k1, |s| out_48k.push(s));
        // 441 samples @ 44.1 kHz (10 ms) -> ~480 samples @ 48 kHz
        assert!(
            (out_48k.len() as isize - 480).abs() <= 4,
            "Expected ~480 samples, got {}",
            out_48k.len()
        );
        // 192 kHz USB Condenser Mic -> 48 kHz exact 4:1 anti-aliased decimation (1920 -> 480 samples)
        let mut down = MonoRateAdapter::new(192_000, 48_000);
        let in_192k = vec![0.4_f32; 1920];
        let mut out_from_192k = Vec::new();
        down.push_block(&in_192k, |s| out_from_192k.push(s));
        assert_eq!(out_from_192k.len(), 480);
        assert!((out_from_192k[0] - 0.4).abs() < 1e-4);
    }
}
