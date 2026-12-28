//! Stage E: boundary refinement at 48 kHz.
//!
//! Around each coarse boundary, 250 ms dub windows slide in 10 ms steps.
//! For each window and each candidate offset, the *match likelihood* is the
//! best normalised cross-correlation with the reference at that offset
//! (± a few samples). The boundary is the step-function fit of "segment k
//! matches" → "nothing matches" → "segment k+1 matches" over those curves,
//! then re-fitted with 2 ms steps. Silent windows score `NaN` and favour
//! no state; a boundary inside silence goes to the middle of the silence
//! (or to the file edge when the silence reaches it).

use rayon::prelude::*;

use crate::gcc::{FftCache, PhatOptions, measure_in_window};
use crate::signal::Signal;
use crate::stats::median;

/// The two 48 kHz signals in the analysis domain.
#[derive(Clone, Copy)]
pub struct Refiner<'a> {
    pub reference: Signal<'a>,
    pub dub: Signal<'a>,
    /// Applied speed (dub is read time-scaled).
    pub speed: f64,
    pub window: f64,
    pub step: f64,
    /// ± lag searched around the offset, samples.
    pub lag: i64,
}

/// Likelihood curve over window centres `c0 + i·step`.
#[derive(Debug, Clone)]
pub struct Curve {
    pub c0: f64,
    pub step: f64,
    pub vals: Vec<f64>,
}

const SILENCE_RMS: f64 = 3e-4;
/// Offsets (s) added to get unrelated-audio (null) likelihoods.
const NULL_SHIFT_A: f64 = 0.37;
const NULL_SHIFT_B: f64 = -1.13;
/// Floor of the matched / unmatched threshold.
const MIN_TAU: f64 = 0.06;
/// Half-width (s) of the sample-level fine pass.
const FINE_REACH: f64 = 0.75;

impl Refiner<'_> {
    fn rate(&self) -> f64 {
        self.reference.rate as f64
    }

    /// Match likelihood for window centres in `[c_lo, c_hi]` at `offset`.
    pub fn curve(&self, offset: f64, c_lo: f64, c_hi: f64, step: f64) -> Curve {
        let sr = self.rate();
        let half = 0.5 * self.window;
        let wn = (self.window * sr).round() as usize;
        let n_pos = (((c_hi - c_lo) / step).floor() as usize) + 1;
        let span_lo = c_lo - half;
        let span_n = ((c_hi - c_lo + self.window) * sr).ceil() as usize + 1;
        let d0 = (span_lo * sr).round() as i64;
        let dub = self.dub.scaled_range(self.speed, d0, span_n);
        let r0 = ((span_lo + offset) * sr).round() as i64 - self.lag;
        let reference = self
            .reference
            .mono_range(r0, span_n + 2 * self.lag as usize);
        let vals = (0..n_pos)
            .into_par_iter()
            .map(|i| {
                let c = c_lo + i as f64 * step;
                let s = (((c - half) - span_lo) * sr).round() as usize;
                if s + wn > dub.len() {
                    return f64::NAN;
                }
                let a = &dub[s..s + wn];
                let ea: f64 = a.iter().map(|&x| x as f64 * x as f64).sum();
                if (ea / wn as f64).sqrt() < SILENCE_RMS {
                    return f64::NAN;
                }
                let mut best = f64::NAN;
                for l in 0..=(2 * self.lag) as usize {
                    let b = &reference[s + l..s + l + wn];
                    let (mut ab, mut eb) = (0.0f64, 0.0f64);
                    for (&x, &y) in a.iter().zip(b) {
                        ab += x as f64 * y as f64;
                        eb += y as f64 * y as f64;
                    }
                    if (eb / wn as f64).sqrt() < SILENCE_RMS {
                        continue;
                    }
                    let ncc = ab / (ea * eb).sqrt();
                    if best.is_nan() || ncc > best {
                        best = ncc;
                    }
                }
                best
            })
            .collect();
        Curve {
            c0: c_lo,
            step,
            vals,
        }
    }

    /// Re-measures a segment offset at 48 kHz from 8 s chunks starting at
    /// the given dub times (±`radius_s`). Returns the median of the good
    /// measurements.
    pub fn refine_offset(&self, offset: f64, chunk_starts: &[f64], radius_s: f64) -> Option<f64> {
        let sr = self.rate();
        let n = (4.0 * sr) as usize;
        let pad = (radius_s * sr).round() as usize;
        let fft = FftCache::default();
        let opts = PhatOptions {
            band: Some((100.0, 16_000.0, sr)),
            ..Default::default()
        };
        let found: Vec<f64> = chunk_starts
            .par_iter()
            .filter_map(|&u| {
                let d0 = (u * sr).round() as i64;
                let chunk = self.dub.scaled_range(self.speed, d0, n);
                let expected = ((u + offset) * sr).round() as i64;
                let r0 = expected - pad as i64 - 8;
                let rwin = self.reference.mono_range(r0, n + 2 * pad + 16);
                let m = measure_in_window(&fft, &chunk, &rwin, expected - r0, pad, &opts)?;
                (m.psr >= 8.0).then(|| (expected as f64 + m.pos) / sr - u)
            })
            .collect();
        (found.len() * 2 >= chunk_starts.len().max(1)).then(|| median(&found))
    }
}

