//! PCM views and resampling helpers.

use rayon::prelude::*;

/// A read-only view of decoded PCM (interleaved `f32`), as mapped from the
/// `pcm` cache.
///
/// `lead_samples` is the number of samples (at `rate`) that the decoder
/// dropped at the head of the stream: decoded sample `k` is stream sample
/// `k + lead_samples` (see [`crate::TimeBase`]). It can be fractional for
/// a resampled decode (1024 native samples at 48 kHz → 170.67 at 8 kHz).
#[derive(Debug, Clone, Copy)]
pub struct Signal<'a> {
    pub data: &'a [f32],
    pub channels: usize,
    pub rate: u32,
    pub lead_samples: f64,
}

impl<'a> Signal<'a> {
    pub fn mono(data: &'a [f32], rate: u32) -> Self {
        Self {
            data,
            channels: 1,
            rate,
            lead_samples: 0.0,
        }
    }

    pub fn with_lead(mut self, lead_samples: f64) -> Self {
        self.lead_samples = lead_samples;
        self
    }

    /// Frames (samples per channel).
    pub fn frames(&self) -> usize {
        self.data.len() / self.channels.max(1)
    }

    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.rate as f64
    }

    /// Lead in seconds.
    pub fn lead_secs(&self) -> f64 {
        self.lead_samples / self.rate as f64
    }

    /// Mono sample `i` (channel average), 0 outside the signal.
    #[inline]
    pub fn at(&self, i: i64) -> f32 {
        if i < 0 || i as usize >= self.frames() {
            return 0.0;
        }
        let c = self.channels.max(1);
        let base = i as usize * c;
        if c == 1 {
            self.data[base]
        } else {
            self.data[base..base + c].iter().sum::<f32>() / c as f32
        }
    }

    /// Mono samples `[start, start + n)` with zeros outside the signal.
    pub fn mono_range(&self, start: i64, n: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; n];
        let frames = self.frames() as i64;
        let lo = start.max(0);
        let hi = (start + n as i64).min(frames);
        if lo >= hi {
            return out;
        }
        let c = self.channels.max(1);
        if c == 1 {
            out[(lo - start) as usize..(hi - start) as usize]
                .copy_from_slice(&self.data[lo as usize..hi as usize]);
        } else {
            for i in lo..hi {
                out[(i - start) as usize] = self.at(i);
            }
        }
        out
    }

    /// Mono samples at fractional positions `start + k`, `k < n`
    /// (windowed-sinc interpolation; integral `start` is a plain copy).
    pub fn interp_range(&self, start: f64, n: usize) -> Vec<f32> {
        let i0 = start.floor();
        let frac = start - i0;
        if frac.abs() < 1e-9 {
            return self.mono_range(i0 as i64, n);
        }
        let src0 = i0 as i64 - KERNEL_HALF as i64 - 2;
        let src = self.mono_range(src0, n + 2 * KERNEL_HALF + 6);
        let k = Kernel::new(1.0);
        (0..n)
            .map(|m| k.interp(&src, (i0 as i64 - src0) as f64 + m as f64 + frac))
            .collect()
    }

    /// Mono samples of the signal played at `speed` (time `u = speed·t`),
    /// `[start, start + n)` in the scaled sample domain. `speed == 1`
    /// is a plain copy.
    pub fn scaled_range(&self, speed: f64, start: i64, n: usize) -> Vec<f32> {
        if speed == 1.0 {
            return self.mono_range(start, n);
        }
        let step = 1.0 / speed;
        let k = Kernel::new(step).tabulated();
        let reach = k.half as i64 + 2;
        let src0 = (start as f64 * step).floor() as i64 - reach;
        let src_n = (n as f64 * step).ceil() as usize + 2 * reach as usize + 4;
        let src = self.mono_range(src0, src_n);
        (0..n)
            .map(|m| {
                let pos = (start + m as i64) as f64 * step - src0 as f64;
                k.interp(&src, pos)
            })
            .collect()
    }
}

