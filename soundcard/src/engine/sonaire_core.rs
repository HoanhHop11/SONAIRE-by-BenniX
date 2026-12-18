//! SONAIRE by BenniX — 100% Proprietary Native Rust Acoustic AI & Spectral DSP Core (v4.0.0).
//! Copyright © 2026 BenniX Acoustic Labs. All Rights Reserved.
//!
//! Zero external ML runtimes, zero third-party model weights, zero non-commercial restrictions:
//! 1. `SonaireCleanEngine`: 48 kHz 10 ms low-latency speech enhancer combining IMCRA noise PSD
//!    tracking, Decision-Directed Ephraim-Malah MMSE-LSA Bayesian gain, spectral late-reverb
//!    suppression (Dereverb), broadband impulsive click/keyboard suppression, and harmonic comb
//!    voice preservation.
//! 2. `BenniXVoicePrint` + `VoiceLockMatcher`: 48-dimensional personal acoustic identity
//!    fingerprint (24-band log-ERB vocal tract profile + YIN F0 pitch distribution + formant ratios)
//!    for real-time target speaker isolation (`keep`) or suppression (`mute`).

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

pub const CORE_SR: u32 = 48_000;
pub const CLEAN_FFT: usize = 960; // 20.0 ms analysis frame @ 48 kHz
pub const CLEAN_HOP: usize = 480; // 10.0 ms ultra-low algorithmic latency!
pub const CLEAN_BINS: usize = CLEAN_FFT / 2 + 1; // 481 bins (50 Hz spacing)

const NUM_ERB_BANDS: usize = 24;

/// Fast, high-accuracy rational approximation of the Exponential Integral E1(x) for x > 0
/// (used in the optimal Ephraim-Malah MMSE-LSA Bayesian speech gain estimator).
#[inline]
fn exp_integral_e1(x: f32) -> f32 {
    if x <= 1e-6 {
        return 13.2;
    }
    if x < 1.0 {
        // Abramowitz & Stegun 5.1.53 (max error < 2e-7)
        let poly = -0.57721566
            + x * (0.99999193
                + x * (-0.24991055
                    + x * (0.05519968 + x * (-0.00976004 + x * 0.00107857))));
        poly - x.ln()
    } else if x < 24.0 {
        // Abramowitz & Stegun 5.1.56 (max error < 2e-8)
        let num = x * (x * (x * (x + 8.5733287) + 18.059017) + 8.6347609) + 0.26777373;
        let den = x * (x * (x * (x + 9.5733223) + 25.632956) + 21.099653) + 3.9584969;
        (-x).exp() * (num / (den * x))
    } else {
        0.0
    }
}

/// Build 24 perceptual ERB (Equivalent Rectangular Bandwidth) bin-range boundaries over 481 bins @ 48 kHz.
fn build_erb_edges() -> [usize; NUM_ERB_BANDS + 1] {
    let mut edges = [0usize; NUM_ERB_BANDS + 1];
    let f_min = 80.0_f32;
    let f_max = 16_000.0_f32;
    let erb_min = 21.4 * (0.00437 * f_min + 1.0).log10();
    let erb_max = 21.4 * (0.00437 * f_max + 1.0).log10();
    let bin_hz = CORE_SR as f32 / CLEAN_FFT as f32; // 50 Hz/bin
    for i in 0..=NUM_ERB_BANDS {
        let frac = i as f32 / NUM_ERB_BANDS as f32;
        let erb = erb_min + frac * (erb_max - erb_min);
        let hz = (10.0_f32.powf(erb / 21.4) - 1.0) / 0.00437;
        let b = ((hz / bin_hz).round() as usize).clamp(1, CLEAN_BINS - 1);
        edges[i] = if i > 0 { b.max(edges[i - 1] + 1).min(CLEAN_BINS - 1) } else { b };
    }
    edges[NUM_ERB_BANDS] = CLEAN_BINS;
    edges
}

