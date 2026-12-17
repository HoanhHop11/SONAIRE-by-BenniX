//! Phase-continuous Kaiser-windowed FIR Streaming Resampler
//! High-precision Kaiser-windowed sinc filter (beta = 5.0, 10*width half-length)
//! for arbitrary audio hardware and karaoke file sample-rate conversion to 48 kHz.

use std::f64::consts::PI;

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

/// Modified Bessel function of the first kind I0(x) for Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0_f64;
    let mut term = 1.0_f64;
    let half_x = x * 0.5;
    for k in 1..25 {
        term *= (half_x / k as f64).powi(2);
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

pub struct StreamingResampler {
    up: usize,
    down: usize,
    half: isize,
    radius: isize,
    kernel: Vec<f32>,
    total: usize,
    sent: usize,
    start: usize,
    buffer: Vec<f32>,
}

impl StreamingResampler {
    pub fn new(source_rate: u32, target_rate: u32) -> Self {
        let src = source_rate.max(1) as usize;
        let dst = target_rate.max(1) as usize;
        let g = gcd(src, dst);
        let up = dst / g;
        let down = src / g;

        let mut half = 0_isize;
        let mut radius = 0_isize;
        let mut kernel = Vec::new();

        if up != down {
            let width = up.max(down);
            half = (10 * width) as isize;
            radius = (half + up as isize - 1) / up as isize;
            let len = (2 * half + 1) as usize;
            let beta = 5.0_f64;
            let inv_i0 = 1.0 / bessel_i0(beta);
            let mut k64 = Vec::with_capacity(len);
            let mut ksum = 0.0_f64;
            let m = (len - 1) as f64;
            for n in 0..len {
                let idx = n as isize - half;
                let t = idx as f64 / width as f64;
                let sinc = if idx == 0 {
                    1.0
                } else {
                    let pt = PI * t;
                    pt.sin() / pt
                };
                let ratio = (2.0 * n as f64 / m) - 1.0;
                let win = bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) * inv_i0;
                let v = sinc * win;
                ksum += v;
                k64.push(v);
            }
            let scale = up as f64 / ksum;
            kernel = k64.into_iter().map(|v| (v * scale) as f32).collect();
        }

        Self {
            up,
            down,
            half,
            radius,
            kernel,
            total: 0,
            sent: 0,
            start: 0,
            buffer: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.total = 0;
        self.sent = 0;
        self.start = 0;
        self.buffer.clear();
    }

    pub fn push(&mut self, samples: &[f32], is_final: bool) -> Vec<f32> {
        if self.up == self.down {
            return samples.to_vec();
        }
        self.total += samples.len();
        self.buffer.extend_from_slice(samples);

        let end = if is_final {
            self.total
        } else {
            self.total.saturating_sub(self.radius as usize)
        };
        let stop = (end * self.up + self.down - 1) / self.down;
        if stop <= self.sent {
            return Vec::new();
        }

        let out_len = stop - self.sent;
        let mut out = vec![0.0_f32; out_len];
        let x_len = self.buffer.len() as isize;
        let k_len = self.kernel.len() as isize;
        let start_i = self.start as isize;
        let up_i = self.up as isize;

        for (idx_out, k_idx) in (self.sent..stop).enumerate() {
            let tick = k_idx * self.down;
            let center = (tick / self.up) as isize;
            let phase = (tick % self.up) as isize;
            let mut acc = 0.0_f32;
            for off in -self.radius..=self.radius {
                let i = center - start_i + off;
                let j = self.half + phase - off * up_i;
                if i >= 0 && i < x_len && j >= 0 && j < k_len {
                    acc += self.buffer[i as usize] * self.kernel[j as usize];
                }
            }
            out[idx_out] = acc;
        }

        self.sent = stop;
        if is_final {
            self.buffer.clear();
            self.start = 0;
        } else {
            let keep = ((stop * self.down) / self.up).saturating_sub(self.radius as usize);
            if keep > self.start {
                let drop_n = (keep - self.start).min(self.buffer.len());
                self.buffer.drain(..drop_n);
                self.start = keep;
            }
        }
        out
    }
}

/// Ultra-low-latency 3:1 integer decimation/interpolation for real-time 48k <-> 16k streaming
/// with 19-tap Kaiser FIR (only 0.19 ms latency instead of 10-tap*3 buffer hold!).
pub struct Fast48k16k {
    dec_hist: [f32; 31],
    int_hist: [f32; 11],
    dec_kernel: [f32; 31],
    int_kernel: [f32; 31],
}

impl Fast48k16k {
    pub fn new() -> Self {
        let mut dec_kernel = [0.0_f32; 31];
        let mut int_kernel = [0.0_f32; 31];
        let half = 15_isize;
        let beta = 5.5_f64;
        let inv_i0 = 1.0 / bessel_i0(beta);
        let mut sum = 0.0_f64;
        for n in 0..31 {
            let idx = n as isize - half;
            let t = idx as f64 / 3.0;
            let sinc = if idx == 0 { 1.0 } else { (PI * t).sin() / (PI * t) };
            let r = (2.0 * n as f64 / 30.0) - 1.0;
            let w = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) * inv_i0;
            let v = sinc * w;
            dec_kernel[n] = v as f32;
            sum += v;
        }
        for n in 0..31 {
            dec_kernel[n] /= sum as f32;
            int_kernel[n] = dec_kernel[n] * 3.0;
        }
        Self {
            dec_hist: [0.0; 31],
            int_hist: [0.0; 11],
            dec_kernel,
            int_kernel,
        }
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.dec_hist.fill(0.0);
        self.int_hist.fill(0.0);
    }

    /// 480 samples @ 48 kHz -> 160 samples @ 16 kHz (zero allocation!)
    pub fn downsample_480_to_160(&mut self, in48: &[f32; 480], out16: &mut [f32; 160]) {
        for k in 0..160 {
            for s in 0..3 {
                self.dec_hist.copy_within(1..31, 0);
                self.dec_hist[30] = in48[k * 3 + s];
            }
            let mut acc = 0.0_f32;
            for i in 0..31 {
                acc += self.dec_hist[i] * self.dec_kernel[i];
            }
            out16[k] = acc;
        }
    }

    /// 160 samples @ 16 kHz -> 480 samples @ 48 kHz (zero allocation!)
    pub fn upsample_160_to_480(&mut self, in16: &[f32; 160], out48: &mut [f32; 480]) {
        // Polyphase 3x upsampling using 31-tap prototype filter (phases 0, 1, 2)
        for k in 0..160 {
            self.int_hist.copy_within(1..11, 0);
            self.int_hist[10] = in16[k];
            for phase in 0..3 {
                let mut acc = 0.0_f32;
                let mut tap = phase;
                let mut h_idx = 10_isize;
                while tap < 31 && h_idx >= 0 {
                    acc += self.int_hist[h_idx as usize] * self.int_kernel[tap];
                    tap += 3;
                    h_idx -= 1;
                }
                out48[k * 3 + phase] = acc;
            }
        }
    }
}
