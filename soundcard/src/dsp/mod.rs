//! Complete Soundcard Vocal Channel Strip, Parameters, Presets & Real-Time Metering.

pub mod autotune;
pub mod biquad;
pub mod dynamics;
pub mod feedback;
pub mod fx;
pub mod karaoke;
pub mod key_detect;

use serde::{Deserialize, Serialize};

use autotune::{AutoTuneConfig, AutoTuneEngine, AutoTuneScale, AutoTuneTelemetry, midi_to_note_name};
use biquad::{Biquad, FilterKind};
use dynamics::{DeEsser, NoiseGate, SoftLimiter, TubeWarmth, VocalCompressor, db_to_lin, lin_to_db};
use feedback::AntiFeedback;
use fx::{PingPongEcho, PitchShifter, StudioReverb};

fn default_true() -> bool {
    true
}

fn default_music_tempo() -> f32 {
    1.0
}
fn default_autotune_retune_ms() -> f32 {
    14.0
}
fn default_autotune_humanize() -> f32 {
    0.25
}
fn default_autotune_mix() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AiModelChoice {
    #[serde(rename = "bypass")]
    Bypass,
    #[serde(rename = "se_base_48k", alias = "se_base48k")]
    SeBase48k,
    #[serde(rename = "se_pro_48k", alias = "se_pro48k")]
    SePro48k,
    #[serde(rename = "base_16k", alias = "base16k")]
    Base16k,
    #[serde(rename = "voice_lock_16k", alias = "voice_lock16k")]
    VoiceLock16k,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MonitorSource {
    /// Ultra-low-latency direct monitor (<12ms) with studio EQ/Comp/Reverb/Echo + Beat (BEST for singing karaoke!)
    DirectLowLatency,
    /// Monitor exact post-SONAIRE Core 48 kHz vocal + FX (ultra-low ~12 ms latency!)
    PostAi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundcardParams {
    pub preset_name: String,

    // Input Stage
    pub input_gain_db: f32,         // -12 .. +24 dB
    pub input_mute: bool,
    pub phase_invert: bool,
    pub hpf_enabled: bool,
    pub hpf_freq_hz: f32,           // 60 .. 180 Hz

    // Smart Noise Gate
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,     // -70 .. -15 dB
    pub gate_attack_ms: f32,        // 1 .. 30 ms
    pub gate_release_ms: f32,       // 30 .. 400 ms

    // Vang Số Anti-Feedback (Speaker Karaoke Mode)
    pub speaker_mode: bool,
    pub feedback_enabled: bool,
    pub feedback_shift_hz: f32,     // 0.0 .. 8.0 Hz (classic vang số +4.5 Hz SSB shift)
    pub feedback_auto_notch: bool,  // 4-band adaptive surgical howling suppressor
    pub feedback_sensitivity: f32,  // 0.0 .. 1.0

    // SONAIRE Core 48 kHz Native Acoustic Engine
    pub ai_model: AiModelChoice,
    pub ai_threads: usize,          // 2 .. 8
    pub ai_suppression_pct: f32,    // 0 .. 100 %
    pub ai_attenuation_limit_db: Option<f32>, // None or 6..36 dB
    pub ai_input_gain_guard: bool,
    pub ai_voice_lock_mode: String, // "keep" | "mute" | "neutral"
    pub ai_idle_power_save: bool,   // Pause spectral core when muted / dead silent

    // 4-Band Studio Parametric EQ
    pub eq_enabled: bool,
    pub eq_low_db: f32,             // Low Shelf @ 120 Hz (-12 .. +12 dB)
    pub eq_mud_db: f32,             // Peaking @ 320 Hz (-12 .. +12 dB)
    pub eq_presence_db: f32,        // Peaking @ 3200 Hz (-12 .. +12 dB)
    pub eq_air_db: f32,             // High Shelf @ 10000 Hz (-12 .. +12 dB)

    // Vocal De-Esser & Compressor & Tube Warmth
    pub deesser_enabled: bool,
    pub deesser_freq_hz: f32,       // 5000 .. 9000 Hz
    pub deesser_amount: f32,        // 0.0 .. 1.0

    pub comp_enabled: bool,
    pub comp_threshold_db: f32,     // -36 .. 0 dB
    pub comp_ratio: f32,            // 1.5 .. 10.0
    pub comp_attack_ms: f32,        // 2 .. 50 ms
    pub comp_release_ms: f32,       // 40 .. 400 ms
    pub comp_makeup_db: f32,        // 0 .. 18 dB

    pub warmth_amount: f32,         // 0.0 .. 1.0 (Tube saturation)

    // Karaoke FX Rack
    pub reverb_enabled: bool,
    pub reverb_mix: f32,            // 0.0 .. 0.85
    pub reverb_room_size: f32,      // 0.1 .. 0.98
    pub reverb_damping: f32,        // 0.05 .. 0.90
    pub reverb_predelay_ms: f32,    // 0 .. 120 ms
    pub reverb_width: f32,          // 0.0 .. 1.0

    pub echo_enabled: bool,
    pub echo_mix: f32,              // 0.0 .. 0.70
    pub echo_time_ms: f32,          // 80 .. 600 ms
    pub echo_feedback: f32,         // 0.0 .. 0.72
    pub echo_ping_pong: bool,

    pub vocal_pitch_semitones: f32, // -12 .. +12 semitones (0 = natural)

    // SONAIRE Studio Auto-Tune (Formant-Preserving TD-PSOLA Pitch Correction)
    #[serde(default)]
    pub autotune_enabled: bool,
    #[serde(default)]
    pub autotune_key: u8,           // 0 = C .. 11 = B
    #[serde(default)]
    pub autotune_scale: AutoTuneScale,
    #[serde(default = "default_autotune_retune_ms")]
    pub autotune_retune_ms: f32,    // 0 (Hard Trap) .. 80 ms (Natural)
    #[serde(default = "default_autotune_humanize")]
    pub autotune_humanize: f32,     // 0.0 .. 1.0 (vibrato preservation)
    #[serde(default)]
    pub autotune_formant_st: f32,   // -6.0 .. +6.0 st (Throat modeling)
    #[serde(default = "default_autotune_mix")]
    pub autotune_mix: f32,          // 0.0 .. 1.0 (wet/strength)

    // Dual-Bus Output Routing & Karaoke Mix
    pub vocal_fader_db: f32,        // -36 .. +12 dB
    pub monitor_enabled: bool,
    pub monitor_source: MonitorSource,
    pub monitor_volume_db: f32,     // -48 .. +6 dB
    pub virtual_mic_enabled: bool,
    pub virtual_mic_volume_db: f32, // -48 .. +6 dB
    pub send_music_to_virtual_mic: bool,
    pub music_latency_sync: bool,   // Delay beat on Bus A by SONAIRE Core 10 ms frame delay so vocal + beat align!
    #[serde(default = "default_true")]
    pub record_include_music: bool, // Capture YouTube/Spotify/Karaoke backing music together with vocal in WAV recordings!

    // Karaoke Deck Controls
    pub music_volume_db: f32,       // -48 .. +6 dB
    pub music_key_semitones: f32,   // -6 .. +6 semitones
    #[serde(default = "default_music_tempo")]
    pub music_tempo_rate: f32,      // 0.85 .. 1.15x
    pub music_ducking: f32,         // 0.0 .. 0.85 (auto-duck music when talking on stream)

    // Master Safety Limiter
    pub limiter_ceiling_db: f32,    // -3.0 .. -0.2 dBFS
}

impl Default for SoundcardParams {
    fn default() -> Self {
        // Safe, zero-feedback default: ready immediately for AI Voice & Online Meetings
        Self::preset("ai_voice")
    }
}

impl SoundcardParams {
    pub fn preset(id: &str) -> Self {
        let base = Self {
            preset_name: "Karaoke KTV (Nhạc Trẻ)".to_string(),
            input_gain_db: 3.5,
            input_mute: false,
            phase_invert: false,
            hpf_enabled: true,
            hpf_freq_hz: 105.0,
            gate_enabled: true,
            gate_threshold_db: -56.0,
            gate_attack_ms: 3.0,
            gate_release_ms: 260.0,
            speaker_mode: false,
            feedback_enabled: false,
            feedback_shift_hz: 1.5,
            feedback_auto_notch: true,
            feedback_sensitivity: 0.60,
            // Singing Karaoke bypasses speech-call noise suppression so held notes, air & vibrato stay 100% pure!
            ai_model: AiModelChoice::Bypass,
            ai_threads: 4,
            ai_suppression_pct: 0.0,
            ai_attenuation_limit_db: None,
            ai_input_gain_guard: false,
            ai_voice_lock_mode: "keep".to_string(),
            ai_idle_power_save: false,
            eq_enabled: true,
            eq_low_db: -0.5,
            eq_mud_db: -4.0,
            eq_presence_db: 3.5,
            eq_air_db: 4.2,
            deesser_enabled: true,
            deesser_freq_hz: 6800.0,
            deesser_amount: 0.42,
            comp_enabled: true,
            comp_threshold_db: -22.0,
            comp_ratio: 3.2,
            comp_attack_ms: 10.0,
            comp_release_ms: 130.0,
            comp_makeup_db: 5.5,
            warmth_amount: 0.24,
            reverb_enabled: true,
            reverb_mix: 0.28,
            reverb_room_size: 0.66,
            reverb_damping: 0.44,
            reverb_predelay_ms: 24.0,
            reverb_width: 0.90,
            echo_enabled: true,
            echo_mix: 0.12,
            echo_time_ms: 240.0,
            echo_feedback: 0.24,
            echo_ping_pong: true,
            vocal_pitch_semitones: 0.0,
            autotune_enabled: false,
            autotune_key: 0,
            autotune_scale: AutoTuneScale::Chromatic,
            autotune_retune_ms: 14.0,
            autotune_humanize: 0.25,
            autotune_formant_st: 0.0,
            autotune_mix: 1.0,
            vocal_fader_db: 1.5,
            monitor_enabled: true,
            monitor_source: MonitorSource::DirectLowLatency,
            monitor_volume_db: 0.0,
            virtual_mic_enabled: true,
            virtual_mic_volume_db: 0.0,
            send_music_to_virtual_mic: true,
            music_latency_sync: true,
            record_include_music: true,
            music_volume_db: -4.0,
            music_key_semitones: 0.0,
            music_tempo_rate: 1.0,
            music_ducking: 0.0,
            limiter_ceiling_db: -0.5,
        };

        match id {
            "ai_voice" => Self {
                preset_name: "Nói chuyện với AI (ChatGPT · Gemini · Claude)".to_string(),
                input_gain_db: 4.0,
                hpf_enabled: true,
                hpf_freq_hz: 95.0,
                gate_enabled: true,
                gate_threshold_db: -44.0,
                gate_release_ms: 140.0,
                speaker_mode: false,
                feedback_enabled: false,
                ai_model: AiModelChoice::SeBase48k,
                ai_suppression_pct: 100.0,
                ai_input_gain_guard: true,
                ai_idle_power_save: false,
                eq_enabled: true,
                eq_low_db: 0.0,
                eq_mud_db: -3.0,
                eq_presence_db: 3.5,
                eq_air_db: 1.5,
                deesser_enabled: true,
                deesser_amount: 0.45,
                comp_enabled: true,
                comp_threshold_db: -18.0,
                comp_ratio: 3.5,
                comp_makeup_db: 3.5,
                warmth_amount: 0.05,
                reverb_enabled: false,
                reverb_mix: 0.0,
                echo_enabled: false,
                echo_mix: 0.0,
                vocal_fader_db: 0.0,
                monitor_enabled: false,
                monitor_source: MonitorSource::PostAi,
                virtual_mic_enabled: true,
                send_music_to_virtual_mic: false,
                record_include_music: false,
                music_ducking: 0.0,
                ..base
            },
            "karaoke_speaker" => Self {
                preset_name: "Loa Ngoài Karaoke (Chống Hú)".to_string(),
                input_gain_db: 2.0,
                hpf_enabled: true,
                hpf_freq_hz: 115.0,
                gate_enabled: true,
                gate_threshold_db: -50.0,
                gate_release_ms: 240.0,
                speaker_mode: true,
                feedback_enabled: true,
                feedback_shift_hz: 1.5,
                feedback_auto_notch: true,
                feedback_sensitivity: 0.60,
                ai_model: AiModelChoice::Bypass,
                ai_suppression_pct: 0.0,
                eq_low_db: -1.0,
                eq_mud_db: -4.2,
                eq_presence_db: 3.0,
                eq_air_db: 3.2,
                comp_threshold_db: -22.0,
                comp_ratio: 3.2,
                comp_makeup_db: 4.5,
                warmth_amount: 0.22,
                reverb_enabled: true,
                reverb_mix: 0.22,
                reverb_room_size: 0.60,
                reverb_damping: 0.50,
                reverb_predelay_ms: 20.0,
                echo_enabled: true,
                echo_mix: 0.10,
                echo_time_ms: 235.0,
                echo_feedback: 0.22,
                vocal_fader_db: 1.0,
                monitor_enabled: true,
                monitor_source: MonitorSource::DirectLowLatency,
                monitor_volume_db: -1.5,
                record_include_music: true,
                ..base
            },
            "bolero_tru_tinh" => Self {
                preset_name: "Bolero / Trữ Tình".to_string(),
                eq_low_db: 0.5,
                eq_mud_db: -3.5,
                eq_presence_db: 2.8,
                eq_air_db: 4.5,
                warmth_amount: 0.34,
                comp_threshold_db: -23.0,
                comp_ratio: 3.4,
                comp_makeup_db: 5.5,
                reverb_enabled: true,
                reverb_mix: 0.36,
                reverb_room_size: 0.80,
                reverb_damping: 0.38,
                reverb_predelay_ms: 28.0,
                reverb_width: 0.95,
                echo_enabled: true,
                echo_mix: 0.20,
                echo_time_ms: 280.0,
                echo_feedback: 0.34,
                echo_ping_pong: true,
                ..base
            },
            "usuk_autotune" => Self {
                preset_name: "US-UK Studio Auto-Tune (Pop / Trap)".to_string(),
                input_gain_db: 3.5,
                eq_low_db: -0.5,
                eq_mud_db: -4.2,
                eq_presence_db: 3.8,
                eq_air_db: 4.8,
                deesser_enabled: true,
                deesser_amount: 0.48,
                comp_threshold_db: -23.0,
                comp_ratio: 3.8,
                comp_attack_ms: 8.0,
                comp_release_ms: 115.0,
                comp_makeup_db: 6.0,
                warmth_amount: 0.26,
                autotune_enabled: true,
                autotune_key: 0,
                autotune_scale: AutoTuneScale::Chromatic,
                autotune_retune_ms: 12.0,
                autotune_humanize: 0.22,
                autotune_formant_st: 0.0,
                autotune_mix: 1.0,
                reverb_enabled: true,
                reverb_mix: 0.26,
                reverb_room_size: 0.68,
                reverb_damping: 0.40,
                reverb_predelay_ms: 26.0,
                echo_enabled: true,
                echo_mix: 0.14,
                echo_time_ms: 230.0,
                echo_feedback: 0.26,
                monitor_enabled: true,
                monitor_source: MonitorSource::DirectLowLatency,
                monitor_volume_db: 0.0,
                ..base
            },
            "studio_ballad" => Self {
                preset_name: "Studio Ballad / Acoustic".to_string(),
                eq_low_db: 0.0,
                eq_mud_db: -3.8,
                eq_presence_db: 3.4,
                eq_air_db: 4.0,
                deesser_amount: 0.46,
                warmth_amount: 0.26,
                reverb_enabled: true,
                reverb_mix: 0.24,
                reverb_room_size: 0.64,
                reverb_damping: 0.46,
                reverb_predelay_ms: 30.0,
                echo_enabled: false,
                echo_mix: 0.0,
                ..base
            },
            "meeting_discord" => Self {
                preset_name: "Họp Online / Discord (Siêu Sạch)".to_string(),
                hpf_freq_hz: 100.0,
                gate_enabled: true,
                gate_threshold_db: -44.0,
                gate_release_ms: 140.0,
                ai_model: AiModelChoice::SeBase48k,
                ai_suppression_pct: 100.0,
                eq_low_db: 0.5,
                eq_mud_db: -2.5,
                eq_presence_db: 3.5,
                eq_air_db: 1.5,
                deesser_amount: 0.40,
                comp_threshold_db: -18.0,
                comp_ratio: 4.0,
                comp_makeup_db: 4.0,
                warmth_amount: 0.08,
                reverb_enabled: false,
                reverb_mix: 0.0,
                echo_enabled: false,
                echo_mix: 0.0,
                vocal_fader_db: 0.0,
                monitor_enabled: false,
                monitor_source: MonitorSource::PostAi,
                send_music_to_virtual_mic: false,
                record_include_music: false,
                music_ducking: 0.55,
                ..base
            },
            "podcast_voice" => Self {
                preset_name: "Podcast / Livestream Radio".to_string(),
                hpf_freq_hz: 85.0,
                gate_enabled: true,
                gate_threshold_db: -46.0,
                gate_release_ms: 150.0,
                ai_model: AiModelChoice::SeBase48k,
                ai_suppression_pct: 95.0,
                eq_low_db: 3.5,
                eq_mud_db: -3.5,
                eq_presence_db: 3.0,
                eq_air_db: 2.5,
                deesser_amount: 0.50,
                comp_threshold_db: -20.0,
                comp_ratio: 4.5,
                comp_makeup_db: 5.5,
                warmth_amount: 0.35,
                reverb_enabled: false,
                echo_enabled: false,
                vocal_fader_db: 0.0,
                monitor_enabled: false,
                send_music_to_virtual_mic: true,
                record_include_music: false,
                music_ducking: 0.65,
                ..base
            },
            "raw_bypass" => Self {
                preset_name: "Raw Bypass (So sánh A/B)".to_string(),
                input_gain_db: 0.0,
                hpf_enabled: false,
                gate_enabled: false,
                ai_model: AiModelChoice::Bypass,
                eq_enabled: false,
                deesser_enabled: false,
                comp_enabled: false,
                warmth_amount: 0.0,
                reverb_enabled: false,
                echo_enabled: false,
                vocal_pitch_semitones: 0.0,
                ..base
            },
            _ => base,
        }
    }

    pub fn preset_catalog() -> Vec<(&'static str, &'static str, &'static str)> {
        vec![
            ("ai_voice", "Nói chuyện với AI", "Tối ưu nhận diện giọng nói cho ChatGPT, Gemini, Claude — chặn tuyệt đối tiếng ồn & giọng người xung quanh"),
            ("meeting_discord", "Họp Online / Discord", "Giọng họp rõ nét, ấm tự nhiên cho Zoom, Google Meet, Teams, Discord, Zalo"),
            ("karaoke_ktv", "Karaoke Tai Nghe", "Độ trễ siêu thấp không vấp nhịp, Reverb KTV sáng + Echo mượt"),
            ("karaoke_speaker", "Karaoke Loa Ngoài (Chống Hú)", "Chống Hú Vang Số thông minh (+1.5Hz giữ đúng tông + cắt hú nhận diện giọng hát)"),
            ("usuk_autotune", "US-UK Studio Auto-Tune", "Chỉnh phô giọng chuẩn phòng thu US-UK (PSOLA giữ nguyên màu giọng) + EQ sáng hiện đại"),
            ("bolero_tru_tinh", "Bolero / Trữ Tình", "Reverb Hall sâu + Ping-Pong Echo 265ms + Ấm giọng Tube"),
            ("studio_ballad", "Studio Ballad", "Giọng mộc tinh tế, Hall mượt không echo, De-Esser êm"),
            ("podcast_voice", "Podcast / Livestream", "Giọng trầm ấm radio + Auto-Ducking tự hạ nhạc nền khi nói"),
            ("raw_bypass", "Âm thanh gốc (So sánh A/B)", "Tắt toàn bộ AI & hiệu ứng để so sánh trực tiếp với micro gốc"),
        ]
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveMeters {
    pub in_peak_db: f32,
    pub in_rms_db: f32,
    pub ai_peak_db: f32,
    pub comp_gr_db: f32,
    pub gate_open: bool,
    pub vmic_peak_l_db: f32,
    pub vmic_peak_r_db: f32,
    pub mon_peak_l_db: f32,
    pub mon_peak_r_db: f32,
    pub voice_lock_activity: f32,
    pub voice_lock_enrolled: bool,
    pub ai_infer_ms: f32,
    pub ai_p95_ms: f32,
    pub dsp_ms: f32,
    pub total_latency_ms: f32,
    pub monitor_latency_ms: f32,
    pub monitor_engine_mode: String,
    pub monitor_raw_bypass: bool,
    pub monitor_is_bluetooth: bool,
    #[serde(default)]
    pub monitor_is_display_audio: bool,
    pub xruns: u64,
    pub cpu_pct: f32,
    pub ram_mb: f32,
    pub active_model_label: String,
    pub recording: bool,
    pub recording_secs: f32,
    pub recording_with_music: bool,
    pub feedback_locked_hz: Vec<f32>,
    pub autotune_voiced: bool,
    pub autotune_detected_note: String,
    pub autotune_target_note: String,
    pub autotune_correction_cents: f32,
}

/// Complete single-bus Vocal DSP Strip (zero allocations during `process_sample`).
/// We instantiate TWO strips: one for Bus A (Post-AI Virtual Mic) and one for Bus B (Low-Latency Direct Monitor)
/// when `MonitorSource::DirectLowLatency` is active, so singing on headphones has <12ms latency WITH full Reverb/Echo/EQ!
pub struct VocalStrip {
    sr: f32,
    hpf: Biquad,
    eq_low: Biquad,
    eq_mud: Biquad,
    eq_pres: Biquad,
    eq_air: Biquad,
    gate: NoiseGate,
    anti_fb: AntiFeedback,
    deesser: DeEsser,
    comp: VocalCompressor,
    warmth: TubeWarmth,
    pitch: PitchShifter,
    autotune: AutoTuneEngine,
    reverb: StudioReverb,
    echo: PingPongEcho,
    pub limiter: SoftLimiter,

    // Cached EQ settings to avoid recalculating sin/cos every sample
    last_hpf: f32,
    last_low: f32,
    last_mud: f32,
    last_pres: f32,
    last_air: f32,
}

impl VocalStrip {
    pub fn new(sr: f32) -> Self {
        let mut s = Self {
            sr,
            hpf: Biquad::bypass(),
            eq_low: Biquad::bypass(),
            eq_mud: Biquad::bypass(),
            eq_pres: Biquad::bypass(),
            eq_air: Biquad::bypass(),
            gate: NoiseGate::new(sr),
            anti_fb: AntiFeedback::new(sr),
            deesser: DeEsser::new(sr),
            comp: VocalCompressor::new(sr),
            warmth: TubeWarmth::new(),
            pitch: PitchShifter::new(sr),
            autotune: AutoTuneEngine::new(sr),
            reverb: StudioReverb::new(sr),
            echo: PingPongEcho::new(sr),
            limiter: SoftLimiter::new(sr),
            last_hpf: -1.0,
            last_low: f32::NAN,
            last_mud: f32::NAN,
            last_pres: f32::NAN,
            last_air: f32::NAN,
        };
        s.sync_filters(&SoundcardParams::default());
        s
    }

    pub fn sync_filters(&mut self, p: &SoundcardParams) {
        if (p.hpf_freq_hz - self.last_hpf).abs() > 0.5 {
            self.hpf.configure(FilterKind::HighPass, self.sr, p.hpf_freq_hz, 0.707, 0.0);
            self.last_hpf = p.hpf_freq_hz;
        }
        if (p.eq_low_db - self.last_low).abs() > 0.02 || self.last_low.is_nan() {
            self.eq_low.configure(FilterKind::LowShelf, self.sr, 120.0, 0.75, p.eq_low_db);
            self.last_low = p.eq_low_db;
        }
        if (p.eq_mud_db - self.last_mud).abs() > 0.02 || self.last_mud.is_nan() {
            self.eq_mud.configure(FilterKind::Peaking, self.sr, 320.0, 1.2, p.eq_mud_db);
            self.last_mud = p.eq_mud_db;
        }
        if (p.eq_presence_db - self.last_pres).abs() > 0.02 || self.last_pres.is_nan() {
            self.eq_pres.configure(FilterKind::Peaking, self.sr, 3200.0, 1.1, p.eq_presence_db);
            self.last_pres = p.eq_presence_db;
        }
        if (p.eq_air_db - self.last_air).abs() > 0.02 || self.last_air.is_nan() {
            self.eq_air.configure(FilterKind::HighShelf, self.sr, 10000.0, 0.707, p.eq_air_db);
            self.last_air = p.eq_air_db;
        }
    }

    pub fn reset_fx(&mut self) {
        self.reverb.reset();
        self.echo.reset();
        self.pitch.reset();
        self.autotune.reset();
        self.anti_fb.reset();
    }

    pub fn autotune_telemetry(&self) -> (bool, String, String, f32) {
        let t: &AutoTuneTelemetry = &self.autotune.telemetry;
        if !t.voiced {
            return (false, "--".to_string(), "--".to_string(), 0.0);
        }
        (
            true,
            midi_to_note_name(t.detected_midi.round() as i32),
            midi_to_note_name(t.target_midi),
            (t.correction_cents * 10.0).round() / 10.0,
        )
    }

    pub fn clear_feedback_notches(&mut self) {
        self.anti_fb.clear_notches();
    }

    pub fn feedback_locked_hz(&self) -> Vec<f32> {
        self.anti_fb.locked_frequencies()
    }

    pub fn gate_open(&self) -> bool {
        self.gate.is_open()
    }

    pub fn comp_gr_db(&self) -> f32 {
        self.comp.last_gr_db
    }

    /// Process 1 vocal sample (mono in -> stereo `(L, R)` out with Modulated FDN Reverb/Echo).
    #[inline(always)]
    pub fn process_vocal(&mut self, x: f32, p: &SoundcardParams) -> (f32, f32) {
        self.process_vocal_bus(x, p, true)
    }

    /// Process 1 vocal sample with optional Anti-Feedback bypass (`allow_anti_fb = false` on Bus A / Recording
    /// so speaker frequency-shifting & feedback notches NEVER color recorded vocals or virtual mic!).
    #[inline(always)]
    pub fn process_vocal_bus(
        &mut self,
        mut x: f32,
        p: &SoundcardParams,
        allow_anti_fb: bool,
    ) -> (f32, f32) {
        if p.hpf_enabled {
            x = self.hpf.process(x);
        }
        x = self.gate.process(x, p.gate_enabled, p.gate_threshold_db, p.gate_attack_ms, p.gate_release_ms);
        // Pro Studio Rule #1: Auto-Tune MUST run BEFORE Anti-Feedback (Hilbert shift breaks periodicity!),
        // BEFORE Compressor (compression pumps up speaker music bleed between words!), and BEFORE EQ/Warmth!
        if p.autotune_enabled && p.autotune_mix > 0.001 {
            let at_cfg = AutoTuneConfig {
                enabled: true,
                key_root: p.autotune_key % 12,
                scale: p.autotune_scale,
                retune_speed_ms: p.autotune_retune_ms,
                humanize: p.autotune_humanize,
                formant_shift_st: p.autotune_formant_st,
                amount: p.autotune_mix,
                speaker_safe: p.speaker_mode || p.feedback_enabled,
            };
            x = self.autotune.process(x, &at_cfg);
        }
        if p.vocal_pitch_semitones.abs() > 0.05 {
            x = self.pitch.process(x, p.vocal_pitch_semitones);
        }
        if allow_anti_fb {
            x = self.anti_fb.process(
                x,
                p.feedback_enabled,
                p.feedback_shift_hz,
                p.feedback_auto_notch,
                p.feedback_sensitivity,
            );
        }
        if p.eq_enabled {
            x = self.eq_low.process(x);
            x = self.eq_mud.process(x);
            x = self.eq_pres.process(x);
            x = self.eq_air.process(x);
        }
        x = self.deesser.process(x, p.deesser_enabled, p.deesser_freq_hz, p.deesser_amount);
        x = self.comp.process(
            x,
            p.comp_enabled,
            p.comp_threshold_db,
            p.comp_ratio,
            p.comp_attack_ms,
            p.comp_release_ms,
            p.comp_makeup_db,
        );
        x = self.warmth.process(x, p.warmth_amount);

        let mut l = x;
        let mut r = x;

        if p.echo_enabled && p.echo_mix > 0.001 {
            let (el, er) = self.echo.process_wet(x, p.echo_time_ms, p.echo_feedback, p.echo_ping_pong);
            l += el * p.echo_mix;
            r += er * p.echo_mix;
        }
        if p.reverb_enabled && p.reverb_mix > 0.001 {
            let (rl, rr) = self.reverb.process_wet(
                x,
                p.reverb_room_size,
                p.reverb_damping,
                p.reverb_predelay_ms,
                p.reverb_width,
            );
            l += rl * p.reverb_mix;
            r += rr * p.reverb_mix;
        }

        let vf = db_to_lin(p.vocal_fader_db);
        (l * vf, r * vf)
    }

    /// Compute 48-point EQ frequency response curve (30 Hz..18 kHz) for the console UI.
    pub fn eq_curve_points(p: &SoundcardParams, sr: f32) -> Vec<(f32, f32)> {
        let mut tmp = VocalStrip::new(sr);
        tmp.sync_filters(p);
        let freqs = [
            30.0, 40.0, 55.0, 70.0, 90.0, 110.0, 140.0, 180.0, 220.0, 280.0, 320.0, 400.0,
            500.0, 650.0, 800.0, 1000.0, 1300.0, 1700.0, 2200.0, 2800.0, 3200.0, 4000.0,
            5000.0, 6500.0, 8000.0, 10000.0, 12500.0, 15000.0, 18000.0,
        ];
        freqs
            .iter()
            .map(|&f| {
                let mut db = 0.0_f32;
                if p.hpf_enabled {
                    db += tmp.hpf.magnitude_db(sr, f);
                }
                if p.eq_enabled {
                    db += tmp.eq_low.magnitude_db(sr, f)
                        + tmp.eq_mud.magnitude_db(sr, f)
                        + tmp.eq_pres.magnitude_db(sr, f)
                        + tmp.eq_air.magnitude_db(sr, f);
                }
                (f, db.clamp(-24.0, 18.0))
            })
            .collect()
    }
}

/// Helper to compute peak & RMS dB of a mono buffer.
pub fn block_peak_rms_db(buf: &[f32]) -> (f32, f32) {
    let mut peak = 0.0_f32;
    let mut sum_sq = 0.0_f32;
    for &x in buf {
        let a = x.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += x * x;
    }
    let rms = (sum_sq / (buf.len().max(1) as f32)).sqrt();
    (lin_to_db(peak), lin_to_db(rms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocal_strip_runs_autotune_before_speaker_anti_feedback() {
        let sr = 48_000.0_f32;
        let mut strip = VocalStrip::new(sr);
        let mut p = SoundcardParams::preset("karaoke_speaker");
        p.autotune_enabled = true;
        p.autotune_key = 9; // A Major
        p.autotune_scale = AutoTuneScale::Major;
        p.autotune_retune_ms = 8.0;
        p.feedback_enabled = true;
        p.feedback_shift_hz = 4.5; // Even aggressive Hilbert shift MUST NOT corrupt Auto-Tune tracking!
        strip.sync_filters(&p);

        let f_in = 440.0 * 2.0_f32.powf(-0.35 / 12.0);
        for i in 0..16_000usize {
            let t = i as f32 / sr;
            let voice = 0.30 * (std::f32::consts::TAU * f_in * t).sin()
                + 0.16 * (std::f32::consts::TAU * 2.0 * f_in * t).sin()
                + 0.08 * (std::f32::consts::TAU * 3.0 * f_in * t).sin();
            let _ = strip.process_vocal(voice, &p);
        }
        let (voiced, _det, tgt, _cents) = strip.autotune_telemetry();
        assert!(voiced, "Auto-Tune must stay voiced even with speaker Anti-Feedback active");
        assert_eq!(tgt, "A4", "Auto-Tune must lock onto exact A4 before Hilbert shift, got {}", tgt);
    }
}
