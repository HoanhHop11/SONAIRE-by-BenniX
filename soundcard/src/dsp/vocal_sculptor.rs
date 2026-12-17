//! SONAIRE by BenniX — Real-Time AI Vocal Sculptor (Voice Gender & Rap/Singing Stem Filter).
//! Operates strictly on the isolated stereo vocal stem produced by `sep_base_48k` so the
//! instrumental backing track remains 100% untouched and studio-clean.
//!
//! Modes:
//! - `off`:          Keep original vocal 100%
//! - `mute_all`:     Full Karaoke (0% vocal, controlled by `vocal_guide`)
//! - `mute_male`:    Suppress male vocal register (~80–195 Hz + chest formant), keep female duet
//! - `mute_female`:  Suppress female vocal register (~200–620 Hz + head formant), keep male duet
//! - `mute_rap`:     Suppress fast rhythmic/aperiodic rap verses, preserve melodic singing
//! - `mute_singing`: Suppress sustained melodic singing, preserve rap verses

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::dsp::biquad::{Biquad, FilterKind};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VocalFilterMode {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "mute_all")]
    MuteAll,
    #[serde(rename = "mute_male")]
    MuteMale,
    #[serde(rename = "mute_female")]
    MuteFemale,
    #[serde(rename = "mute_rap")]
    MuteRap,
    #[serde(rename = "mute_singing")]
    MuteSinging,
}

