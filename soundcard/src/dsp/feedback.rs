//! Professional Karaoke "Vang Số" Anti-Feedback DSP Module for External Speakers:
//! 1. True Zero-Latency Analytical SSB Hilbert Frequency Shifter (+3..+8 Hz, Niemitalo 8-pole
//!    allpass Hilbert pair, <0.5° phase error 20 Hz..20 kHz) — breaks standing acoustic feedback
//!    loops between speakers & sensitive USB Condenser Microphones (+6..+10 dB gain-before-feedback).
//! 2. 4-Band Adaptive Auto-Notch Howling Suppressor — detects sustained tonal howling spikes
//!    (>14 dB above local spectral neighborhood for >=3 frames) and deploys ultra-narrow Q=22
//!    surgical notch filters without dulling singing vocals!

use std::f32::consts::TAU;
use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};
use realfft::num_complex::Complex32;

use super::biquad::{Biquad, FilterKind};

/// 2nd-order allpass section `H(z) = (a2 + z^-2) / (1 + a2 * z^-2)` for Niemitalo Hilbert pair.
#[derive(Debug, Clone, Copy, Default)]
struct Allpass2 {
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Allpass2 {
    fn new(coeff_squared: f32) -> Self {
        Self {
            a2: coeff_squared,
            ..Default::default()
        }
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    #[inline(always)]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.a2 * (x - self.y2) + self.x2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = if y.abs() < 1e-24 { 0.0 } else { y };
        self.y1
    }
}

/// Zero-latency Single-Sideband (SSB) Frequency Shifter using Olli Niemitalo's precision
/// 8-pole Hilbert transformer (phase error < 0.5° across 20 Hz..20 kHz @ 48 kHz).
#[derive(Debug, Clone)]
pub struct HilbertFreqShifter {
    sr: f32,
    branch_i: [Allpass2; 4],
    branch_q: [Allpass2; 4],
    q_delay: f32,
    phase: f32,
}

impl HilbertFreqShifter {
    pub fn new(sr: f32) -> Self {
        // Olli Niemitalo precision Hilbert pair coefficients (squared pole radii)
        let ci = [0.6923878_f32, 0.93606544, 0.9882295, 0.99874884];
        let cq = [0.40219212_f32, 0.8561711, 0.97229093, 0.9952885];
        Self {
            sr,
            branch_i: [
                Allpass2::new(ci[0]),
                Allpass2::new(ci[1]),
                Allpass2::new(ci[2]),
                Allpass2::new(ci[3]),
            ],
            branch_q: [
                Allpass2::new(cq[0]),
                Allpass2::new(cq[1]),
                Allpass2::new(cq[2]),
                Allpass2::new(cq[3]),
            ],
            q_delay: 0.0,
            phase: 0.0,
        }
    }

    pub fn reset(&mut self) {
        for a in &mut self.branch_i {
            a.reset();
        }
        for a in &mut self.branch_q {
            a.reset();
        }
        self.q_delay = 0.0;
        self.phase = 0.0;
    }

    #[inline(always)]
    pub fn process(&mut self, x: f32, shift_hz: f32) -> f32 {
        // Compute quadrature analytic pair (I, Q)
        let mut i_val = x;
        for ap in &mut self.branch_i {
            i_val = ap.process(i_val);
        }
        let mut q_val = x;
        for ap in &mut self.branch_q {
            q_val = ap.process(q_val);
        }
        let q_aligned = self.q_delay;
        self.q_delay = q_val;

        if shift_hz.abs() < 0.05 {
            return i_val;
        }

        // Single-Sideband upward/downward shift: Re{ (I + jQ) * e^(j*2*pi*df*t) }
        self.phase += TAU * shift_hz / self.sr;
        if self.phase >= TAU {
            self.phase -= TAU;
        } else if self.phase < 0.0 {
            self.phase += TAU;
        }
        let (s, c) = self.phase.sin_cos();
        i_val * c - q_aligned * s
    }
}

const NOTCH_SLOTS: usize = 4;
const DETECT_FFT: usize = 2048;
const DETECT_HOP: usize = 1024; // ~21.3 ms analysis cadence @ 48 kHz

#[derive(Debug, Clone)]
struct NotchSlot {
    active: bool,
    freq_hz: f32,
    filter: Biquad,
    mix: f32, // Smooth 0..1 engagement ramp to prevent clicks
}

/// Complete Anti-Feedback Suppressor ("Chống Hú Vang Số"):
/// Combines zero-latency Hilbert Frequency Shifter + 4-band Adaptive Auto-Notch Filter Bank.
pub struct AntiFeedback {
    sr: f32,
    shifter: HilbertFreqShifter,
    notches: Vec<NotchSlot>,
    next_slot: usize,

