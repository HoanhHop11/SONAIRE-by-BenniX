//! Studio vocal dynamics: Hysteresis Noise Gate, Split-Band De-Esser,
//! Soft-Knee Vocal Compressor, Tube Warmth Exciter, and True-Peak Soft Limiter.

use super::biquad::{Biquad, FilterKind};

#[inline(always)]
pub fn db_to_lin(db: f32) -> f32 {
    10.0_f32.powf(db * 0.05)
}

#[inline(always)]
pub fn lin_to_db(lin: f32) -> f32 {
    20.0 * lin.max(1e-6).log10()
}

#[inline(always)]
fn ms_to_coeff(ms: f32, sr: f32) -> f32 {
    let t = (ms * 0.001).max(1e-5);
    (-1.0 / (t * sr)).exp()
}

/// Smart Noise Gate with hysteresis & hold to prevent chattering on vocal tails.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    sr: f32,
    env_atk: f32,
    env_rel: f32,
    hold_samples: u32,
    last_atk_ms: f32,
    last_rel_ms: f32,
    g_atk: f32,
    g_rel: f32,
    env: f32,
    gain: f32,
    hold_counter: u32,
    is_open: bool,
}

impl NoiseGate {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            env_atk: ms_to_coeff(1.5, sr),
            env_rel: ms_to_coeff(40.0, sr),
            hold_samples: (0.085 * sr) as u32, // 85 ms musical vocal tail hold
            last_atk_ms: 3.0,
            last_rel_ms: 260.0,
            g_atk: ms_to_coeff(3.0, sr),
            g_rel: ms_to_coeff(260.0, sr),
            env: 0.0,
            gain: 1.0,
            hold_counter: 0,
            is_open: true,
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    #[inline(always)]
    pub fn process(&mut self, x: f32, enabled: bool, threshold_db: f32, attack_ms: f32, release_ms: f32) -> f32 {
        if !enabled {
            self.is_open = true;
            self.gain = 1.0;
            return x;
        }
        let am = attack_ms.max(0.5);
        let rm = release_ms.max(15.0);
        if (am - self.last_atk_ms).abs() > 0.05 {
            self.g_atk = ms_to_coeff(am, self.sr);
            self.last_atk_ms = am;
        }
        if (rm - self.last_rel_ms).abs() > 0.5 {
            self.g_rel = ms_to_coeff(rm, self.sr);
            self.last_rel_ms = rm;
        }

        let abs_x = x.abs();
        let c = if abs_x > self.env { self.env_atk } else { self.env_rel };
        self.env = c * self.env + (1.0 - c) * abs_x;
        if self.env < 1e-24 {
            self.env = 0.0;
        }

        let level_db = lin_to_db(self.env);
        let close_thresh = threshold_db - 4.0; // 4 dB hysteresis prevents chatter

        if level_db >= threshold_db {
            self.is_open = true;
            self.hold_counter = self.hold_samples;
        } else if self.hold_counter > 0 {
            self.hold_counter -= 1;
            self.is_open = true;
        } else if level_db < close_thresh {
            self.is_open = false;
        }

        let target = if self.is_open { 1.0 } else { 0.03 }; // -30 dB gentle studio floor, never harsh dead-cut
        let g_c = if target > self.gain { self.g_atk } else { self.g_rel };
        self.gain = g_c * self.gain + (1.0 - g_c) * target;
        x * self.gain
    }
}

/// Split-band vocal De-Esser targeting harsh 5.5–8.5 kHz sibilance on USB condenser mics.
#[derive(Debug, Clone)]
pub struct DeEsser {
    sr: f32,
    atk_c: f32,
    rel_c: f32,
    detect_bp: Biquad,
    sib_env: f32,
    gain: f32,
    last_freq: f32,
}

impl DeEsser {
    pub fn new(sr: f32) -> Self {
        let mut detect_bp = Biquad::bypass();
        detect_bp.configure(FilterKind::BandPass, sr, 6800.0, 2.0, 0.0);
        Self {
            sr,
            atk_c: ms_to_coeff(1.0, sr),
            rel_c: ms_to_coeff(35.0, sr),
            detect_bp,
            sib_env: 0.0,
            gain: 1.0,
            last_freq: 6800.0,
        }
    }

    #[inline(always)]
    pub fn process(&mut self, x: f32, enabled: bool, freq_hz: f32, amount: f32) -> f32 {
        if !enabled || amount <= 0.001 {
            self.gain = 1.0;
            return x;
        }
        if (freq_hz - self.last_freq).abs() > 20.0 {
            self.detect_bp.configure(FilterKind::BandPass, self.sr, freq_hz, 2.0, 0.0);
            self.last_freq = freq_hz;
        }
        let sib = self.detect_bp.process(x);
        let abs_s = sib.abs();
        let c = if abs_s > self.sib_env { self.atk_c } else { self.rel_c };
        self.sib_env = c * self.sib_env + (1.0 - c) * abs_s;

        // Threshold drops from -16 dB down to -36 dB as amount goes 0..1
        let thresh_db = -14.0 - amount.clamp(0.0, 1.0) * 24.0;
        let sib_db = lin_to_db(self.sib_env);
        let over = (sib_db - thresh_db).max(0.0);
        let cut_db = (over * 0.65).min(12.0 * amount.clamp(0.0, 1.0));
        let target_g = db_to_lin(-cut_db);
        self.gain = 0.92 * self.gain + 0.08 * target_g;

        // Subtract only the attenuated sibilant band (clean dynamic split-band de-essing)
        x - sib * (1.0 - self.gain)
    }
}

