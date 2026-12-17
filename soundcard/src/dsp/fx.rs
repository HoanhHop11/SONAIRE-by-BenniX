//! Studio Karaoke FX Rack:
//! - True Stereo Studio Reverb (Pre-Delay + 8-Comb + 4-Allpass Freeverb/FDN with HPF/Damping)
//! - Stereo Ping-Pong / KTV Vocal Echo Delay with analog low-pass feedback filtering
//! - Real-Time Dual-Grain Overlap-Add Pitch/Key Shifter (Vocal FX & Karaoke Key Transpose ±6 st)

use std::f32::consts::PI;

use super::biquad::{Biquad, FilterKind};

#[derive(Debug, Clone)]
struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline(always)]
    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buf[self.idx];
        let fs = out * damp2 + self.filter_store * damp1;
        self.filter_store = if fs.abs() < 1e-24 { 0.0 } else { fs };
        let next = input + self.filter_store * feedback;
        self.buf[self.idx] = if next.abs() < 1e-24 { 0.0 } else { next };
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

#[derive(Debug, Clone)]
struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0.0; size.max(1)],
            idx: 0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline(always)]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let out = -input + bufout;
        let next = input + bufout * 0.5;
        self.buf[self.idx] = if next.abs() < 1e-24 { 0.0 } else { next };
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

/// Lush Stereo Studio Reverb tuned for singing karaoke (Hall / KTV / Bolero / Studio).
#[derive(Debug, Clone)]
pub struct StudioReverb {
    sr: f32,
    predelay_buf: Vec<f32>,
    predelay_idx: usize,
    in_hpf: Biquad,
    in_lpf: Biquad,
    combs_l: Vec<CombFilter>,
    combs_r: Vec<CombFilter>,
    allpass_l: Vec<AllpassFilter>,
    allpass_r: Vec<AllpassFilter>,
}

impl StudioReverb {
    pub fn new(sr: f32) -> Self {
        let scale = sr / 44100.0;
        let comb_tunings = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        let allpass_tunings = [556, 441, 341, 225];
        let stereo_spread = 23;

        let combs_l = comb_tunings
            .iter()
            .map(|&t| CombFilter::new((t as f32 * scale) as usize))
            .collect();
        let combs_r = comb_tunings
            .iter()
            .map(|&t| CombFilter::new(((t + stereo_spread) as f32 * scale) as usize))
            .collect();
        let allpass_l = allpass_tunings
            .iter()
            .map(|&t| AllpassFilter::new((t as f32 * scale) as usize))
            .collect();
        let allpass_r = allpass_tunings
            .iter()
            .map(|&t| AllpassFilter::new(((t + stereo_spread) as f32 * scale) as usize))
            .collect();

        // Keep reverb tail clean & airy (cut muddy lows < 220 Hz and harsh fizz > 8.5 kHz)
        let mut in_hpf = Biquad::bypass();
        in_hpf.configure(FilterKind::HighPass, sr, 220.0, 0.707, 0.0);
        let mut in_lpf = Biquad::bypass();
        in_lpf.configure(FilterKind::LowPass, sr, 8500.0, 0.707, 0.0);

        let max_predelay = (sr * 0.15) as usize; // up to 150 ms
        Self {
            sr,
            predelay_buf: vec![0.0; max_predelay.max(64)],
            predelay_idx: 0,
            in_hpf,
            in_lpf,
            combs_l,
            combs_r,
            allpass_l,
            allpass_r,
        }
    }

    pub fn reset(&mut self) {
        self.predelay_buf.fill(0.0);
        self.predelay_idx = 0;
        self.in_hpf.reset();
        self.in_lpf.reset();
        for c in &mut self.combs_l {
            c.reset();
        }
        for c in &mut self.combs_r {
            c.reset();
        }
        for a in &mut self.allpass_l {
            a.reset();
        }
        for a in &mut self.allpass_r {
            a.reset();
        }
    }

    /// Returns stereo reverb wet tail `(wet_l, wet_r)` to be mixed with dry vocal.
    #[inline(always)]
    pub fn process_wet(
        &mut self,
        mono_in: f32,
        room_size: f32,
        damping: f32,
        predelay_ms: f32,
        width: f32,
    ) -> (f32, f32) {
        let filtered = self.in_lpf.process(self.in_hpf.process(mono_in)) * 0.028;

        // Pre-delay separates singing consonants cleanly from the lush reverb bloom
        let pd_len = self.predelay_buf.len();
        let pd_samples = ((predelay_ms.clamp(0.0, 140.0) * 0.001 * self.sr) as usize).min(pd_len - 1);
        let read_idx = (self.predelay_idx + pd_len - pd_samples) % pd_len;
        let delayed = self.predelay_buf[read_idx];
        self.predelay_buf[self.predelay_idx] = filtered;
        self.predelay_idx = (self.predelay_idx + 1) % pd_len;

        let feedback = (0.72 + room_size.clamp(0.0, 1.0) * 0.255).min(0.975);
        let damp1 = damping.clamp(0.05, 0.92) * 0.45;
        let damp2 = 1.0 - damp1;

        let mut out_l = 0.0_f32;
        let mut out_r = 0.0_f32;
        for c in &mut self.combs_l {
            out_l += c.process(delayed, feedback, damp1, damp2);
        }
        for c in &mut self.combs_r {
            out_r += c.process(delayed, feedback, damp1, damp2);
        }
        for a in &mut self.allpass_l {
            out_l = a.process(out_l);
        }
        for a in &mut self.allpass_r {
            out_r = a.process(out_r);
        }

        let w = width.clamp(0.0, 1.0);
        let wet1 = 0.5 * (1.0 + w);
        let wet2 = 0.5 * (1.0 - w);
        (out_l * wet1 + out_r * wet2, out_r * wet1 + out_l * wet2)
    }
}

