//! Pitch-insensitive offset measurement (variable-speed QC): onset envelopes.
//!
//! A resampled tempo-changed segment is in sync with the reference but
//! pitch-shifted by almost a semitone, which defeats waveform GCC (few,
//! noisy anchors). Onsets do not move with pitch: the half-wave-rectified
//! log-spectral flux (1024-point frames, 1 ms hop, 150 Hz–8 kHz) of both
//! signals is cross-correlated per region, and the peak (parabolic,
//! sub-millisecond) gives the region's offset.

use rayon::prelude::*;
use realfft::RealFftPlanner;

use crate::signal::Signal;

/// Envelope hop (s).
pub const HOP: f64 = 0.001;
/// Frame of ~21 ms at any rate (1024 at 48 kHz, 256 at 8 kHz).
fn frame_len(rate: u32) -> usize {
    ((rate as f64 * 0.0213).round() as usize)
        .next_power_of_two()
        .max(64)
}

/// Onset envelope of `x` (mono, `rate` Hz) at a 1 ms hop over
/// `[start, start + secs)` seconds of the signal.
pub fn envelope(x: &Signal<'_>, start: f64, secs: f64) -> Vec<f32> {
    let sr = x.rate as f64;
    let frame = frame_len(x.rate);
    let hop = (HOP * sr).round() as usize;
    let n = (secs / HOP).round() as usize;
    let s0 = (start * sr).round() as i64 - frame as i64 / 2;
    let src = x.mono_range(s0, n * hop + frame + hop);
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(frame);
    let win: Vec<f32> = (0..frame)
        .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / frame as f64).cos()) as f32)
        .collect();
    let lo = (150.0 / sr * frame as f64) as usize;
    let hi = ((8000.0f64.min(0.48 * sr) / sr * frame as f64) as usize).min(frame / 2);
    let spectra: Vec<Vec<f32>> = (0..=n)
        .into_par_iter()
        .map_init(
            || (fft.make_input_vec(), fft.make_output_vec()),
            |(buf, out), i| {
                let a = i * hop;
                for (k, b) in buf.iter_mut().enumerate() {
                    *b = src[a + k] * win[k];
                }
                fft.process(buf, out).expect("fft sizes match");
                out[lo..hi]
                    .iter()
                    .map(|c| (1.0 + 1000.0 * c.norm()).ln())
                    .collect()
            },
        )
        .collect();
    let mut env: Vec<f32> = spectra
        .windows(2)
        .map(|w| {
            w[1].iter()
                .zip(&w[0])
                .map(|(b, a)| (b - a).max(0.0))
                .sum::<f32>()
        })
        .collect();
    let m = env.iter().sum::<f32>() / env.len().max(1) as f32;
    for v in &mut env {
        *v -= m;
    }
    env
}

/// One region's measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OnsetOffset {
    /// `ref_t − out_t` (ms): positive when the output is early.
    pub offset_ms: f64,
    /// Normalised correlation at the peak (0–1).
    pub peak: f64,
    /// Peak over the median |correlation| of the lag range.
    pub contrast: f64,
}

/// Offset of `out` against `reference` over output `[start, start+secs)`
/// (same timeline; `ref_shift` seconds added to the reference position),
/// searched within ±`max_lag` seconds.
pub fn region_offset(
    out: &Signal<'_>,
    reference: &Signal<'_>,
    start: f64,
    secs: f64,
    max_lag: f64,
    ref_shift: f64,
) -> Option<OnsetOffset> {
    let lag = (max_lag / HOP).round() as i64;
    let a = envelope(out, start, secs);
    let b = envelope(reference, start + ref_shift - max_lag, secs + 2.0 * max_lag);
    if a.len() < 100 || b.len() < a.len() + 2 * lag as usize {
        return None;
    }
    let ea: f64 = a.iter().map(|v| (*v as f64).powi(2)).sum();
    let cc: Vec<f64> = (0..=2 * lag)
        .into_par_iter()
        .map(|l| {
            let seg = &b[l as usize..l as usize + a.len()];
            let eb: f64 = seg.iter().map(|v| (*v as f64).powi(2)).sum();
            let ab: f64 = a.iter().zip(seg).map(|(x, y)| *x as f64 * *y as f64).sum();
            ab / (ea * eb).sqrt().max(1e-12)
        })
        .collect();
    let (k, &peak) = cc.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1))?;
    let mut frac = 0.0;
    if k > 0 && k + 1 < cc.len() {
        let (p, c, n) = (cc[k - 1], cc[k], cc[k + 1]);
        let d = p - 2.0 * c + n;
        if d.abs() > 1e-12 {
            frac = (0.5 * (p - n) / d).clamp(-0.5, 0.5);
        }
    }
    let mut abs: Vec<f64> = cc.iter().map(|v| v.abs()).collect();
    abs.sort_by(f64::total_cmp);
    let med = abs[abs.len() / 2].max(1e-9);
    // b[l] lines up with a[0] at reference time start + ref_shift − max_lag
    // + l·HOP: the output's content sits that much later in the reference.
    let off = (k as f64 + frac - lag as f64) * HOP + ref_shift;
    Some(OnsetOffset {
        offset_ms: off * 1000.0,
        peak,
        contrast: peak / med,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_shift_despite_a_pitch_change() {
        // Clicks of varying tone every ~0.3 s; the "output" is the same
        // pattern 12.4 ms later with every tone 5 % higher.
        let sr = 48_000.0;
        let n = 48_000 * 40;
        let make = |delay: f64, k: f64| -> Vec<f32> {
            let mut x = vec![0f32; n];
            let mut t = 0.5;
            let mut i = 0u64;
            while t < 39.0 {
                let f = (300.0 + (i * 7919 % 13) as f64 * 60.0) * k;
                let s0 = ((t + delay) * sr) as usize;
                for j in 0..4800 {
                    let tt = j as f64 / sr;
                    x[s0 + j] +=
                        ((2.0 * std::f64::consts::PI * f * tt).sin() * (-tt * 40.0).exp()) as f32;
                }
                t += 0.25 + (i * 104_729 % 7) as f64 * 0.03;
                i += 1;
            }
            x
        };
        let r = make(0.0, 1.0);
        let o = make(0.0124, 1.05);
        let rs = Signal::mono(&r, 48_000);
        let os = Signal::mono(&o, 48_000);
        let m = region_offset(&os, &rs, 5.0, 30.0, 0.2, 0.0).unwrap();
        // The output is late: its content is 12.4 ms earlier in the ref.
        assert!((m.offset_ms + 12.4).abs() < 1.0, "{m:?}");
        assert!(m.peak > 0.5, "{m:?}");
    }
}