impl Default for VocalFilterMode {
    fn default() -> Self {
        Self::MuteAll
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VocalAnalysis {
    pub pitch_hz: f32,
    pub detected_gender: String, // "male" | "female" | "silent"
    pub detected_style: String,  // "singing" | "rap" | "silent"
    pub male_prob: f32,
    pub rap_prob: f32,
    pub vocal_gain: f32,
}

pub struct VocalSculptor {
    sr: f32,
    // 2:1 decimated mono ring buffer (24 kHz, 720 samples = 30 ms) for fast YIN pitch/harmonicity
    buf_24k: VecDeque<f32>,
    decim_toggle: bool,
    hop_counter: usize,

    // Band-splitting filters on vocal stem for chest vs head vs consonant energy analysis
    bp_chest: Biquad,  // 140 Hz (male chest fundamental)
    bp_head: Biquad,   // 340 Hz (female vocal fundamental)
    bp_cons: Biquad,   // 3800 Hz (percussive rap consonants / sibilants)

    // Register-sculpting filters for subtle simultaneous duet separation
    hp_keep_female: Biquad,
    lp_keep_male: Biquad,

    // Per-hop energy accumulators
    e_total: f32,
    e_chest: f32,
    e_head: f32,
    e_cons: f32,
    prev_env: f32,
    onset_acc: f32,

    // Sliding 350 ms (35-hop) feature history for smooth rap vs singing classification
    yin_hist: VecDeque<f32>,
    pitch_hist: VecDeque<f32>,
    onset_hist: VecDeque<f32>,
    cons_hist: VecDeque<f32>,

    // Smoothed states
    pitch_ema: f32,
    male_prob_ema: f32,
    rap_prob_ema: f32,
    gain_smooth: f32,
    target_gain: f32,
    duet_tilt_smooth: f32, // -1.0 = favor male, 0.0 = flat, +1.0 = favor female

    pub last_analysis: VocalAnalysis,
}

impl VocalSculptor {
    pub fn new(sr: f32) -> Self {
        let mut bp_chest = Biquad::default();
        bp_chest.configure(FilterKind::BandPass, sr, 140.0, 1.1, 0.0);
        let mut bp_head = Biquad::default();
        bp_head.configure(FilterKind::BandPass, sr, 350.0, 1.1, 0.0);
        let mut bp_cons = Biquad::default();
        bp_cons.configure(FilterKind::BandPass, sr, 3800.0, 0.9, 0.0);

        let mut hp_keep_female = Biquad::default();
        hp_keep_female.configure(FilterKind::HighPass, sr, 235.0, 0.707, 0.0);
        let mut lp_keep_male = Biquad::default();
        lp_keep_male.configure(FilterKind::LowPass, sr, 1950.0, 0.707, 0.0);

        Self {
            sr,
            buf_24k: VecDeque::from(vec![0.0; 720]),
            decim_toggle: false,
            hop_counter: 0,
            bp_chest,
            bp_head,
            bp_cons,
            hp_keep_female,
            lp_keep_male,
            e_total: 0.0,
            e_chest: 0.0,
            e_head: 0.0,
            e_cons: 0.0,
            prev_env: 0.0,
            onset_acc: 0.0,
            yin_hist: VecDeque::with_capacity(40),
            pitch_hist: VecDeque::with_capacity(40),
            onset_hist: VecDeque::with_capacity(40),
            cons_hist: VecDeque::with_capacity(40),
            pitch_ema: 0.0,
            male_prob_ema: 0.5,
            rap_prob_ema: 0.25,
            gain_smooth: 0.0,
            target_gain: 0.0,
            duet_tilt_smooth: 0.0,
            last_analysis: VocalAnalysis {
                pitch_hz: 0.0,
                detected_gender: "silent".to_string(),
                detected_style: "silent".to_string(),
                male_prob: 0.5,
                rap_prob: 0.0,
                vocal_gain: 0.0,
            },
        }
    }

    pub fn reset(&mut self) {
        for v in &mut self.buf_24k {
            *v = 0.0;
        }
        self.hop_counter = 0;
        self.e_total = 0.0;
        self.e_chest = 0.0;
        self.e_head = 0.0;
        self.e_cons = 0.0;
        self.onset_acc = 0.0;
        self.yin_hist.clear();
        self.pitch_hist.clear();
        self.onset_hist.clear();
        self.cons_hist.clear();
        self.pitch_ema = 0.0;
        self.male_prob_ema = 0.5;
        self.rap_prob_ema = 0.25;
        self.gain_smooth = 0.0;
        self.target_gain = 0.0;
        self.duet_tilt_smooth = 0.0;
    }

    /// Process a single stereo sample pair of `(backing, vocal)` and return the sculpted stereo mix.
    #[inline]
    pub fn process_sample(
        &mut self,
        bl: f32,
        br: f32,
        vl: f32,
        vr: f32,
        mode: VocalFilterMode,
        vocal_guide: f32,
        sensitivity: f32,
    ) -> (f32, f32) {
        let vm = 0.5 * (vl + vr);
        let c_sig = self.bp_chest.process(vm);
        let h_sig = self.bp_head.process(vm);
        let k_sig = self.bp_cons.process(vm);

        self.e_total += vm * vm;
        self.e_chest += c_sig * c_sig;
        self.e_head += h_sig * h_sig;
        self.e_cons += k_sig * k_sig;

        // Track fast envelope onset energy (key acoustic cue distinguishing rap flow vs held notes)
        let abs_v = vm.abs();
        let env = self.prev_env * 0.965 + abs_v * 0.035;
        if env > self.prev_env {
            self.onset_acc += env - self.prev_env;
        }
        self.prev_env = env;

        // 2:1 decimation into 24 kHz YIN buffer
        self.decim_toggle = !self.decim_toggle;
        if self.decim_toggle {
            self.buf_24k.pop_front();
            self.buf_24k.push_back(vm);
        }

        self.hop_counter += 1;
        if self.hop_counter >= 480 {
            self.analyze_hop(mode, vocal_guide, sensitivity);
            self.hop_counter = 0;
        }

        // Smooth envelope gain (click-free 35ms attack / 160ms release)
        let coeff = if self.target_gain < self.gain_smooth {
            0.00065 // fast suppression (~32 ms)
        } else {
            0.00018 // smooth natural restore (~115 ms)
        };
        self.gain_smooth += (self.target_gain - self.gain_smooth) * coeff;

        // Apply optional gentle spectral register tilt during male/female duet modes
        let (sv_l, sv_r) = match mode {
            VocalFilterMode::MuteMale => {
                let hi_l = self.hp_keep_female.process(vl);
                let hi_r = vr; // keep stereo width natural
                let mix = (self.duet_tilt_smooth.clamp(0.0, 1.0)) * 0.45;
                (vl * (1.0 - mix) + hi_l * mix, vr * (1.0 - mix * 0.5) + hi_r * (mix * 0.5))
            }
            VocalFilterMode::MuteFemale => {
                let lo_l = self.lp_keep_male.process(vl);
                let mix = ((-self.duet_tilt_smooth).clamp(0.0, 1.0)) * 0.45;
                (vl * (1.0 - mix) + lo_l * mix, vr * (1.0 - mix * 0.35))
            }
            _ => (vl, vr),
        };

        let g = self.gain_smooth;
        (bl + sv_l * g, br + sv_r * g)
    }

    fn analyze_hop(&mut self, mode: VocalFilterMode, vocal_guide: f32, sensitivity: f32) {
        let rms = (self.e_total / 480.0).sqrt();
        let chest_r = (self.e_chest / (self.e_total + 1e-9)).sqrt();
        let head_r = (self.e_head / (self.e_total + 1e-9)).sqrt();
        let cons_r = (self.e_cons / (self.e_total + 1e-9)).sqrt();
        let onset_norm = self.onset_acc / (rms + 1e-4);

        self.e_total = 0.0;
        self.e_chest = 0.0;
        self.e_head = 0.0;
        self.e_cons = 0.0;
        self.onset_acc = 0.0;

        let sens = sensitivity.clamp(0.0, 1.0);
        let floor_gain = vocal_guide.clamp(0.0, 1.0);

        if rms < 0.0045 {
            // Silent vocal frame
            self.target_gain = match mode {
                VocalFilterMode::Off => 1.0,
                VocalFilterMode::MuteAll => floor_gain,
                _ => self.target_gain * 0.85 + floor_gain * 0.15,
            };
            self.last_analysis = VocalAnalysis {
                pitch_hz: 0.0,
                detected_gender: "silent".to_string(),
                detected_style: "silent".to_string(),
                male_prob: self.male_prob_ema,
                rap_prob: self.rap_prob_ema,
                vocal_gain: self.gain_smooth,
            };
            return;
        }

        // Fast YIN pitch & aperiodicity estimator on 24 kHz window (tau 38..310 => 77..631 Hz)
        let (pitch_hz, yin_min) = self.estimate_yin_24k();

        // 1. Male vs Female acoustic probability
        // Pitch boundary centered around 195 Hz (tunable ±25 Hz by sensitivity)
        let pitch_split = 195.0 + (0.5 - sens) * 35.0;
        let pitch_male = if pitch_hz > 65.0 && pitch_hz < 620.0 {
            self.pitch_ema = if self.pitch_ema < 1.0 {
                pitch_hz
            } else {
                self.pitch_ema * 0.72 + pitch_hz * 0.28
            };
            let diff = (pitch_split - pitch_hz) / 38.0;
            1.0 / (1.0 + (-diff).exp())
        } else {
            0.5
        };
        // Combine pitch cue (72%) with chest-vs-head formant ratio (28%)
        let formant_male = (chest_r / (chest_r + head_r + 1e-5)).clamp(0.0, 1.0);
        let inst_male = (pitch_male * 0.72 + formant_male * 0.28).clamp(0.0, 1.0);
        self.male_prob_ema = self.male_prob_ema * 0.80 + inst_male * 0.20;

        // 2. Rap vs Melodic Singing acoustic probability over ~350ms window
        if self.yin_hist.len() >= 35 {
            self.yin_hist.pop_front();
            self.pitch_hist.pop_front();
            self.onset_hist.pop_front();
            self.cons_hist.pop_front();
        }
        self.yin_hist.push_back(yin_min);
        self.pitch_hist.push_back(pitch_hz);
        self.onset_hist.push_back(onset_norm);
        self.cons_hist.push_back(cons_r);

        let n = self.yin_hist.len().max(1) as f32;
        let mean_yin = self.yin_hist.iter().sum::<f32>() / n;
        let mean_cons = self.cons_hist.iter().sum::<f32>() / n;
        let mean_onset = self.onset_hist.iter().sum::<f32>() / n;

        // Pitch instability (rapid jumping or unvoiced gaps = rap; smooth held vowels = singing)
        let mut jumps = 0.0_f32;
        let mut prev_p = 0.0_f32;
        for &p in &self.pitch_hist {
            if p > 65.0 && prev_p > 65.0 {
                let ratio = (p / prev_p).max(prev_p / p);
                if ratio > 1.12 {
                    jumps += 1.0;
                }
            } else if (p > 65.0) != (prev_p > 65.0) {
                jumps += 0.6;
            }
            prev_p = p;
        }
        let jump_rate = (jumps / n).clamp(0.0, 1.0);

        // Weighted rap likelihood: higher aperiodicity + higher consonant/onset rate + pitch discontinuity
        let rap_raw = ((mean_yin - 0.14) * 2.1).clamp(0.0, 1.0) * 0.36
            + ((mean_cons - 0.18) * 2.4).clamp(0.0, 1.0) * 0.26
            + ((mean_onset - 0.28) * 1.4).clamp(0.0, 1.0) * 0.22
            + (jump_rate * 2.2).clamp(0.0, 1.0) * 0.16;
        self.rap_prob_ema = self.rap_prob_ema * 0.82 + rap_raw.clamp(0.0, 1.0) * 0.18;

        // 3. Compute target vocal gain based on selected mode
        let rap_thresh = 0.56 - (sens - 0.5) * 0.24; // ~0.44..0.68
        let gender_thresh = 0.52 - (sens - 0.5) * 0.16;

        self.target_gain = match mode {
            VocalFilterMode::Off => 1.0,
            VocalFilterMode::MuteAll => floor_gain,
            VocalFilterMode::MuteMale => {
                if self.male_prob_ema >= gender_thresh {
                    self.duet_tilt_smooth = self.duet_tilt_smooth * 0.8 + 0.2;
                    let strength = ((self.male_prob_ema - gender_thresh) / 0.25).clamp(0.0, 1.0);
                    1.0 - strength * (1.0 - floor_gain.min(0.12))
                } else {
                    self.duet_tilt_smooth *= 0.85;
                    1.0
                }
            }
            VocalFilterMode::MuteFemale => {
                let fem_prob = 1.0 - self.male_prob_ema;
                if fem_prob >= gender_thresh {
                    self.duet_tilt_smooth = self.duet_tilt_smooth * 0.8 - 0.2;
                    let strength = ((fem_prob - gender_thresh) / 0.25).clamp(0.0, 1.0);
                    1.0 - strength * (1.0 - floor_gain.min(0.12))
                } else {
                    self.duet_tilt_smooth *= 0.85;
                    1.0
                }
            }
            VocalFilterMode::MuteRap => {
                if self.rap_prob_ema >= rap_thresh {
                    let strength = ((self.rap_prob_ema - rap_thresh) / 0.18).clamp(0.0, 1.0);
                    1.0 - strength * (1.0 - floor_gain.min(0.10))
                } else {
                    1.0
                }
            }
            VocalFilterMode::MuteSinging => {
                let sing_prob = 1.0 - self.rap_prob_ema;
                let sing_thresh = 1.0 - rap_thresh;
                if sing_prob >= sing_thresh {
                    let strength = ((sing_prob - sing_thresh) / 0.18).clamp(0.0, 1.0);
                    1.0 - strength * (1.0 - floor_gain.min(0.10))
                } else {
                    1.0
                }
            }
        };

        let detected_gender = if self.male_prob_ema >= 0.54 {
            "male"
        } else if self.male_prob_ema <= 0.46 {
            "female"
        } else {
            "duet"
        };
        let detected_style = if self.rap_prob_ema >= rap_thresh {
            "rap"
        } else {
            "singing"
        };

        self.last_analysis = VocalAnalysis {
            pitch_hz: (self.pitch_ema * 10.0).round() / 10.0,
            detected_gender: detected_gender.to_string(),
            detected_style: detected_style.to_string(),
            male_prob: (self.male_prob_ema * 100.0).round() / 100.0,
            rap_prob: (self.rap_prob_ema * 100.0).round() / 100.0,
            vocal_gain: (self.gain_smooth * 100.0).round() / 100.0,
        };
    }

    fn estimate_yin_24k(&self) -> (f32, f32) {
        let sr_half = self.sr * 0.5;
        let w = 360usize; // 15 ms integration window at 24 kHz
        let max_tau = 310usize; // ~77 Hz min F0
        let min_tau = 38usize; // ~631 Hz max F0
        if self.buf_24k.len() < w + max_tau {
            return (0.0, 1.0);
        }

        // Official YIN Step 4 (first local minimum below threshold -> immune to octave-drop errors!)
        let mut cmnd_vals = [1.0_f32; 312];
        let mut running_sum = 0.0_f32;
        let mut global_tau = 0usize;
        let mut global_min = 1.0_f32;

        for tau in 1..=max_tau {
            let mut d = 0.0_f32;
            let mut j = 0usize;
            while j < w {
                let diff = self.buf_24k[j] - self.buf_24k[j + tau];
                d += diff * diff;
                j += 2;
            }
            running_sum += d;
            let cmnd = if running_sum > 1e-12 {
                d * (tau as f32) / running_sum
            } else {
                1.0
            };
            cmnd_vals[tau] = cmnd;
            if tau >= min_tau && cmnd < global_min {
                global_min = cmnd;
                global_tau = tau;
            }
        }

        // First valley below absolute threshold 0.16 finds true F0 without subharmonic octave errors
        let mut tau = min_tau;
        while tau < max_tau {
            if cmnd_vals[tau] < 0.16 {
                while tau + 1 <= max_tau && cmnd_vals[tau + 1] < cmnd_vals[tau] {
                    tau += 1;
                }
                return (sr_half / tau as f32, cmnd_vals[tau]);
            }
            tau += 1;
        }

        if global_tau >= min_tau && global_min < 0.42 {
            (sr_half / global_tau as f32, global_min)
        } else {
            (0.0, global_min.min(1.0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn sculptor_distinguishes_male_and_female_vocals() {
        let sr = 48_000.0;
        let mut s = VocalSculptor::new(sr);

        // Feed 0.6s of synthetic male vocal (125 Hz fundamental + warm harmonics)
        let mut male_out_energy = 0.0_f32;
        for i in 0..28_800 {
            let t = i as f32 / sr;
            let v = 0.25 * (2.0 * PI * 125.0 * t).sin() + 0.12 * (2.0 * PI * 250.0 * t).sin();
            let (ol, _) = s.process_sample(0.0, 0.0, v, v, VocalFilterMode::MuteMale, 0.0, 0.6);
            if i > 14_400 {
                male_out_energy += ol * ol;
            }
        }
        assert!(
            s.last_analysis.male_prob > 0.65,
            "Expected high male_prob for 125 Hz vocal, got {}",
            s.last_analysis.male_prob
        );

        // Reset and feed 0.6s of synthetic female vocal (330 Hz fundamental + bright harmonics)
        s.reset();
        let mut fem_out_energy = 0.0_f32;
        for i in 0..28_800 {
            let t = i as f32 / sr;
            let v = 0.25 * (2.0 * PI * 330.0 * t).sin() + 0.12 * (2.0 * PI * 660.0 * t).sin();
            let (ol, _) = s.process_sample(0.0, 0.0, v, v, VocalFilterMode::MuteMale, 0.0, 0.6);
            if i > 14_400 {
                fem_out_energy += ol * ol;
            }
        }
        assert!(
            s.last_analysis.male_prob < 0.35,
            "Expected low male_prob for 330 Hz female vocal, got {}",
            s.last_analysis.male_prob
        );
        assert!(
            fem_out_energy > male_out_energy * 4.0,
            "MuteMale must keep female vocal much louder than male vocal (fem={} vs male={})",
            fem_out_energy,
            male_out_energy
        );
    }

    #[test]
    fn sculptor_distinguishes_melodic_singing_from_percussive_rap() {
        let sr = 48_000.0;
        let mut s = VocalSculptor::new(sr);

        // 1. Sustained melodic singing (260 Hz smooth harmonic note)
        for i in 0..28_800 {
            let t = i as f32 / sr;
            let v = 0.22 * (2.0 * PI * 260.0 * t).sin() + 0.08 * (2.0 * PI * 520.0 * t).sin();
            s.process_sample(0.0, 0.0, v, v, VocalFilterMode::MuteRap, 0.0, 0.6);
        }
        let sing_rap_prob = s.last_analysis.rap_prob;

        // 2. Rapid percussive consonant/bursty rap-like flow (6.5 Hz gated high-frequency bursts + pitch jumps)
        s.reset();
        let mut rng: u32 = 0x1234_5678;
        for i in 0..28_800 {
            let t = i as f32 / sr;
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((rng >> 16) as f32 / 32768.0) - 1.0;
            let syllable_gate = if ((t * 6.5).fract()) < 0.45 { 1.0 } else { 0.05 };
            let v = syllable_gate * (0.20 * noise + 0.08 * (2.0 * PI * (120.0 + ((i / 2400) % 4) as f32 * 45.0) * t).sin());
            s.process_sample(0.0, 0.0, v, v, VocalFilterMode::MuteRap, 0.0, 0.6);
        }
        let rap_flow_prob = s.last_analysis.rap_prob;
        assert!(
            rap_flow_prob > sing_rap_prob + 0.25,
            "Expected rap flow ({:.2}) to score substantially higher than melodic singing ({:.2})",
            rap_flow_prob,
            sing_rap_prob
        );
    }
}