/// Result of fitting one boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub at: f64,
    /// Median likelihood of the "own" state inside minus outside.
    pub contrast: f64,
    /// The optimum touched the region edge (boundary may lie beyond).
    pub at_edge: bool,
}

/// Which way ties (silence) are broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tie {
    Middle,
    /// Prefer the earliest optimum (extend the later state backwards).
    Early,
    /// Prefer the latest optimum.
    Late,
}

/// Two-state step fit: state X (scores `sx`) before the boundary, Y after.
/// Returns the boundary as an index in `0..=n` (window centres `< b` are X).
fn step_fit(sx: &[f64], sy: &[f64], tie: Tie) -> (usize, bool) {
    let n = sx.len();
    // total(b) = Σ_{i<b} sx + Σ_{i≥b} sy = Σ sy + Σ_{i<b} (sx − sy).
    let mut acc = 0.0;
    let mut tot = Vec::with_capacity(n + 1);
    tot.push(0.0);
    for (x, y) in sx.iter().zip(&sy[..n]) {
        let d = x - y;
        acc += if d.is_nan() { 0.0 } else { d };
        tot.push(acc);
    }
    let best = tot.iter().copied().fold(f64::MIN, f64::max);
    let eps = 1e-9 * (1.0 + best.abs());
    let argmax: Vec<usize> = (0..=n).filter(|&b| tot[b] >= best - eps).collect();
    // The optimal set may be several runs; take the first run.
    let lo = argmax[0];
    let mut hi = lo;
    while argmax.contains(&(hi + 1)) {
        hi += 1;
    }
    let b = match tie {
        Tie::Early => lo,
        Tie::Late => hi,
        Tie::Middle => (lo + hi).div_ceil(2),
    };
    (b, b == 0 || b == n)
}

fn med_finite(v: &[f64]) -> f64 {
    let f: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if f.is_empty() { f64::NAN } else { median(&f) }
}

