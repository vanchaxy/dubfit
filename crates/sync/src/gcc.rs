//! GCC-PHAT-β ([`find_match_phat`] and [`measure_in_window`]): mean removal,
//! PHAT-β whitening with a relative magnitude floor, 3-point parabolic
//! sub-sample interpolation, peak-to-sidelobe ratio with the peak region
//! masked out, and a search window that is always symmetric around the
//! expected position, zero-padded where it falls outside the signal.
//!
//! Computation is in `f64`.

use std::sync::{Arc, Mutex};

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

/// Shared FFT plan cache (plans are `Send + Sync`).
pub struct FftCache {
    planner: Mutex<RealFftPlanner<f64>>,
}

impl Default for FftCache {
    fn default() -> Self {
        Self {
            planner: Mutex::new(RealFftPlanner::new()),
        }
    }
}

impl std::fmt::Debug for FftCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FftCache")
    }
}

impl FftCache {
    fn plans(&self, n: usize) -> (Arc<dyn RealToComplex<f64>>, Arc<dyn ComplexToReal<f64>>) {
        let mut p = self.planner.lock().unwrap_or_else(|e| e.into_inner());
        (p.plan_fft_forward(n), p.plan_fft_inverse(n))
    }
}

/// GCC-PHAT options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhatOptions {
    /// Whitening exponent (1 = pure PHAT, 0 = plain cross-correlation).
    pub beta: f64,
    /// Floor of the whitening magnitude, relative to the largest bin.
    pub eps_rel: f64,
    /// Optional pass band in Hz (bins outside are zeroed), with the sample
    /// rate needed to map Hz to bins.
    pub band: Option<(f64, f64, f64)>,
}

impl Default for PhatOptions {
    fn default() -> Self {
        Self {
            beta: 1.0,
            eps_rel: 1e-3,
            band: None,
        }
    }
}

/// Result of locating one chunk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhatMatch {
    /// Start of `a` inside `b`, in samples, with sub-sample precision.
    pub pos: f64,
    /// Peak-to-sidelobe ratio.
    pub psr: f64,
}

/// Locates `a` (length N) inside `b` (length M ≥ N).
pub fn find_match_phat(
    fft: &FftCache,
    a: &[f32],
    b: &[f32],
    opts: &PhatOptions,
) -> Option<PhatMatch> {
    let n = a.len();
    let m = b.len();
    if m < n || n == 0 {
        return None;
    }
    let valid = m - n + 1;
    let mean = |x: &[f32]| x.iter().map(|&v| v as f64).sum::<f64>() / x.len() as f64;
    let (ma, mb) = (mean(a), mean(b));

    // A power of two above N + M − 1, the length of the full correlation.
    let n_fft = 1usize << (usize::BITS - (n + m - 1).leading_zeros());
    let (fwd, inv) = fft.plans(n_fft);
    let mut buf = fwd.make_input_vec();
    let mut spec_a = fwd.make_output_vec();
    let mut spec_b = fwd.make_output_vec();
    // The centred samples are rounded to f32, the precision of the PCM.
    for (d, &s) in buf.iter_mut().zip(a) {
        *d = (s as f64 - ma) as f32 as f64;
    }
    fwd.process(&mut buf, &mut spec_a).ok()?;
    buf.iter_mut().for_each(|v| *v = 0.0);
    for (d, &s) in buf.iter_mut().zip(b) {
        *d = (s as f64 - mb) as f32 as f64;
    }
    fwd.process(&mut buf, &mut spec_b).ok()?;

    // R = conj(A)·B, whitened.
    let mut maxmag = 0.0f64;
    for (ra, &rb) in spec_a.iter_mut().zip(spec_b.iter()) {
        *ra = ra.conj() * rb;
        maxmag = maxmag.max(ra.norm());
    }
    let floor = (opts.eps_rel * maxmag).max(1e-12);
    let band = opts.band.map(|(lo, hi, sr)| {
        let bin = sr / n_fft as f64;
        ((lo / bin).ceil() as usize, (hi / bin).floor() as usize)
    });
    for (k, r) in spec_a.iter_mut().enumerate() {
        if let Some((lo, hi)) = band
            && (k < lo || k > hi)
        {
            *r = Complex::new(0.0, 0.0);
            continue;
        }
        let mag = r.norm().max(floor);
        let w = if opts.beta == 1.0 {
            mag
        } else {
            mag.powf(opts.beta)
        };
        *r /= w;
    }
    // irfft requires real DC / Nyquist bins.
    spec_a[0].im = 0.0;
    if let Some(last) = spec_a.last_mut() {
        last.im = 0.0;
    }
    inv.process(&mut spec_a, &mut buf).ok()?;
    let scale = 1.0 / n_fft as f64;
    let cc: Vec<f64> = buf[..valid].iter().map(|v| v * scale).collect();
    Some(peak_and_psr(&cc))
}