impl Signal<'_> {
    /// Granular (overlap-add) time scaling, **for analysis only**:
    /// samples `[start, start + n)` of the scaled domain `u = speed·t`,
    /// built from Hann grains of `grain` samples at hop `grain/2`, each
    /// copied *unresampled* from source time `u/speed`. The local waveform
    /// (and so the pitch) is kept, which lets a tempo-changed
    /// (pitch-preserved) dub correlate with its reference; resampling it
    /// would move its pitch. It is a crude stretch with phase jumps
    /// between grains, never used for output.
    pub fn grain_range(&self, speed: f64, start: i64, n: usize, grain: usize) -> Vec<f32> {
        let mut out = vec![0f32; n];
        if n == 0 || grain < 4 {
            return out;
        }
        let g = grain as i64;
        let hop = g / 2;
        let k_lo = (start - g).div_euclid(hop);
        let k_hi = (start + n as i64 + g).div_euclid(hop);
        let src_lo = ((k_lo * hop) as f64 / speed).floor() as i64 - g;
        let src_hi = ((k_hi * hop) as f64 / speed).ceil() as i64 + g;
        let src = self.mono_range(src_lo, (src_hi - src_lo) as usize);
        let w: Vec<f32> = (0..grain)
            .map(|j| {
                let x = (std::f64::consts::PI * j as f64 / grain as f64).sin();
                (x * x) as f32
            })
            .collect();
        for k in k_lo..=k_hi {
            let cu = k * hop;
            let cs = (cu as f64 / speed).round() as i64;
            for (j, &wj) in w.iter().enumerate() {
                let p = cu - hop + j as i64;
                if p < start || p >= start + n as i64 {
                    continue;
                }
                let si = cs - hop + j as i64 - src_lo;
                if si >= 0 && (si as usize) < src.len() {
                    out[(p - start) as usize] += wj * src[si as usize];
                }
            }
        }
        out
    }
}

const KERNEL_HALF: usize = 16;

/// Windowed-sinc (Blackman) interpolator. `step` is the input-sample
/// advance per output sample; above 1 the cutoff is lowered to avoid
/// aliasing.
struct Kernel {
    cutoff: f64,
    half: usize,
    /// Optional table of the kernel at `TABLE_PHASES` points per input
    /// sample (linearly interpolated): ~30× faster than evaluating the
    /// window and sinc per tap, accurate to ~1e-7. Used for resampling
    /// at a speed ≠ 1 (the variable-speed scan and probes).
    table: Option<Vec<f32>>,
}

const TABLE_PHASES: usize = 1024;

impl Kernel {
    fn new(step: f64) -> Self {
        let cutoff = if step > 1.0 { 1.0 / step } else { 1.0 };
        let half = (KERNEL_HALF as f64 / cutoff).ceil() as usize;
        Self {
            cutoff,
            half,
            table: None,
        }
    }

    fn tabulated(mut self) -> Self {
        let h = self.half as f64;
        let n = 2 * self.half * TABLE_PHASES + 2;
        self.table = Some(
            (0..n)
                .map(|i| {
                    let x = i as f64 / TABLE_PHASES as f64 - h;
                    (blackman(x / h) * sinc(x * self.cutoff) * self.cutoff) as f32
                })
                .collect(),
        );
        self
    }