/// Stereo Ping-Pong / KTV Echo Delay with warm analog feedback filtering.
#[derive(Debug, Clone)]
pub struct PingPongEcho {
    sr: f32,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    idx: usize,
    fb_hpf_l: Biquad,
    fb_lpf_l: Biquad,
    fb_hpf_r: Biquad,
    fb_lpf_r: Biquad,
}

impl PingPongEcho {
    pub fn new(sr: f32) -> Self {
        let max_len = (sr * 1.0) as usize; // up to 1000 ms
        let mut fb_hpf_l = Biquad::bypass();
        let mut fb_hpf_r = Biquad::bypass();
        let mut fb_lpf_l = Biquad::bypass();
        let mut fb_lpf_r = Biquad::bypass();
        fb_hpf_l.configure(FilterKind::HighPass, sr, 260.0, 0.707, 0.0);
        fb_hpf_r.configure(FilterKind::HighPass, sr, 260.0, 0.707, 0.0);
        fb_lpf_l.configure(FilterKind::LowPass, sr, 4200.0, 0.707, 0.0);
        fb_lpf_r.configure(FilterKind::LowPass, sr, 4200.0, 0.707, 0.0);

        Self {
            sr,
            buf_l: vec![0.0; max_len.max(256)],
            buf_r: vec![0.0; max_len.max(256)],
            idx: 0,
            fb_hpf_l,
            fb_lpf_l,
            fb_hpf_r,
            fb_lpf_r,
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.idx = 0;
        self.fb_hpf_l.reset();
        self.fb_lpf_l.reset();
        self.fb_hpf_r.reset();
        self.fb_lpf_r.reset();
    }

    /// Returns stereo echo wet `(echo_l, echo_r)`.
    #[inline(always)]
    pub fn process_wet(
        &mut self,
        mono_in: f32,
        time_ms: f32,
        feedback: f32,
        ping_pong: bool,
    ) -> (f32, f32) {
        let len = self.buf_l.len();
        let delay_samples = ((time_ms.clamp(40.0, 850.0) * 0.001 * self.sr) as usize).min(len - 1);
        let r_delay = if ping_pong {
            (delay_samples * 3 / 4).max(1)
        } else {
            delay_samples
        };
        let rd_l = (self.idx + len - delay_samples) % len;
        let rd_r = (self.idx + len - r_delay) % len;
        let dl = self.buf_l[rd_l];
        let dr = self.buf_r[rd_r];

        let fb = feedback.clamp(0.0, 0.78);
        let fl = self.fb_lpf_l.process(self.fb_hpf_l.process(dl));
        let fr = self.fb_lpf_r.process(self.fb_hpf_r.process(dr));

        let (next_l, next_r) = if ping_pong {
            (mono_in + fr * fb, fl * fb)
        } else {
            (mono_in + fl * fb, mono_in + fr * fb)
        };
        self.buf_l[self.idx] = if next_l.abs() < 1e-24 { 0.0 } else { next_l };
        self.buf_r[self.idx] = if next_r.abs() < 1e-24 { 0.0 } else { next_r };
        self.idx = (self.idx + 1) % len;
        (dl, dr)
    }
}

/// Real-time dual-grain Hann-windowed pitch/key shifter (low-latency, zero-alloc).
/// Supports ±12 semitones for vocal pitch effects or ±6 semitones for karaoke beat transpose.
#[derive(Debug, Clone)]
pub struct PitchShifter {
    buf: Vec<f32>,
    write_idx: usize,
    phase: f32,
    window_len: usize,
}

impl PitchShifter {
    pub fn new(sr: f32) -> Self {
        // ~42 ms grain window balances smooth singing/music timbre with low latency
        let window_len = ((sr * 0.042) as usize).max(512);
        let buf_len = window_len * 4;
        Self {
            buf: vec![0.0; buf_len],
            write_idx: 0,
            phase: 0.0,
            window_len,
        }
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write_idx = 0;
        self.phase = 0.0;
    }

    #[inline(always)]
    fn read_frac(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let pos = (self.write_idx as f32 + len as f32 - delay) % (len as f32);
        let i0 = pos.floor() as usize % len;
        let i1 = (i0 + 1) % len;
        let frac = pos - pos.floor();
        self.buf[i0] * (1.0 - frac) + self.buf[i1] * frac
    }

    #[inline(always)]
    pub fn process(&mut self, x: f32, semitones: f32) -> f32 {
        let len = self.buf.len();
        self.buf[self.write_idx] = x;
        self.write_idx = (self.write_idx + 1) % len;

        if semitones.abs() < 0.01 {
            return x;
        }

        let ratio = 2.0_f32.powf(semitones.clamp(-12.0, 12.0) / 12.0);
        let w = self.window_len as f32;
        let delta = (1.0 - ratio) / w;

        self.phase = (self.phase + delta).rem_euclid(1.0);
        let phase2 = (self.phase + 0.5).rem_euclid(1.0);

        let d1 = 2.0 + self.phase * w;
        let d2 = 2.0 + phase2 * w;
        let g1 = 0.5 - 0.5 * (2.0 * PI * self.phase).cos();
        let g2 = 0.5 - 0.5 * (2.0 * PI * phase2).cos();

        self.read_frac(d1) * g1 + self.read_frac(d2) * g2
    }
}