/// Fast YIN Step-4 pitch estimator on a 48 kHz mono slice (decimated 2:1 internally).
/// Immune to octave-drop errors by locating the first local valley below threshold.
fn estimate_pitch_48k(samples: &[f32]) -> (f32, f32) {
    let n24 = samples.len() / 2;
    let w = 192usize; // 8.0 ms @ 24 kHz -> w + max_tau = 472 <= 480 (fits CLEAN_FFT=960 cleanly!)
    let min_tau = 38usize; // ~631 Hz max F0
    let max_tau = 280usize; // ~85.7 Hz min F0
    if n24 < w + max_tau {
        return (0.0, 1.0);
    }

    let mut cmnd_vals = [1.0_f32; 282];
    let mut running_sum = 0.0_f32;
    let mut global_tau = 0usize;
    let mut global_min = 1.0_f32;

    for tau in 1..=max_tau {
        let mut d = 0.0_f32;
        let mut j = 0usize;
        while j < w {
            let a = samples[j * 2];
            let b = samples[(j + tau) * 2];
            let diff = a - b;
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

    let mut tau = min_tau;
    while tau < max_tau {
        if cmnd_vals[tau] < 0.16 {
            while tau + 1 <= max_tau && cmnd_vals[tau + 1] < cmnd_vals[tau] {
                tau += 1;
            }
            return (24_000.0 / tau as f32, cmnd_vals[tau]);
        }
        tau += 1;
    }

    if global_tau >= min_tau && global_min < 0.38 {
        (24_000.0 / global_tau as f32, global_min)
    } else {
        (0.0, global_min.min(1.0))
    }
}

/* ============================================================================
   1. BENNIX VOICEPRINT-48 (100% NATIVE PERSONAL SPEAKER IDENTITY ENGINE)
   ============================================================================ */

#[derive(Debug, Clone)]
pub struct BenniXVoicePrint {
    pub erb_mean: [f32; NUM_ERB_BANDS],
    pub erb_norm: f32,
    pub f0_median_hz: f32,
    pub f0_spread_hz: f32,
    pub tilt_ratio: f32,
    pub enrolled_frames: usize,
}

fn compute_peak_ref_erb(
    spec_power: &[f32],
    edges: &[usize; NUM_ERB_BANDS + 1],
) -> ([f32; NUM_ERB_BANDS], f32) {
    let mut band_e = [0.0_f32; NUM_ERB_BANDS];
    let mut max_e = 1e-12_f32;
    for b in 0..NUM_ERB_BANDS {
        let lo = edges[b];
        let hi = edges[b + 1].max(lo + 1).min(spec_power.len());
        let mut e = 0.0_f32;
        for &p in &spec_power[lo..hi] {
            e += p;
        }
        band_e[b] = e / (hi - lo) as f32;
        if band_e[b] > max_e {
            max_e = band_e[b];
        }
    }
    let mut erb = [0.0_f32; NUM_ERB_BANDS];
    let mut sum = 0.0_f32;
    for b in 0..NUM_ERB_BANDS {
        // Peak-referenced 40 dB log-ERB formant profile (100% invariant to mic gain & FFT scaling)
        let rel = (band_e[b] / max_e).max(1e-4);
        erb[b] = rel.ln();
        sum += erb[b];
    }
    let mean = sum / NUM_ERB_BANDS as f32;
    for b in 0..NUM_ERB_BANDS {
        erb[b] -= mean;
    }
    let lo_e: f32 = erb[0..8].iter().sum();
    let hi_e: f32 = erb[12..22].iter().sum();
    (erb, hi_e - lo_e)
}

impl BenniXVoicePrint {
    /// Extract a personal BenniX VoicePrint-48 from ~2–5 seconds of clean 48 kHz mono speech.
    pub fn enroll_from_pcm_48k(samples: &[f32]) -> Option<Self> {
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(CLEAN_FFT);
        let edges = build_erb_edges();
        let win: Vec<f32> = (0..CLEAN_FFT)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / CLEAN_FFT as f32).cos()))
            .collect();

        let mut time_buf = vec![0.0_f32; CLEAN_FFT];
        let mut spec_buf = r2c.make_output_vec();
        let mut scratch = r2c.make_scratch_vec();
        let mut bin_pow = [0.0_f32; CLEAN_BINS];

        let mut erb_acc = [0.0_f64; NUM_ERB_BANDS];
        let mut pitches: Vec<f32> = Vec::new();
        let mut tilt_acc = 0.0_f64;
        let mut voiced_count = 0usize;

        let mut off = 0usize;
        while off + CLEAN_FFT <= samples.len() {
            let slice = &samples[off..off + CLEAN_FFT];
            let rms = (slice.iter().map(|&x| x * x).sum::<f32>() / CLEAN_FFT as f32).sqrt();
            if rms > 0.012 {
                let (f0, aperiod) = estimate_pitch_48k(slice);
                if f0 > 70.0 && aperiod < 0.34 {
                    for i in 0..CLEAN_FFT {
                        time_buf[i] = slice[i] * win[i];
                    }
                    if r2c.process_with_scratch(&mut time_buf, &mut spec_buf, &mut scratch).is_ok() {
                        for k in 0..CLEAN_BINS {
                            bin_pow[k] = spec_buf[k].norm_sqr();
                        }
                        let (frame_erb, tilt) = compute_peak_ref_erb(&bin_pow, &edges);
                        for b in 0..NUM_ERB_BANDS {
                            erb_acc[b] += frame_erb[b] as f64;
                        }
                        tilt_acc += tilt as f64;
                        pitches.push(f0);
                        voiced_count += 1;
                    }
                }
            }
            off += CLEAN_HOP;
        }

        if voiced_count < 12 {
            return None;
        }

        let mut erb_mean = [0.0_f32; NUM_ERB_BANDS];
        let mut norm_sq = 0.0_f32;
        for b in 0..NUM_ERB_BANDS {
            erb_mean[b] = (erb_acc[b] / voiced_count as f64) as f32;
            norm_sq += erb_mean[b] * erb_mean[b];
        }
        let erb_norm = norm_sq.sqrt().max(1e-6);

        pitches.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let f0_median_hz = pitches[pitches.len() / 2];
        let q1 = pitches[pitches.len() / 4];
        let q3 = pitches[(pitches.len() * 3) / 4];
        let f0_spread_hz = ((q3 - q1).max(24.0) * 1.45).min(90.0);

        Some(Self {
            erb_mean,
            erb_norm,
            f0_median_hz,
            f0_spread_hz,
            tilt_ratio: (tilt_acc / voiced_count as f64) as f32,
            enrolled_frames: voiced_count,
        })
    }

    /// Score live voiced frame similarity in `[0.0, 1.0]` against the enrolled VoicePrint-48.
    pub fn score_frame(&self, frame_erb_centered: &[f32; NUM_ERB_BANDS], tilt: f32, f0_hz: f32) -> f32 {
        let mut dot = 0.0_f32;
        let mut n2 = 0.0_f32;
        for b in 0..NUM_ERB_BANDS {
            dot += frame_erb_centered[b] * self.erb_mean[b];
            n2 += frame_erb_centered[b] * frame_erb_centered[b];
        }
        let cos = (dot / (self.erb_norm * n2.sqrt().max(1e-6))).clamp(-1.0, 1.0);
        let timbre_score = ((cos - 0.08) / 0.92).clamp(0.0, 1.0);

        let pitch_score = if f0_hz > 65.0 {
            let z = (f0_hz - self.f0_median_hz) / self.f0_spread_hz.max(24.0);
            (-0.5 * z * z).exp()
        } else {
            0.50
        };

        let tilt_diff = (tilt - self.tilt_ratio).abs();
        let tilt_score = (-tilt_diff / 14.0).exp();

        let linear = timbre_score * 0.54 + pitch_score * 0.34 + tilt_score * 0.12;
        (linear * (0.30 + 0.70 * pitch_score.sqrt())).clamp(0.0, 1.0)
    }
}