    #[inline]
    fn interp(&self, src: &[f32], pos: f64) -> f32 {
        let i0 = pos.floor() as i64;
        let frac = pos - i0 as f64;
        let h = self.half as i64;
        if let Some(t) = &self.table {
            // x = j − frac for j in (−h, h]; table index (x + h)·P.
            let mut acc = 0.0f32;
            let base = (h as f64 - frac) * TABLE_PHASES as f64;
            let lo = (-h + 1).max(-i0);
            let hi = h.min(src.len() as i64 - 1 - i0);
            for j in lo..=hi {
                let f = base + (j as f64) * TABLE_PHASES as f64;
                let k = f as usize;
                let a = f - k as f64;
                let w = t[k] + (t[k + 1] - t[k]) * a as f32;
                acc += w * src[(i0 + j) as usize];
            }
            return acc;
        }
        let mut acc = 0.0f64;
        for j in (-h + 1)..=h {
            let idx = i0 + j;
            if idx < 0 || idx as usize >= src.len() {
                continue;
            }
            let x = j as f64 - frac;
            let w = blackman(x / (h as f64)) * sinc(x * self.cutoff) * self.cutoff;
            acc += w * src[idx as usize] as f64;
        }
        acc as f32
    }
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// Blackman window over x ∈ [-1, 1].
#[inline]
fn blackman(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let t = std::f64::consts::PI * (x + 1.0);
    0.42 - 0.5 * t.cos() + 0.08 * (2.0 * t).cos()
}

/// Resamples a whole mono signal to time scale `speed` (output sample `m`
/// is input time `m / speed`), in parallel. Output length is
/// `round(len · speed)`.
pub fn time_scale(x: &[f32], speed: f64) -> Vec<f32> {
    if speed == 1.0 {
        return x.to_vec();
    }
    let n_out = (x.len() as f64 * speed).round() as usize;
    let step = 1.0 / speed;
    let k = Kernel::new(step).tabulated();
    let mut out = vec![0.0f32; n_out];
    out.par_chunks_mut(1 << 15)
        .enumerate()
        .for_each(|(ci, chunk)| {
            let base = ci << 15;
            for (j, o) in chunk.iter_mut().enumerate() {
                *o = k.interp(x, (base + j) as f64 * step);
            }
        });
    out
}

/// Root-mean-square of a slice.
pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / x.len() as f64).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_scale_sine_keeps_frequency_scaled() {
        let sr = 8000.0;
        let f = 440.0;
        let x: Vec<f32> = (0..8000)
            .map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / sr).sin() as f32)
            .collect();
        let speed = 25.0 / (24000.0 / 1001.0);
        let y = time_scale(&x, speed);
        assert_eq!(y.len(), (8000.0 * speed).round() as usize);
        // y(m) = x(m / speed): compare in the interior.
        let mut err = 0.0f64;
        let n = y.len();
        for (m, &v) in y.iter().enumerate().take(n - 200).skip(200) {
            let t = m as f64 / speed / sr;
            let want = (2.0 * std::f64::consts::PI * f * t).sin();
            err = err.max((v as f64 - want).abs());
        }
        assert!(err < 2e-3, "{err}");
        // scaled_range agrees with the whole-signal path.
        let s = Signal::mono(&x, 8000);
        let r = s.scaled_range(speed, 1000, 500);
        for (a, b) in r.iter().zip(&y[1000..1500]) {
            assert!((a - b).abs() < 1e-5);
        }
    }

    #[test]
    fn grains_keep_the_waveform_at_scaled_positions() {
        // A 440 Hz tone "time-stretched" by 1.05: every output sample is
        // the tone at the right phase locally (grains are unresampled), so
        // the pitch stays 440 Hz.
        let sr = 8000.0;
        let x: Vec<f32> = (0..80_000)
            .map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / sr).sin() as f32)
            .collect();
        let s = Signal::mono(&x, 8000);
        let y = s.grain_range(1.05, 20_000, 4000, 512);
        // Zero crossings ⇒ frequency.
        let zc = y.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let f = zc as f64 / (4000.0 / sr);
        assert!((f - 440.0).abs() < 15.0, "{f}");
        // Energy is kept (Hann at 50 % overlap sums to 1).
        let e = crate::signal::rms(&y);
        assert!(e > 0.45 && e < 0.85, "{e}");
    }

    #[test]
    fn mono_range_pads_and_downmixes() {
        let d = [1.0f32, 3.0, 2.0, 4.0];
        let s = Signal {
            data: &d,
            channels: 2,
            rate: 48000,
            lead_samples: 0.0,
        };
        assert_eq!(s.mono_range(-1, 4), vec![0.0, 2.0, 3.0, 0.0]);
    }
}