impl Refiner<'_> {
    /// Refines the end of a segment at `offset` (state "match" before,
    /// "no match" after) within window centres `[lo, hi]`.
    pub fn fit_end(&self, offset: f64, lo: f64, hi: f64, tie: Tie) -> Option<Fit> {
        self.fit_one(offset, lo, hi, tie, true)
    }

    /// Refines the start of a segment ("no match" before, "match" after).
    pub fn fit_start(&self, offset: f64, lo: f64, hi: f64, tie: Tie) -> Option<Fit> {
        self.fit_one(offset, lo, hi, tie, false)
    }

    /// Unrelated-audio level for this region: the 90th percentile of |NCC|
    /// at two deliberately wrong offsets (floored).
    fn noise_level(&self, offset: f64, lo: f64, hi: f64) -> (f64, f64) {
        let mut v: Vec<f64> = [NULL_SHIFT_A, NULL_SHIFT_B]
            .iter()
            .flat_map(|d| self.curve(offset + d, lo, hi, self.step * 2.0).vals)
            .filter(|x| x.is_finite())
            .map(f64::abs)
            .collect();
        if v.is_empty() {
            return (MIN_TAU, 0.0);
        }
        v.sort_by(f64::total_cmp);
        let q90 = v[(v.len() * 9 / 10).min(v.len() - 1)];
        (q90.max(MIN_TAU), median(&v))
    }

    fn fit_one(&self, offset: f64, lo: f64, hi: f64, tie: Tie, is_end: bool) -> Option<Fit> {
        if hi - lo < 4.0 * self.step {
            return None;
        }
        let c = self.curve(offset, lo, hi, self.step);
        let n = c.vals.len();
        if c.vals.iter().all(|v| !v.is_finite()) {
            return None;
        }
        let (tau, null_med) = self.noise_level(offset, lo, hi);
        let flat = vec![tau; n];
        let (b, edge) = if is_end {
            step_fit(&c.vals, &flat, tie)
        } else {
            step_fit(&flat, &c.vals, tie)
        };
        let (matched, other) = if is_end {
            (&c.vals[..b], &c.vals[b..])
        } else {
            (&c.vals[b..], &c.vals[..b])
        };
        let m_in = med_finite(matched);
        let m_out = med_finite(other);
        let base = if other.iter().filter(|x| x.is_finite()).count() >= 5 {
            m_out
        } else {
            null_med
        };
        let contrast = if m_in.is_finite() { m_in - base } else { 0.0 };
        let coarse_at = c.c0 + (b as f64 - 0.5) * c.step;
        let at = if !edge {
            let (bf, af) = if is_end {
                (Some(offset), None)
            } else {
                (None, Some(offset))
            };
            self.fine(bf, af, coarse_at, lo, hi)
        } else if b == 0 {
            // All one state: the boundary is the region bound itself.
            lo
        } else {
            hi
        };
        Some(Fit {
            at: at.clamp(lo, hi),
            contrast,
            at_edge: edge,
        })
    }

    /// Sample-precise localisation around a coarse boundary `b0`.
    ///
    /// Inside a match the dub is `g·ref(u + o) + other` (the voice-over),
    /// so explaining sample `n` by the reference reduces the squared
    /// residual by `2g·d·r − g²·r²`: positive on average where it matches,
    /// negative where it does not. `g` is the least-squares gain measured
    /// on the side that surely matches. The boundary maximises the summed
    /// score of "match `before`" up to it plus "match `after`" from it (an
    /// absent side scores 0). Unlike window correlation this is not biased
    /// by loudness differences across the boundary. Returns `b0` when no
    /// usable gain is found.
    fn fine(&self, before: Option<f64>, after: Option<f64>, b0: f64, lo: f64, hi: f64) -> f64 {
        let sr = self.rate();
        let w = self.window;
        let reach = FINE_REACH;
        let n0 = ((b0 - reach) * sr).round() as i64;
        let n = (2.0 * reach * sr).round() as usize;
        let dub = self.dub.scaled_range(self.speed, n0, n);
        let at = |t: f64| (((t * sr).round() as i64 - n0).clamp(0, n as i64)) as usize;
        let score = |o: f64, gain_from: (f64, f64)| -> Option<Vec<f64>> {
            let r = self.reference.interp_range(n0 as f64 + o * sr, n);
            let (a, b) = (at(gain_from.0), at(gain_from.1));
            let (mut dr, mut rr) = (0.0f64, 0.0f64);
            for k in a..b {
                dr += dub[k] as f64 * r[k] as f64;
                rr += r[k] as f64 * r[k] as f64;
            }
            if rr <= 1e-9 * (b - a) as f64 || dr <= 0.0 {
                return None;
            }
            let g = dr / rr;
            Some(
                dub.iter()
                    .zip(&r)
                    .map(|(&d, &x)| {
                        let (d, x) = (d as f64, x as f64);
                        2.0 * g * d * x - g * g * x * x
                    })
                    .collect(),
            )
        };
        let s1 = match before {
            Some(o) => match score(o, (b0 - reach, b0 - w)) {
                Some(v) => Some(v),
                None => return b0,
            },
            None => None,
        };
        let s2 = match after {
            Some(o) => match score(o, (b0 + w, b0 + reach)) {
                Some(v) => Some(v),
                None => return b0,
            },
            None => None,
        };
        // total(b) = Σ_{k<b} s1 + Σ_{k≥b} s2 = Σ s2 + Σ_{k<b} (s1 − s2).
        let (k_lo, k_hi) = (at((b0 - w).max(lo)), at((b0 + w).min(hi)));
        if k_hi <= k_lo {
            return b0;
        }
        let mut acc = 0.0f64;
        let (mut best, mut arg) = (f64::MIN, k_lo);
        for k in 0..k_hi {
            if k >= k_lo && acc > best {
                best = acc;
                arg = k;
            }
            let d1 = s1.as_ref().map_or(0.0, |v| v[k]);
            let d2 = s2.as_ref().map_or(0.0, |v| v[k]);
            acc += d1 - d2;
        }
        if acc > best {
            arg = k_hi;
        }
        (n0 + arg as i64) as f64 / sr
    }

    /// One breakpoint between two contiguous segments (`o1` before, `o2`
    /// after) — where the two likelihood curves cross.
    pub fn fit_switch(&self, o1: f64, o2: f64, lo: f64, hi: f64) -> Option<Fit> {
        if hi - lo < 4.0 * self.step {
            return None;
        }
        let a = self.curve(o1, lo, hi, self.step);
        let b = self.curve(o2, lo, hi, self.step);
        let (bi, edge) = step_fit(&a.vals, &b.vals, Tie::Middle);
        // Contrast: each curve's median on its own side minus the other's.
        let ca = med_finite(&a.vals[..bi]) - med_finite(&b.vals[..bi]);
        let cb = med_finite(&b.vals[bi..]) - med_finite(&a.vals[bi..]);
        let coarse_at = a.c0 + (bi as f64 - 0.5) * a.step;
        let at = if edge {
            coarse_at
        } else {
            self.fine(Some(o1), Some(o2), coarse_at, lo, hi)
        };
        Some(Fit {
            at: at.clamp(lo, hi),
            contrast: ca.min(cb),
            at_edge: edge,
        })
    }
}