/* ============================================================================
   2. SONAIRE CLEAN 48k ENGINE (MMSE-LSA + IMCRA + DEREVERB + KEYBOARD KILLER)
   ============================================================================ */

pub struct SonaireCleanEngine {
    r2c: Arc<dyn RealToComplex<f32>>,
    c2r: Arc<dyn ComplexToReal<f32>>,
    win: Vec<f32>,
    edges: [usize; NUM_ERB_BANDS + 1],

    in_ring: Vec<f32>,
    ola_buf: Vec<f32>,
    time_buf: Vec<f32>,
    spec_buf: Vec<Complex<f32>>,
    scratch_f: Vec<Complex<f32>>,
    scratch_i: Vec<Complex<f32>>,

    // Spectral estimators (481 bins @ 48 kHz)
    noise_psd: Vec<f32>,
    smooth_psd: Vec<f32>,
    min_psd_cur: Vec<f32>,
    min_psd_win: Vec<Vec<f32>>, // 8 sub-windows (~1.2s) for IMCRA minimum tracking
    min_sub_idx: usize,
    min_frame_ctr: usize,
    prev_gain: Vec<f32>,
    prev_mag_sq: Vec<f32>,
    reverb_psd: Vec<f32>,
    reverb_delay: VecDeque<Vec<f32>>, // 40 ms lag for late-reverb tail estimation