/// Parabolic peak interpolation + PSR over a correlation curve.
pub fn peak_and_psr(cc: &[f64]) -> PhatMatch {
    let valid = cc.len();
    // argmax, first occurrence (numpy semantics).
    let mut peak_idx = 0;
    for (i, &v) in cc.iter().enumerate() {
        if v > cc[peak_idx] {
            peak_idx = i;
        }
    }
    let mut peak_val = cc[peak_idx];
    let mut pos = peak_idx as f64;
    if peak_idx > 0 && peak_idx < valid - 1 {
        let (yl, yc, yr) = (cc[peak_idx - 1], cc[peak_idx], cc[peak_idx + 1]);
        let denom = yl - 2.0 * yc + yr;
        if denom != 0.0 {
            let delta = 0.5 * (yl - yr) / denom;
            pos = peak_idx as f64 + delta;
            peak_val = yc - 0.25 * (yl - yr) * delta;
        }
    }
    let exclude = 5.max(valid / 200);
    let lo = peak_idx.saturating_sub(exclude);
    let hi = (peak_idx + exclude + 1).min(valid);
    let (mut sum, mut cnt) = (0.0f64, 0usize);
    for (i, &v) in cc.iter().enumerate() {
        if i < lo || i >= hi {
            sum += v * v;
            cnt += 1;
        }
    }
    let psr = if cnt > 0 {
        peak_val.abs() / ((sum / cnt as f64).sqrt() + 1e-12)
    } else {
        0.0
    };
    PhatMatch { pos, psr }
}

/// One chunk measurement: `chunk` taken from signal A, searched in B within
/// `±pad` samples around `expected` (B's sample where the chunk would start
/// with zero residual). Returns `(residual_samples, psr)`, the residual
/// being the found start minus `expected` — `measure_chunk_delay`.
pub fn measure_in_window(
    fft: &FftCache,
    chunk: &[f32],
    b: &[f32],
    expected: i64,
    pad: usize,
    opts: &PhatOptions,
) -> Option<PhatMatch> {
    let n_chunk = chunk.len();
    let log_b0 = expected - pad as i64;
    let log_b1 = expected + (n_chunk + pad) as i64;
    let real_b0 = log_b0.max(0);
    let real_b1 = log_b1.min(b.len() as i64);
    if real_b1 - real_b0 < n_chunk as i64 + 2 {
        return None;
    }
    let win_len = (log_b1 - log_b0) as usize;
    let mut window = vec![0.0f32; win_len];
    window[(real_b0 - log_b0) as usize..(real_b1 - log_b0) as usize]
        .copy_from_slice(&b[real_b0 as usize..real_b1 as usize]);
    let m = find_match_phat(fft, chunk, &window, opts)?;
    Some(PhatMatch {
        pos: m.pos - pad as f64,
        psr: m.psr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (0..n)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
            })
            .collect()
    }

    #[test]
    fn finds_integer_and_fractional_shift() {
        let fft = FftCache::default();
        let b = noise(20000, 7);
        let a = b[5000..9000].to_vec();
        let m = measure_in_window(&fft, &a, &b, 4900, 400, &PhatOptions::default()).unwrap();
        assert!((m.pos - 100.0).abs() < 0.01, "{m:?}");
        assert!(m.psr > 20.0);
        // Near the boundary: the window is zero-padded, negative residual.
        let a = b[0..4000].to_vec();
        let m = measure_in_window(&fft, &a, &b, 150, 400, &PhatOptions::default()).unwrap();
        assert!((m.pos + 150.0).abs() < 0.01, "{m:?}");
        // β = 0.6 and a pass band still find it.
        let o = PhatOptions {
            beta: 0.6,
            band: Some((100.0, 3800.0, 8000.0)),
            ..Default::default()
        };
        let a = b[5000..9000].to_vec();
        let m = measure_in_window(&fft, &a, &b, 5030, 400, &o).unwrap();
        assert!((m.pos + 30.0).abs() < 0.05, "{m:?}");
    }
}