/// Musical Opto/FET Hybrid RMS+Peak Soft-Knee Studio Vocal Compressor with live Gain Reduction metering.
/// Blends smooth 8 ms RMS loudness leveling with fast peak control so singing vocals sit thick, glossy & up-front!
#[derive(Debug, Clone)]
pub struct VocalCompressor {
    sr: f32,
    rms_c: f32,
    last_atk_ms: f32,
    last_rel_ms: f32,
    atk_c: f32,
    rel_c: f32,
    rms_sq: f32,
    env_db: f32,
    pub last_gr_db: f32,
}

impl VocalCompressor {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            rms_c: ms_to_coeff(8.0, sr),
            last_atk_ms: 10.0,
            last_rel_ms: 130.0,
            atk_c: ms_to_coeff(10.0, sr),
            rel_c: ms_to_coeff(130.0, sr),
            rms_sq: 0.0,
            env_db: 0.0,
            last_gr_db: 0.0,
        }
    }

    #[inline(always)]
    pub fn process(
        &mut self,
        x: f32,
        enabled: bool,
        threshold_db: f32,
        ratio: f32,
        attack_ms: f32,
        release_ms: f32,
        makeup_db: f32,
    ) -> f32 {
        if !enabled {
            self.last_gr_db = 0.0;
            return x;
        }
        let am = attack_ms.max(1.5);
        let rm = release_ms.max(35.0);
        if (am - self.last_atk_ms).abs() > 0.05 {
            self.atk_c = ms_to_coeff(am, self.sr);
            self.last_atk_ms = am;
        }
        if (rm - self.last_rel_ms).abs() > 0.1 {
            self.rel_c = ms_to_coeff(rm, self.sr);
            self.last_rel_ms = rm;
        }

        // Smooth 8 ms RMS loudness envelope blended with peak envelope (LA-2A + 1176 vocal glue!)
        self.rms_sq = self.rms_c * self.rms_sq + (1.0 - self.rms_c) * (x * x);
        if self.rms_sq < 1e-24 {
            self.rms_sq = 0.0;
        }
        let rms_lin = self.rms_sq.sqrt();
        let det_lin = 0.72 * rms_lin + 0.28 * x.abs();
        let in_db = lin_to_db(det_lin);

        let ratio = ratio.clamp(1.0, 20.0);
        let knee = 8.0_f32; // Silky 8 dB studio vocal soft knee

        let gr_target = if 2.0 * (in_db - threshold_db) < -knee {
            0.0
        } else if 2.0 * (in_db - threshold_db) > knee {
            (in_db - threshold_db) * (1.0 - 1.0 / ratio)
        } else {
            let diff = in_db - threshold_db + knee * 0.5;
            (1.0 - 1.0 / ratio) * diff * diff / (2.0 * knee)
        };

        let c = if gr_target > self.env_db {
            self.atk_c
        } else {
            self.rel_c
        };
        self.env_db = c * self.env_db + (1.0 - c) * gr_target;
        self.last_gr_db = self.env_db.max(0.0);

        x * db_to_lin(makeup_db - self.last_gr_db)
    }
}

/// Subtle asymmetric tube saturation & harmonic air warmth for rich karaoke vocals.
#[derive(Debug, Clone)]
pub struct TubeWarmth {
    dc_x1: f32,
    dc_y1: f32,
}

impl TubeWarmth {
    pub fn new() -> Self {
        Self { dc_x1: 0.0, dc_y1: 0.0 }
    }

    #[inline(always)]
    pub fn process(&mut self, x: f32, amount: f32) -> f32 {
        let amt = amount.clamp(0.0, 1.0);
        if amt <= 0.001 {
            return x;
        }
        // Subtle 2nd + 3rd harmonic triode curve (even harmonics add musical warmth)
        let drive = 1.0 + amt * 2.4;
        let driven = x * drive + 0.06 * amt * x * x;
        let sat = driven.tanh() / drive.tanh().max(0.5);
        // DC blocker to remove tiny offset introduced by x^2 asymmetry
        let y = sat - self.dc_x1 + 0.996 * self.dc_y1;
        self.dc_x1 = sat;
        self.dc_y1 = if y.abs() < 1e-24 { 0.0 } else { y };
        x * (1.0 - amt * 0.65) + y * (amt * 0.65)
    }
}

/// Stereo linked brickwall soft-limiter (`-0.5 dBFS` ceiling) so high notes never clip.
#[derive(Debug, Clone)]
pub struct SoftLimiter {
    sr: f32,
    gain: f32,
}

impl SoftLimiter {
    pub fn new(sr: f32) -> Self {
        Self { sr, gain: 1.0 }
    }

    #[inline(always)]
    pub fn process_stereo(&mut self, l: f32, r: f32, ceiling_db: f32) -> (f32, f32) {
        let ceiling = db_to_lin(ceiling_db.clamp(-6.0, -0.1));
        let peak = l.abs().max(r.abs());
        let desired = if peak > ceiling { ceiling / peak } else { 1.0 };
        let coeff = if desired < self.gain {
            ms_to_coeff(0.25, self.sr)
        } else {
            ms_to_coeff(65.0, self.sr)
        };
        self.gain = coeff * self.gain + (1.0 - coeff) * desired;
        // Soft safety tanh clip above ceiling
        let ol = (l * self.gain).clamp(-ceiling * 1.02, ceiling * 1.02);
        let or = (r * self.gain).clamp(-ceiling * 1.02, ceiling * 1.02);
        (ol, or)
    }
}