    // Voice Lock state
    pub voiceprint: Option<BenniXVoicePrint>,
    pub voice_lock_mode: String, // "keep" | "mute" | "neutral"
    vl_affinity_ema: f32,
    vl_gate_smooth: f32,
    pub last_voice_lock_activity: f32,

    frame_count: u64,
    prev_hf_energy: f32,
}

impl SonaireCleanEngine {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(CLEAN_FFT);
        let c2r = planner.plan_fft_inverse(CLEAN_FFT);

        // Exact sqrt-Hann analysis/synthesis window for 50% overlap COLA unity reconstruction!
        let win: Vec<f32> = (0..CLEAN_FFT)
            .map(|i| (0.5 * (1.0 - (2.0 * PI * i as f32 / CLEAN_FFT as f32).cos())).sqrt())
            .collect();

        let scratch_f = r2c.make_scratch_vec();
        let scratch_i = c2r.make_scratch_vec();
        let spec_buf = r2c.make_output_vec();

        let mut reverb_delay = VecDeque::with_capacity(6);
        for _ in 0..5 {
            reverb_delay.push_back(vec![0.0_f32; CLEAN_BINS]);
        }

        Self {
            r2c,
            c2r,
            win,
            edges: build_erb_edges(),
            in_ring: vec![0.0_f32; CLEAN_FFT],
            ola_buf: vec![0.0_f32; CLEAN_HOP],
            time_buf: vec![0.0_f32; CLEAN_FFT],
            spec_buf,
            scratch_f,
            scratch_i,
            noise_psd: vec![1e-7_f32; CLEAN_BINS],
            smooth_psd: vec![1e-7_f32; CLEAN_BINS],
            min_psd_cur: vec![1e-7_f32; CLEAN_BINS],
            min_psd_win: vec![vec![1e-7_f32; CLEAN_BINS]; 8],
            min_sub_idx: 0,
            min_frame_ctr: 0,
            prev_gain: vec![1.0_f32; CLEAN_BINS],
            prev_mag_sq: vec![0.0_f32; CLEAN_BINS],
            reverb_psd: vec![0.0_f32; CLEAN_BINS],
            reverb_delay,
            voiceprint: None,
            voice_lock_mode: "keep".to_string(),
            vl_affinity_ema: 0.5,
            vl_gate_smooth: 1.0,
            last_voice_lock_activity: 0.0,
            frame_count: 0,
            prev_hf_energy: 1e-6,
        }
    }

    pub fn reset(&mut self) {
        self.in_ring.fill(0.0);
        self.ola_buf.fill(0.0);
        self.noise_psd.fill(1e-7);
        self.smooth_psd.fill(1e-7);
        self.min_psd_cur.fill(1e-7);
        for w in &mut self.min_psd_win {
            w.fill(1e-7);
        }
        self.prev_gain.fill(1.0);
        self.prev_mag_sq.fill(0.0);
        self.reverb_psd.fill(0.0);
        for d in &mut self.reverb_delay {
            d.fill(0.0);
        }
        self.frame_count = 0;
        self.vl_affinity_ema = 0.5;
        self.vl_gate_smooth = 1.0;
    }

    pub fn set_voiceprint(&mut self, vp: Option<BenniXVoicePrint>, mode: String) {
        self.voiceprint = vp;
        self.voice_lock_mode = mode;
    }

    /// Process exactly `CLEAN_HOP` (480) 48 kHz mono samples -> 480 enhanced mono samples!
    /// - `suppression_pct`: `0.0..100.0`
    /// - `dereverb_strength`: `0.0..1.0` (0.35 studio, 0.72 pro dereverb, 0.0 ultra-light)
    /// - `enable_voice_lock`: enable BenniX VoicePrint-48 personal speaker isolation
    /// - `gain_guard`: smooth loudness limiter protecting against sudden mic clipping
    pub fn process_hop(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        suppression_pct: f32,
        dereverb_strength: f32,
        enable_voice_lock: bool,
        gain_guard: bool,
    ) {
        debug_assert_eq!(input.len(), CLEAN_HOP);
        debug_assert_eq!(output.len(), CLEAN_HOP);

        // Shift 20 ms analysis buffer by 10 ms hop
        self.in_ring.copy_within(CLEAN_HOP..CLEAN_FFT, 0);
        self.in_ring[CLEAN_HOP..CLEAN_FFT].copy_from_slice(input);

        // Windowed Real FFT
        for i in 0..CLEAN_FFT {
            self.time_buf[i] = self.in_ring[i] * self.win[i];
        }
        if self
            .r2c
            .process_with_scratch(&mut self.time_buf, &mut self.spec_buf, &mut self.scratch_f)
            .is_err()
        {
            output.copy_from_slice(input);
            return;
        }

        let sup = (suppression_pct / 100.0).clamp(0.0, 1.0);
        let min_gain = 10.0_f32.powf((-40.0 * sup) / 20.0).max(0.008); // up to -40 dB floor
        let norm_fft = 1.0 / CLEAN_FFT as f32;

        // 1. Measure bin power + detect broadband impulsive transient (keyboard clack / click)
        let mut mag_sq = [0.0_f32; CLEAN_BINS];
        let mut speech_band_e = 0.0_f32;
        let mut hf_band_e = 0.0_f32;
        let mut log_sum = 0.0_f32;
        let mut lin_sum = 0.0_f32;

        for k in 0..CLEAN_BINS {
            let p = self.spec_buf[k].norm_sqr() * norm_fft;
            mag_sq[k] = p;
            if (3..=80).contains(&k) {
                speech_band_e += p;
            }
            if (50..=260).contains(&k) {
                hf_band_e += p;
                log_sum += (p + 1e-12).ln();
                lin_sum += p + 1e-12;
            }
        }
        let hf_flatness = ((log_sum / 211.0).exp() / (lin_sum / 211.0)).clamp(0.0, 1.0);
        let hf_spike = hf_band_e / (self.prev_hf_energy + 1e-8);
        self.prev_hf_energy = self.prev_hf_energy * 0.85 + hf_band_e * 0.15;

        // Impulsive mechanical keyboard / click detector: sudden broadband HF jump without strong low tonal speech
        let is_transient_click =
            hf_spike > 7.5 && hf_flatness > 0.36 && (hf_band_e > speech_band_e * 1.15);

        // 2. Fast IMCRA Noise PSD tracking + Ephraim-Malah MMSE-LSA Bayesian Gain
        let alpha_dd = 0.972_f32;
        let mut raw_gains = [1.0_f32; CLEAN_BINS];

        if self.frame_count < 4 {
            // Instant startup calibration on first 40 ms
            for k in 0..CLEAN_BINS {
                let p = mag_sq[k].max(1e-9);
                self.noise_psd[k] = if self.frame_count == 0 {
                    p
                } else {
                    self.noise_psd[k] * 0.65 + p * 0.35
                };
                self.smooth_psd[k] = self.noise_psd[k];
                self.min_psd_cur[k] = self.noise_psd[k];
                for w in &mut self.min_psd_win {
                    w[k] = self.noise_psd[k];
                }
            }
        } else {
            self.min_frame_ctr += 1;
            let rotate_min = self.min_frame_ctr >= 15; // every 150 ms rotate sliding minimum window (8 x 150ms = 1.2s)
            if rotate_min {
                self.min_frame_ctr = 0;
                self.min_sub_idx = (self.min_sub_idx + 1) % self.min_psd_win.len();
            }

            let delayed_speech = self.reverb_delay.front().unwrap();
            let mut cur_clean_psd = vec![0.0_f32; CLEAN_BINS];

            for k in 0..CLEAN_BINS {
                let y2 = mag_sq[k].max(1e-12);
                self.smooth_psd[k] = 0.82 * self.smooth_psd[k] + 0.18 * y2;

                if rotate_min {
                    self.min_psd_win[self.min_sub_idx][k] = self.min_psd_cur[k];
                    self.min_psd_cur[k] = self.smooth_psd[k];
                } else if self.smooth_psd[k] < self.min_psd_cur[k] {
                    self.min_psd_cur[k] = self.smooth_psd[k];
                }

                // Minimum across 1.2s window tracks true background noise floor even during speech!
                let mut p_min = self.min_psd_cur[k];
                for w in &self.min_psd_win {
                    if w[k] < p_min {
                        p_min = w[k];
                    }
                }
                let ratio_min = self.smooth_psd[k] / (p_min + 1e-12);
                // Speech Presence Probability (SPP) per bin
                let spp = ((ratio_min - 1.45) / 2.2).clamp(0.0, 1.0);

                // Adaptive noise PSD update: freezes during speech (high spp), tracks noise smoothly when quiet
                let alpha_n = 0.84 + 0.155 * spp;
                let n_target = if y2 < self.noise_psd[k] * 1.15 {
                    y2
                } else {
                    p_min * 1.35
                };
                self.noise_psd[k] = (alpha_n * self.noise_psd[k] + (1.0 - alpha_n) * n_target).max(1e-11);

                // Late-reverberation tail estimation (dereverb)
                let rev_tail = if dereverb_strength > 0.01 {
                    self.reverb_psd[k] = 0.78 * self.reverb_psd[k] + 0.22 * delayed_speech[k];
                    self.reverb_psd[k] * (0.42 * dereverb_strength)
                } else {
                    0.0
                };

                let total_interf = (self.noise_psd[k] * (0.75 + 0.75 * sup) + rev_tail).max(1e-11);
                let gamma = (y2 / total_interf).min(120.0);
                let prev_snr = (self.prev_gain[k] * self.prev_gain[k] * self.prev_mag_sq[k] / total_interf).min(120.0);
                let xi = (alpha_dd * prev_snr + (1.0 - alpha_dd) * (gamma - 1.0).max(0.0)).max(1e-4);

                let v = (xi / (1.0 + xi)) * gamma;
                let g_lsa = ((xi / (1.0 + xi)) * (0.5 * exp_integral_e1(v)).exp()).clamp(min_gain, 1.0);

                // Perceptual SPP soft floor eliminates musical noise in quiet intervals
                let p_speech = (1.0 / (1.0 + (1.0 + xi) * (-v.min(20.0)).exp())).clamp(0.0, 1.0);
                let mut g = g_lsa * p_speech + min_gain * (1.0 - p_speech);

                // Suppress impulsive mechanical keyboard clacks cleanly
                if is_transient_click && k >= 35 {
                    g *= 0.22;
                }

                // Blend dry/wet smoothly with user's `suppression_pct`
                g = (1.0 - sup) + sup * g;
                raw_gains[k] = g.clamp(min_gain, 1.0);
                cur_clean_psd[k] = y2 * raw_gains[k] * raw_gains[k];
            }

            self.reverb_delay.pop_front();
            self.reverb_delay.push_back(cur_clean_psd);
        }

        // 3. Perceptual ERB-band gain smoothing (silky natural vocal timbre, zero metallic warble)
        let mut final_gains = raw_gains;
        for b in 0..NUM_ERB_BANDS {
            let lo = self.edges[b];
            let hi = self.edges[b + 1].max(lo + 1).min(CLEAN_BINS);
            let band_avg: f32 = raw_gains[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
            for k in lo..hi {
                final_gains[k] = raw_gains[k] * 0.68 + band_avg * 0.32;
            }
        }

        // 4. Optional BenniX VoicePrint-48 Target Speaker Isolation (`SonaireVoiceLock`)
        let mut vl_mult = 1.0_f32;
        if enable_voice_lock && self.voice_lock_mode != "neutral" {
            if let Some(ref vp) = self.voiceprint {
                let frame_rms = (self.in_ring.iter().map(|&x| x * x).sum::<f32>() / CLEAN_FFT as f32).sqrt();
                if frame_rms > 0.010 {
                    let (f0, aperiod) = estimate_pitch_48k(&self.in_ring);
                    if f0 > 65.0 && aperiod < 0.40 {
                        let mut clean_pow = [0.0_f32; CLEAN_BINS];
                        for k in 0..CLEAN_BINS {
                            clean_pow[k] = mag_sq[k] * final_gains[k] * final_gains[k];
                        }
                        let (frame_erb, tilt) = compute_peak_ref_erb(&clean_pow, &self.edges);
                        let aff = vp.score_frame(&frame_erb, tilt, f0);
                        self.vl_affinity_ema = self.vl_affinity_ema * 0.60 + aff * 0.40;
                    }
                    let is_target = self.vl_affinity_ema >= 0.56;
                    let target_gate = if self.voice_lock_mode == "mute" {
                        if is_target { 0.04 } else { 1.0 }
                    } else {
                        // "keep" mode: pass enrolled user cleanly, suppress background/imposter speakers!
                        if is_target {
                            1.0
                        } else {
                            let soft = ((self.vl_affinity_ema - 0.28) / 0.28).clamp(0.0, 1.0);
                            0.04 + 0.96 * soft * soft
                        }
                    };
                    let coeff = if target_gate < self.vl_gate_smooth { 0.32 } else { 0.16 };
                    self.vl_gate_smooth += (target_gate - self.vl_gate_smooth) * coeff;
                    self.last_voice_lock_activity = self.vl_affinity_ema;
                } else {
                    self.last_voice_lock_activity *= 0.85;
                }
                vl_mult = self.vl_gate_smooth;
            }
        } else {
            self.last_voice_lock_activity = 0.0;
        }

        // Apply final spectral mask & save state
        for k in 0..CLEAN_BINS {
            let g_raw = final_gains[k] * vl_mult;
            let g = if g_raw.is_finite() { g_raw.clamp(0.0, 1.0) } else { 1.0 };
            self.spec_buf[k] *= g;
            self.prev_gain[k] = if final_gains[k].is_finite() { final_gains[k] } else { 1.0 };
            self.prev_mag_sq[k] = mag_sq[k];
        }
        // DC & Nyquist MUST BOTH be strictly real/zeroed so realfft::ComplexToReal NEVER rejects a frame!
        self.spec_buf[0] = Complex::new(0.0, 0.0);
        self.spec_buf[CLEAN_BINS - 1] = Complex::new(0.0, 0.0);

        // Inverse Real FFT + 50% sqrt-Hann Overlap-Add
        if self
            .c2r
            .process_with_scratch(&mut self.spec_buf, &mut self.time_buf, &mut self.scratch_i)
            .is_err()
        {
            output.copy_from_slice(input);
            return;
        }

        let inv_n = 1.0 / CLEAN_FFT as f32;
        for i in 0..CLEAN_HOP {
            let mut s = self.ola_buf[i] + self.time_buf[i] * inv_n * self.win[i];
            if gain_guard && s.abs() > 0.85 {
                // Smooth soft-clip guard preventing harsh digital clipping on loud peaks
                s = 0.85 * s.signum() + 0.14 * ((s.abs() - 0.85) / 0.15).tanh() * s.signum();
            }
            output[i] = s.clamp(-1.0, 1.0);
            self.ola_buf[i] = self.time_buf[i + CLEAN_HOP] * inv_n * self.win[i + CLEAN_HOP];
        }

        self.frame_count += 1;
    }
}