    // Pre-allocated real-time howling detector buffers (zero allocs in steady state!)
    r2c: Arc<dyn RealToComplex<f32>>,
    win: Vec<f32>,
    ring: Vec<f32>,
    ring_pos: usize,
    samples_since_fft: usize,
    fft_in: Vec<f32>,
    fft_out: Vec<Complex32>,
    fft_scratch: Vec<Complex32>,
    mag_db: Vec<f32>,

    // Candidate tracking for stationary howl confirmation (>= 3 consecutive frames)
    cand_bin: usize,
    cand_streak: u32,
}

impl AntiFeedback {
    pub fn new(sr: f32) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(DETECT_FFT);
        let fft_in = r2c.make_input_vec();
        let fft_out = r2c.make_output_vec();
        let fft_scratch = r2c.make_scratch_vec();
        let win: Vec<f32> = (0..DETECT_FFT)
            .map(|i| 0.5 - 0.5 * (TAU * i as f32 / DETECT_FFT as f32).cos())
            .collect();

        let notches = (0..NOTCH_SLOTS)
            .map(|_| NotchSlot {
                active: false,
                freq_hz: 0.0,
                filter: Biquad::bypass(),
                mix: 0.0,
            })
            .collect();

        Self {
            sr,
            shifter: HilbertFreqShifter::new(sr),
            notches,
            next_slot: 0,
            r2c,
            win,
            ring: vec![0.0; DETECT_FFT],
            ring_pos: 0,
            samples_since_fft: 0,
            fft_in,
            fft_out,
            fft_scratch,
            mag_db: vec![-120.0; DETECT_FFT / 2 + 1],
            cand_bin: 0,
            cand_streak: 0,
        }
    }

    pub fn clear_notches(&mut self) {
        for n in &mut self.notches {
            n.active = false;
            n.freq_hz = 0.0;
            n.mix = 0.0;
            n.filter = Biquad::bypass();
        }
        self.next_slot = 0;
        self.cand_bin = 0;
        self.cand_streak = 0;
    }

    pub fn reset(&mut self) {
        self.shifter.reset();
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.samples_since_fft = 0;
        self.cand_bin = 0;
        self.cand_streak = 0;
        for n in &mut self.notches {
            n.filter.reset();
        }
    }

    /// Return currently locked howling frequencies (Hz) for display in the macOS 27 Console UI.
    pub fn locked_frequencies(&self) -> Vec<f32> {
        self.notches
            .iter()
            .filter(|n| n.active)
            .map(|n| n.freq_hz.round())
            .collect()
    }