/// A segment's line in analysis time: `r = speed · t + offset`, with `t`
/// the raw (unscaled) dub time (variable speed).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub speed: f64,
    pub offset: f64,
}

impl Line {
    pub fn at(&self, t: f64) -> f64 {
        self.speed * t + self.offset
    }
}

/// Variable-speed versions of the fits: every argument and result is
/// raw dub time, and each side of a boundary has its own speed. With one
/// speed they reduce to the methods above run in that speed's scaled
/// domain.
impl Refiner<'_> {
    fn at_speed(&self, speed: f64) -> Self {
        Self { speed, ..*self }
    }

    /// Re-measures a line's offset from 4 s chunks starting at raw dub
    /// times `starts`.
    pub fn line_offset(&self, l: Line, starts: &[f64], radius_s: f64) -> Option<f64> {
        let u: Vec<f64> = starts.iter().map(|t| t * l.speed).collect();
        self.at_speed(l.speed).refine_offset(l.offset, &u, radius_s)
    }

    fn unscale(f: Fit, s: f64) -> Fit {
        Fit { at: f.at / s, ..f }
    }

    pub fn line_fit_end(&self, l: Line, lo: f64, hi: f64, tie: Tie) -> Option<Fit> {
        let s = l.speed;
        self.at_speed(s)
            .fit_end(l.offset, lo * s, hi * s, tie)
            .map(|f| Self::unscale(f, s))
    }

    pub fn line_fit_start(&self, l: Line, lo: f64, hi: f64, tie: Tie) -> Option<Fit> {
        let s = l.speed;
        self.at_speed(s)
            .fit_start(l.offset, lo * s, hi * s, tie)
            .map(|f| Self::unscale(f, s))
    }

    /// One breakpoint between contiguous segments on lines `a` (before)
    /// and `b` (after), within raw dub times `[lo, hi]`.
    pub fn line_fit_switch(&self, a: Line, b: Line, lo: f64, hi: f64) -> Option<Fit> {
        if (a.speed - b.speed).abs() < 1e-12 {
            let s = a.speed;
            return self
                .at_speed(s)
                .fit_switch(a.offset, b.offset, lo * s, hi * s)
                .map(|f| Self::unscale(f, s));
        }
        if hi - lo < 4.0 * self.step {
            return None;
        }
        // Both curves on one raw-time grid of window centres.
        let st = self.step;
        let ca = self
            .at_speed(a.speed)
            .curve(a.offset, lo * a.speed, hi * a.speed, st * a.speed);
        let cb = self
            .at_speed(b.speed)
            .curve(b.offset, lo * b.speed, hi * b.speed, st * b.speed);
        let n = ca.vals.len().min(cb.vals.len());
        let (va, vb) = (&ca.vals[..n], &cb.vals[..n]);
        let (bi, edge) = step_fit(va, vb, Tie::Middle);
        let c1 = med_finite(&va[..bi]) - med_finite(&vb[..bi]);
        let c2 = med_finite(&vb[bi..]) - med_finite(&va[bi..]);
        let coarse_at = lo + (bi as f64 - 0.5) * st;
        let at = if edge {
            coarse_at
        } else {
            self.fine_lines(Some(a), Some(b), coarse_at, lo, hi)
        };
        Some(Fit {
            at: at.clamp(lo, hi),
            contrast: c1.min(c2),
            at_edge: edge,
        })
    }

    /// [`fine`](Self::fine) with a speed per side: each side's score is
    /// computed in its own scaled domain, and the cumulative scores are
    /// compared on a raw-time grid of one 48 kHz sample.
    fn fine_lines(
        &self,
        before: Option<Line>,
        after: Option<Line>,
        b0: f64,
        lo: f64,
        hi: f64,
    ) -> f64 {
        let sr = self.rate();
        let w = self.window;
        let reach = FINE_REACH;
        // Prefix sums of the per-sample score of one side; index k of the
        // side's scaled grid is raw time (n0 + k) / (sr · speed).
        let side = |l: Line, gain_from: (f64, f64)| -> Option<(i64, Vec<f64>)> {
            let s = l.speed;
            let n0 = ((b0 * s - reach) * sr).round() as i64;
            let n = (2.0 * reach * sr).round() as usize;
            let dub = self.dub.scaled_range(s, n0, n);
            let r = self.reference.interp_range(n0 as f64 + l.offset * sr, n);
            let at = |t: f64| (((t * s * sr).round() as i64 - n0).clamp(0, n as i64)) as usize;
            let (a, b) = (at(gain_from.0), at(gain_from.1));
            let (mut dr, mut rr) = (0.0f64, 0.0f64);
            for k in a..b {
                dr += dub[k] as f64 * r[k] as f64;
                rr += r[k] as f64 * r[k] as f64;
            }
            if rr <= 1e-9 * (b - a).max(1) as f64 || dr <= 0.0 {
                return None;
            }
            let g = dr / rr;
            let mut pre = Vec::with_capacity(n + 1);
            pre.push(0.0f64);
            let mut acc = 0.0;
            for (&d, &x) in dub.iter().zip(&r) {
                let (d, x) = (d as f64, x as f64);
                acc += 2.0 * g * d * x - g * g * x * x;
                pre.push(acc);
            }
            Some((n0, pre))
        };
        let s1 = match before {
            Some(l) => match side(l, (b0 - reach / l.speed, b0 - w)) {
                Some(v) => Some((l.speed, v)),
                None => return b0,
            },
            None => None,
        };
        let s2 = match after {
            Some(l) => match side(l, (b0 + w, b0 + reach / l.speed)) {
                Some(v) => Some((l.speed, v)),
                None => return b0,
            },
            None => None,
        };
        let cum = |side: &Option<(f64, (i64, Vec<f64>))>, t: f64| -> (f64, f64) {
            match side {
                Some((s, (n0, pre))) => {
                    let k = ((t * s * sr).round() as i64 - n0).clamp(0, pre.len() as i64 - 1);
                    (pre[k as usize], *pre.last().unwrap_or(&0.0))
                }
                None => (0.0, 0.0),
            }
        };
        let (t_lo, t_hi) = ((b0 - w).max(lo), (b0 + w).min(hi));
        if t_hi <= t_lo {
            return b0;
        }
        let steps = ((t_hi - t_lo) * sr).round() as i64;
        let (mut best, mut arg) = (f64::MIN, b0);
        for i in 0..=steps {
            let t = t_lo + i as f64 / sr;
            let (p1, _) = cum(&s1, t);
            let (p2, tot2) = cum(&s2, t);
            let v = p1 + (tot2 - p2);
            if v > best {
                best = v;
                arg = t;
            }
        }
        arg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_fit_basic_and_ties() {
        let x = [0.9, 0.8, 0.9, 0.1, 0.0, 0.1];
        let t = [0.45; 6];
        assert_eq!(step_fit(&x, &t, Tie::Middle), (3, false));
        let x = [0.9, 0.8, f64::NAN, f64::NAN, f64::NAN, 0.1];
        let t = [0.45; 6];
        assert_eq!(step_fit(&x, &t, Tie::Early).0, 2);
        assert_eq!(step_fit(&x, &t, Tie::Late).0, 5);
        assert_eq!(step_fit(&x, &t, Tie::Middle).0, 4);
    }
}