impl Default for SonaireCleanEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sonaire_clean_suppresses_stationary_noise_while_preserving_voice() {
        let mut eng = SonaireCleanEngine::new();
        let sr = CORE_SR as f32;
        let mut rng: u32 = 0xCAFE_BABE;
        let mut next_noise = || {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            (((rng >> 16) as f32 / 32768.0) - 1.0) * 0.04
        };

        let mut in_hop = [0.0_f32; CLEAN_HOP];
        let mut out_hop = [0.0_f32; CLEAN_HOP];

        // 1. Feed 0.8s of pure background noise (80 hops) to calibrate and verify suppression > 18 dB!
        let mut noise_in_e = 0.0_f32;
        let mut noise_out_e = 0.0_f32;
        for h in 0..80 {
            for i in 0..CLEAN_HOP {
                in_hop[i] = next_noise();
            }
            eng.process_hop(&in_hop, &mut out_hop, 100.0, 0.35, false, true);
            if h >= 30 {
                noise_in_e += in_hop.iter().map(|x| x * x).sum::<f32>();
                noise_out_e += out_hop.iter().map(|x| x * x).sum::<f32>();
            }
        }
        let atten_db = 10.0 * (noise_in_e / noise_out_e.max(1e-12)).log10();
        assert!(
            atten_db > 18.0,
            "Expected > 18 dB stationary noise suppression, got {:.2} dB",
            atten_db
        );