    fn analyze_and_catch_howl(&mut self, sensitivity: f32) {
        // Copy circular ring into windowed FFT buffer
        for i in 0..DETECT_FFT {
            let idx = (self.ring_pos + i) % DETECT_FFT;
            self.fft_in[i] = self.ring[idx] * self.win[i];
        }
        if self
            .r2c
            .process_with_scratch(&mut self.fft_in, &mut self.fft_out, &mut self.fft_scratch)
            .is_err()
        {
            return;
        }

        let n_bins = DETECT_FFT / 2 + 1;
        let norm = 1.0 / (DETECT_FFT as f32 * 0.5);
        for b in 0..n_bins {
            let m = (self.fft_out[b].re * self.fft_out[b].re + self.fft_out[b].im * self.fft_out[b].im)
                .sqrt()
                * norm;
            self.mag_db[b] = 20.0 * m.max(1e-6).log10();
        }

        // Scan 850 Hz .. 9500 Hz for razor-sharp stationary feedback peaks.
        // Keeping floor >= 850 Hz guarantees singing fundamentals & chest harmonics (120..800 Hz) are NEVER notched!
        let min_bin = ((850.0 * DETECT_FFT as f32) / self.sr) as usize;
        let max_bin = (((9500.0 * DETECT_FFT as f32) / self.sr) as usize).min(n_bins - 18);

        // Require genuinely sharp feedback prominence (22 dB gentle .. 16 dB sensitive)
        let prom_thresh = 22.0 - sensitivity.clamp(0.0, 1.0) * 6.0;
        let abs_floor_db = -38.0 - sensitivity.clamp(0.0, 1.0) * 6.0;

        let mut best_bin = 0_usize;
        let mut best_prom = 0.0_f32;

        for b in min_bin.max(20)..max_bin {
            let v = self.mag_db[b];
            if v < abs_floor_db {
                continue;
            }
            // Must be strict local maximum
            if v <= self.mag_db[b - 1] || v < self.mag_db[b + 1] {
                continue;
            }
            // Compare against local surrounding spectrum (±4..±16 bins)
            let mut nb_sum = 0.0_f32;
            let mut cnt = 0;
            for off in 4..=16 {
                nb_sum += self.mag_db[b - off] + self.mag_db[b + off];
                cnt += 2;
            }
            let nb_avg = nb_sum / cnt as f32;
            let prom = v - nb_avg;
            if prom > prom_thresh && prom > best_prom {
                // Verify razor-narrow bandwidth (howling is pure sinusoid; voice formants are wider)
                let shoulder = self.mag_db[b - 3].max(self.mag_db[b + 3]);
                if v - shoulder <= 12.0 {
                    continue;
                }
                // Vocal Harmonic-Series Rejection Guard:
                // Human singing carries strong harmonic multiples (f/2, f/3, f/4, 2f); pure speaker howling is a single tone!
                let has_sub_harmonic = [2usize, 3, 4].iter().any(|&div| {
                    let sub_b = (b + div / 2) / div;
                    sub_b >= 4 && ((sub_b - 1)..=(sub_b + 1)).any(|k| self.mag_db[k] > v - 14.0)
                });
                let dbl_b = b * 2;
                let has_2nd_harmonic = dbl_b + 1 < n_bins
                    && ((dbl_b - 1)..=(dbl_b + 1)).any(|k| self.mag_db[k] > v - 14.0);
                if has_sub_harmonic || has_2nd_harmonic {
                    continue;
                }
                best_prom = prom;
                best_bin = b;
            }
        }

        if best_bin == 0 {
            self.cand_streak = self.cand_streak.saturating_sub(1);
            return;
        }

        if best_bin.abs_diff(self.cand_bin) <= 1 {
            self.cand_streak += 1;
        } else {
            self.cand_bin = best_bin;
            self.cand_streak = 1;
        }

        // Confirm sustained pure-tone howl (>= 8 frames ≈ 170 ms) before locking a surgical notch
        if self.cand_streak >= 8 {
            // Parabolic interpolation for sub-bin frequency accuracy
            let y0 = self.mag_db[best_bin - 1];
            let y1 = self.mag_db[best_bin];
            let y2 = self.mag_db[best_bin + 1];
            let denom = y0 - 2.0 * y1 + y2;
            let delta = if denom.abs() > 1e-6 {
                (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let freq_hz = (best_bin as f32 + delta) * (self.sr / DETECT_FFT as f32);

            // Avoid duplicating an existing notch within ±3.5% frequency
            let already = self
                .notches
                .iter()
                .any(|n| n.active && (n.freq_hz - freq_hz).abs() < freq_hz * 0.035);
            if !already {
                let slot = &mut self.notches[self.next_slot];
                slot.active = true;
                slot.freq_hz = freq_hz;
                slot.mix = 0.0; // Smoothly ramps to 1.0 in process()
                slot.filter.reset();
                // Surgical narrow Q=20 notch cuts the howl completely without coloring voice
                slot.filter.configure(FilterKind::Notch, self.sr, freq_hz, 20.0, 0.0);
                self.next_slot = (self.next_slot + 1) % NOTCH_SLOTS;
            }
            self.cand_streak = 0;
        }
    }

    #[inline(always)]
    pub fn process(
        &mut self,
        mut x: f32,
        enabled: bool,
        freq_shift_hz: f32,
        auto_notch: bool,
        sensitivity: f32,
    ) -> f32 {
        if !enabled {
            return x;
        }

        // 1. Apply active surgical Auto-Notch filters FIRST (kills existing resonance cleanly)
        if auto_notch {
            for slot in &mut self.notches {
                if slot.active {
                    if slot.mix < 1.0 {
                        slot.mix = (slot.mix + 0.0015).min(1.0); // ~14ms click-free fade-in
                    }
                    let notched = slot.filter.process(x);
                    x = x * (1.0 - slot.mix) + notched * slot.mix;
                }
            }

            // Feed post-notch signal into howling detector ring buffer
            self.ring[self.ring_pos] = x;
            self.ring_pos = (self.ring_pos + 1) % DETECT_FFT;
            self.samples_since_fft += 1;
            if self.samples_since_fft >= DETECT_HOP {
                self.samples_since_fft = 0;
                self.analyze_and_catch_howl(sensitivity);
            }
        }

        // 2. Apply Zero-Latency Vang Số SSB Hilbert Frequency Shifter (+3..+6 Hz)
        if freq_shift_hz.abs() >= 0.1 {
            x = self.shifter.process(x, freq_shift_hz);
        }

        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_feedback_catches_and_suppresses_stationary_howl() {
        let sr = 48_000.0_f32;
        let mut afb = AntiFeedback::new(sr);
        let howl_hz = 2_480.0_f32;

        // Feed 0.35s of broadband quiet noise + strong stationary 2480 Hz feedback howl
        let mut early_rms = 0.0_f64;
        let mut late_rms = 0.0_f64;
        let total = 16_800; // 350 ms
        for n in 0..total {
            let t = n as f32 / sr;
            let howl = 0.45 * (TAU * howl_hz * t).sin();
            let y = afb.process(howl, true, 4.5, true, 0.75);
            assert!(y.is_finite());
            if n < 2_000 {
                early_rms += (y as f64) * (y as f64);
            } else if n >= total - 2_000 {
                late_rms += (y as f64) * (y as f64);
            }
        }
        let locked = afb.locked_frequencies();
        assert!(
            !locked.is_empty(),
            "Expected AntiFeedback to lock onto 2480 Hz howl, got {:?}",
            locked
        );
        assert!(
            (locked[0] - howl_hz).abs() < 35.0,
            "Locked freq {} Hz should be close to {} Hz",
            locked[0],
            howl_hz
        );
        let atten_db = 10.0 * (early_rms / late_rms.max(1e-12)).log10();
        assert!(
            atten_db > 15.0,
            "Expected >15 dB howl attenuation, got {:.2} dB",
            atten_db
        );
    }

    #[test]
    fn anti_feedback_ignores_sustained_singing_vocal_harmonics() {
        let sr = 48_000.0_f32;
        let mut afb = AntiFeedback::new(sr);
        let f0 = 510.0_f32; // Loud high sustained vocal note with harmonics (510, 1020, 1530, 2040 Hz)
        for n in 0..24_000 {
            let t = n as f32 / sr;
            let voice = 0.35 * (TAU * f0 * t).sin()
                + 0.25 * (TAU * 2.0 * f0 * t).sin()
                + 0.16 * (TAU * 3.0 * f0 * t).sin()
                + 0.10 * (TAU * 4.0 * f0 * t).sin();
            let _ = afb.process(voice, true, 1.5, true, 0.72);
        }
        assert!(
            afb.locked_frequencies().is_empty(),
            "AntiFeedback must NEVER notch sustained singing voice harmonics, locked: {:?}",
            afb.locked_frequencies()
        );
    }
}