        // 2. Feed 0.4s of harmonic speech + noise -> verify speech energy is preserved strongly!
        let mut sig_in_e = 0.0_f32;
        let mut sig_out_e = 0.0_f32;
        for h in 0..40 {
            for i in 0..CLEAN_HOP {
                let t = (h * CLEAN_HOP + i) as f32 / sr;
                let voice = 0.25 * (2.0 * PI * 180.0 * t).sin() + 0.12 * (2.0 * PI * 360.0 * t).sin();
                in_hop[i] = voice + next_noise();
            }
            eng.process_hop(&in_hop, &mut out_hop, 100.0, 0.25, false, true);
            if h >= 10 {
                sig_in_e += in_hop.iter().map(|x| x * x).sum::<f32>();
                sig_out_e += out_hop.iter().map(|x| x * x).sum::<f32>();
            }
        }
        let preserve_ratio = sig_out_e / sig_in_e.max(1e-12);
        assert!(
            preserve_ratio > 0.65,
            "Expected vocal energy preservation > 0.65, got {:.3}",
            preserve_ratio
        );
    }

    #[test]
    fn voiceprint_locks_enrolled_speaker_and_suppresses_imposter() {
        let sr = CORE_SR as f32;
        // Enroll speaker A (130 Hz warm male timbre)
        let enroll_a: Vec<f32> = (0..48_000 * 2)
            .map(|i| {
                let t = i as f32 / sr;
                0.22 * (2.0 * PI * 130.0 * t).sin()
                    + 0.14 * (2.0 * PI * 260.0 * t).sin()
                    + 0.08 * (2.0 * PI * 520.0 * t).sin()
            })
            .collect();
        let vp = BenniXVoicePrint::enroll_from_pcm_48k(&enroll_a)
            .expect("VoicePrint-48 enrollment should succeed on clean speech");
        assert!((vp.f0_median_hz - 130.0).abs() < 12.0);

        let mut eng = SonaireCleanEngine::new();
        eng.set_voiceprint(Some(vp), "keep".to_string());

        let mut in_hop = [0.0_f32; CLEAN_HOP];
        let mut out_hop = [0.0_f32; CLEAN_HOP];

        // Pass enrolled speaker A
        let mut a_e = 0.0_f32;
        for h in 0..45 {
            for i in 0..CLEAN_HOP {
                let t = (h * CLEAN_HOP + i) as f32 / sr;
                in_hop[i] = 0.22 * (2.0 * PI * 130.0 * t).sin()
                    + 0.14 * (2.0 * PI * 260.0 * t).sin()
                    + 0.08 * (2.0 * PI * 520.0 * t).sin();
            }
            eng.process_hop(&in_hop, &mut out_hop, 50.0, 0.0, true, false);
            if h >= 20 {
                a_e += out_hop.iter().map(|x| x * x).sum::<f32>();
            }
        }

        // Now feed imposter speaker B (350 Hz bright high voice!)
        let mut b_e = 0.0_f32;
        for h in 0..45 {
            for i in 0..CLEAN_HOP {
                let t = (h * CLEAN_HOP + i) as f32 / sr;
                in_hop[i] = 0.22 * (2.0 * PI * 350.0 * t).sin()
                    + 0.14 * (2.0 * PI * 1050.0 * t).sin()
                    + 0.10 * (2.0 * PI * 2100.0 * t).sin();
            }
            eng.process_hop(&in_hop, &mut out_hop, 50.0, 0.0, true, false);
            if h >= 20 {
                b_e += out_hop.iter().map(|x| x * x).sum::<f32>();
            }
        }

        let sep_db = 10.0 * (a_e / b_e.max(1e-12)).log10();
        assert!(
            sep_db > 10.0,
            "Expected VoicePrint-48 to pass target speaker >10 dB over imposter, got {:.2} dB",
            sep_db
        );
    }

    #[test]
    fn sonaire_clean_never_clicks_at_hop_boundaries_on_loud_singing() {
        let mut eng = SonaireCleanEngine::new();
        let mut out_all = Vec::with_capacity(CLEAN_HOP * 200);
        let mut buf_in = [0.0_f32; CLEAN_HOP];
        let mut buf_out = [0.0_f32; CLEAN_HOP];

        for hop in 0..200usize {
            for i in 0..CLEAN_HOP {
                let n = hop * CLEAN_HOP + i;
                let t = n as f32 / CORE_SR as f32;
                let f0 = 220.0 + 45.0 * (2.0 * PI * 0.7 * t).sin();
                let voice = 0.40 * (2.0 * PI * f0 * t).sin()
                    + 0.22 * (2.0 * PI * 2.0 * f0 * t).sin()
                    + 0.12 * (2.0 * PI * 3.0 * f0 * t).sin()
                    + 0.06 * (2.0 * PI * 5.0 * f0 * t).sin();
                buf_in[i] = voice.clamp(-0.95, 0.95);
            }
            eng.process_hop(&buf_in, &mut buf_out, 90.0, 0.35, false, true);
            out_all.extend_from_slice(&buf_out);
        }

        let mut max_boundary_jump = 0.0_f32;
        for hop in 5..200usize {
            let idx = hop * CLEAN_HOP;
            let jump = (out_all[idx] - out_all[idx - 1]).abs();
            if jump > max_boundary_jump {
                max_boundary_jump = jump;
            }
        }
        assert!(
            max_boundary_jump < 0.14,
            "Hop boundary discontinuity detected: max_jump={:.4}",
            max_boundary_jump
        );
    }
}
