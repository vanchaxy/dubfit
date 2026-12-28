//! Stage D: PELT segmentation of the offset track into matched intervals.
//!
//! The offset `o(t) = ref_t − dub_t` (speed-scaled domain) is modelled as
//! piecewise constant. Optimal partitioning with PELT pruning minimises
//! `Σ_segments [ Σ_i w_i · ℓ(o_i − μ_seg) ] + K·(#segments)` where
//! `w_i` is the anchor's PSR (capped), `ℓ` is the Huber loss capped at
//! `loss_cap·δ` and normalised to [0, 1] (so one wild anchor costs at most
//! its weight), and `K` is `penalty_anchors` anchors' worth of full loss.
//! Only strong anchors take part; weak ones carry no reliable timing.

use crate::anchors::RawAnchor;
use crate::params::SyncParams;
use crate::stats::{huber, mad, median, weighted_median};

/// A segment in analysis time (scaled dub domain), before refinement.
#[derive(Debug, Clone, PartialEq)]
pub struct RawSegment {
    /// Offset `r − u`.
    pub offset: f64,
    /// Coarse extent: first inlier chunk start, last inlier chunk end.
    pub u_start: f64,
    pub u_end: f64,
    /// Indices (into the anchor slice) of the strong inliers.
    pub inliers: Vec<usize>,
    /// All anchors (any strength) whose chunk start lies in the extent.
    pub n_anchors: usize,
    pub median_psr: f64,
    pub mad: f64,
    /// Dub stretches without strong inliers, bridged.
    pub weak_spans: Vec<(f64, f64)>,
}

const MAX_WEIGHT: f64 = 30.0;

fn weight(a: &RawAnchor) -> f64 {
    a.psr.min(MAX_WEIGHT)
}

struct Cost<'a> {
    y: &'a [f64],
    w: &'a [f64],
    delta: f64,
    cap: f64,
}

impl Cost<'_> {
    fn loss(&self, r: f64) -> f64 {
        (huber(r, self.delta) / self.cap).min(1.0)
    }

    /// Robust location of `[a, b)`: weighted median, then the weighted
    /// median of the points within the cap of it.
    fn location(&self, a: usize, b: usize) -> f64 {
        let pts: Vec<(f64, f64)> = (a..b).map(|i| (self.y[i], self.w[i])).collect();
        let m = weighted_median(&pts);
        let reach = self.delta * 10.0;
        let inl: Vec<(f64, f64)> = pts
            .iter()
            .copied()
            .filter(|p| (p.0 - m).abs() <= reach)
            .collect();
        if inl.is_empty() {
            m
        } else {
            weighted_median(&inl)
        }
    }

    fn cost(&self, a: usize, b: usize) -> f64 {
        if b <= a {
            return 0.0;
        }
        let mu = self.location(a, b);
        (a..b).map(|i| self.w[i] * self.loss(self.y[i] - mu)).sum()
    }
}

/// PELT over `(y, w)`; returns segment end indices (exclusive).
fn pelt(y: &[f64], w: &[f64], penalty: f64, delta: f64, cap_units: f64) -> Vec<usize> {
    let n = y.len();
    let cost = Cost {
        y,
        w,
        delta,
        cap: huber(cap_units * delta, delta),
    };
    let mut f = vec![0.0f64; n + 1];
    let mut last = vec![0usize; n + 1];
    f[0] = -penalty;
    let mut cands: Vec<usize> = vec![0];
    for t in 1..=n {
        let mut best = f64::INFINITY;
        let mut arg = 0;
        let vals: Vec<(usize, f64)> = cands.iter().map(|&s| (s, f[s] + cost.cost(s, t))).collect();
        for &(s, v) in &vals {
            if v + penalty < best {
                best = v + penalty;
                arg = s;
            }
        }
        f[t] = best;
        last[t] = arg;
        // PELT pruning (K = 0 is valid for this segment cost).
        cands = vals
            .into_iter()
            .filter(|&(_, v)| v <= f[t])
            .map(|(s, _)| s)
            .collect();
        cands.push(t);
    }
    let mut ends = Vec::new();
    let mut t = n;
    while t > 0 {
        ends.push(t);
        t = last[t];
    }
    ends.reverse();
    ends
}

/// PELT with a linear cost: within a segment `r = c·t + μ`, where the
/// slope `c` is the best of `slopes` for that segment and `μ` its robust
/// offset. Change points in slope and in offset are both found. Returns
/// `(end index (exclusive), slope, offset)` per segment.
pub fn pelt_linear(
    t: &[f64],
    r: &[f64],
    w: &[f64],
    slopes: &[f64],
    penalty: f64,
    delta: f64,
    cap_units: f64,
) -> Vec<(usize, f64, f64)> {
    let n = t.len();
    if n == 0 || slopes.is_empty() {
        return vec![];
    }
    let ys: Vec<Vec<f64>> = slopes
        .iter()
        .map(|&c| t.iter().zip(r).map(|(&t, &r)| r - c * t).collect())
        .collect();
    let costs: Vec<Cost<'_>> = ys
        .iter()
        .map(|y| Cost {
            y,
            w,
            delta,
            cap: huber(cap_units * delta, delta),
        })
        .collect();
    let best = |a: usize, b: usize| -> (f64, usize) {
        costs
            .iter()
            .enumerate()
            .map(|(k, c)| (c.cost(a, b), k))
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .expect("non-empty slopes")
    };
    let mut f = vec![0.0f64; n + 1];
    let mut last = vec![0usize; n + 1];
    f[0] = -penalty;
    let mut cands: Vec<usize> = vec![0];
    for e in 1..=n {
        let vals: Vec<(usize, f64)> = cands.iter().map(|&s| (s, f[s] + best(s, e).0)).collect();
        let (mut bv, mut arg) = (f64::INFINITY, 0);
        for &(s, v) in &vals {
            if v + penalty < bv {
                bv = v + penalty;
                arg = s;
            }
        }
        f[e] = bv;
        last[e] = arg;
        cands = vals
            .into_iter()
            .filter(|&(_, v)| v <= f[e])
            .map(|(s, _)| s)
            .collect();
        cands.push(e);
    }
    let mut ends = Vec::new();
    let mut e = n;
    while e > 0 {
        ends.push(e);
        e = last[e];
    }
    ends.reverse();
    let mut out = Vec::new();
    let mut a = 0;
    for b in ends {
        let (_, k) = best(a, b);
        out.push((b, slopes[k], costs[k].location(a, b)));
        a = b;
    }
    out
}

/// Segments the anchors (sorted by `u`).
pub fn segment(anchors: &[RawAnchor], p: &SyncParams) -> Vec<RawSegment> {
    let strong: Vec<usize> = (0..anchors.len())
        .filter(|&i| anchors[i].psr >= p.strong_psr)
        .collect();
    if strong.is_empty() {
        return vec![];
    }
    let y: Vec<f64> = strong.iter().map(|&i| anchors[i].offset()).collect();
    let w: Vec<f64> = strong.iter().map(|&i| weight(&anchors[i])).collect();
    let penalty = p.penalty_anchors * median(&w);
    let ends = pelt(&y, &w, penalty, p.huber_delta, p.loss_cap);

    // Group into (offset, member indices into `strong`).
    let mut groups: Vec<(f64, Vec<usize>)> = Vec::new();
    let mut a = 0;
    for &b in &ends {
        let pts: Vec<(f64, f64)> = (a..b).map(|i| (y[i], w[i])).collect();
        groups.push((weighted_median(&pts), (a..b).collect()));
        a = b;
    }
    // Keep inliers only; drop groups that are mostly noise.
    let mut segs: Vec<(f64, Vec<usize>)> = groups
        .into_iter()
        .filter_map(|(mu, m)| {
            let inl: Vec<usize> = m
                .into_iter()
                .filter(|&i| (y[i] - mu).abs() <= p.inlier_tol)
                .collect();
            (inl.len() >= p.min_segment_anchors).then(|| {
                let pts: Vec<(f64, f64)> = inl.iter().map(|&i| (y[i], w[i])).collect();
                (weighted_median(&pts), inl)
            })
        })
        .collect();
    // Stretches no segment covers (a prologue or a scene under a remixed
    // bed): their own anchors can be far weaker than the episode's, so the
    // global penalty never pays for a segment there. Segment each such run
    // again on its own scale; keep only tight, well-populated groups.
    segs.extend(weak_stretch_segments(&strong, anchors, &y, &w, &segs, p));
    segs.sort_by(|a, b| a.1[0].cmp(&b.1[0]));
    // Merge neighbours whose offsets agree (jitter), even across a stretch
    // without strong anchors.
    let mut merged: Vec<(f64, Vec<usize>)> = Vec::new();
    for s in segs.drain(..) {
        if let Some(last) = merged.last_mut()
            && (last.0 - s.0).abs() < p.merge_tol
        {
            last.1.extend(s.1);
            let pts: Vec<(f64, f64)> = last.1.iter().map(|&i| (y[i], w[i])).collect();
            last.0 = weighted_median(&pts);
            continue;
        }
        merged.push(s);
    }

    let chunk = p.chunk_secs;
    let bridge = 2.0 * p.hop_secs + chunk;
    merged
        .into_iter()
        .map(|(mu, inl)| {
            let idx: Vec<usize> = inl.iter().map(|&k| strong[k]).collect();
            let u_start = anchors[idx[0]].u;
            let u_end = anchors[*idx.last().unwrap()].u + chunk;
            let mut weak_spans = Vec::new();
            for pair in idx.windows(2) {
                let (ua, ub) = (anchors[pair[0]].u, anchors[pair[1]].u);
                if ub - ua > bridge {
                    weak_spans.push((ua + chunk, ub));
                }
            }
            let offs: Vec<f64> = inl.iter().map(|&k| y[k]).collect();
            let psrs: Vec<f64> = idx.iter().map(|&i| anchors[i].psr).collect();
            RawSegment {
                offset: mu,
                u_start,
                u_end,
                n_anchors: anchors
                    .iter()
                    .filter(|a| a.u >= u_start && a.u < u_end)
                    .count(),
                median_psr: median(&psrs),
                mad: mad(&offs, mu),
                inliers: idx,
                weak_spans,
            }
        })
        .collect()
}

/// The fewest anchors a segment found in an uncovered stretch needs.
pub const WEAK_STRETCH_MIN_ANCHORS: usize = 5;
/// The largest spread (median absolute deviation, s) of such a segment's
/// inliers: repeated sounds scatter, a real match does not.
pub const WEAK_STRETCH_MAX_MAD: f64 = 0.005;

/// Segments in the runs of strong anchors outside every segment's extent: PELT
/// again on each run with the run's own median weight, groups kept when at
/// least [`WEAK_STRETCH_MIN_ANCHORS`] inliers agree to
/// [`WEAK_STRETCH_MAX_MAD`].
fn weak_stretch_segments(
    strong: &[usize],
    anchors: &[RawAnchor],
    y: &[f64],
    w: &[f64],
    segs: &[(f64, Vec<usize>)],
    p: &SyncParams,
) -> Vec<(f64, Vec<usize>)> {
    let ext: Vec<(f64, f64)> = segs
        .iter()
        .map(|(_, m)| {
            let a = anchors[strong[m[0]]].u;
            let b = anchors[strong[*m.last().unwrap()]].u + p.chunk_secs;
            (a, b)
        })
        .collect();
    let covered = |k: usize| {
        let u = anchors[strong[k]].u;
        ext.iter().any(|&(a, b)| u >= a && u < b)
    };
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    for k in 0..strong.len() {
        if covered(k) {
            if !cur.is_empty() {
                runs.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(k);
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    let mut out = Vec::new();
    for run in runs {
        if run.len() < WEAK_STRETCH_MIN_ANCHORS {
            continue;
        }
        let ry: Vec<f64> = run.iter().map(|&k| y[k]).collect();
        let rw: Vec<f64> = run.iter().map(|&k| w[k]).collect();
        let penalty = p.penalty_anchors * median(&rw);
        let ends = pelt(&ry, &rw, penalty, p.huber_delta, p.loss_cap);
        let mut a = 0;
        for b in ends {
            let pts: Vec<(f64, f64)> = (a..b).map(|i| (ry[i], rw[i])).collect();
            let mu = weighted_median(&pts);
            let inl: Vec<usize> = (a..b)
                .filter(|&i| (ry[i] - mu).abs() <= p.inlier_tol)
                .collect();
            a = b;
            if inl.len() < WEAK_STRETCH_MIN_ANCHORS.max(p.min_segment_anchors) {
                continue;
            }
            let offs: Vec<f64> = inl.iter().map(|&i| ry[i]).collect();
            let ipts: Vec<(f64, f64)> = inl.iter().map(|&i| (ry[i], rw[i])).collect();
            let m = weighted_median(&ipts);
            if mad(&offs, m) > WEAK_STRETCH_MAX_MAD {
                continue;
            }
            out.push((m, inl.iter().map(|&i| run[i]).collect()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchors(spec: &[(f64, f64, usize)]) -> Vec<RawAnchor> {
        // (offset, psr, count) runs, 4 s apart.
        let mut v = Vec::new();
        let mut u = 0.0;
        for &(o, psr, n) in spec {
            for k in 0..n {
                let jitter = ((k * 7919) % 13) as f64 * 1e-5;
                v.push(RawAnchor {
                    u,
                    r: u + o + jitter,
                    psr,
                    beta: 1.0,
                    coarse_strong: true,
                });
                u += 4.0;
            }
        }
        v
    }

    #[test]
    fn two_segments_with_noise_between() {
        let mut a = anchors(&[(1.0, 20.0, 40), (0.0, 4.0, 8), (31.0, 20.0, 40)]);
        // A few spurious strong anchors inside the noise.
        a[42].r = a[42].u + 300.0;
        a[42].psr = 9.0;
        a[44].r = a[44].u - 12.0;
        a[44].psr = 8.0;
        let s = segment(&a, &SyncParams::default());
        assert_eq!(s.len(), 2, "{s:#?}");
        assert!((s[0].offset - 1.0).abs() < 1e-3);
        assert!((s[1].offset - 31.0).abs() < 1e-3);
        assert_eq!(s[0].inliers.len(), 40);
        assert_eq!(s[0].u_end, 39.0 * 4.0 + 8.0);
        assert_eq!(s[1].u_start, 48.0 * 4.0);
    }

    #[test]
    fn linear_pelt_finds_slope_and_offset_changes() {
        // 0–200 s at 1.05 (offset 10), 200–400 s at 1/1.05 (offset 30),
        // 400–600 s at 1.05 again (offset −5).
        let (mut t, mut r) = (vec![], vec![]);
        for k in 0..150 {
            let x = k as f64 * 4.0;
            let (c, o) = if x < 200.0 {
                (1.05, 10.0)
            } else if x < 400.0 {
                (1.0 / 1.05, 30.0)
            } else {
                (1.05, -5.0)
            };
            t.push(x);
            r.push(c * x + o + ((k * 7919) % 13) as f64 * 1e-4);
        }
        // One wild anchor.
        r[75] += 3.0;
        let w = vec![20.0; t.len()];
        let segs = pelt_linear(&t, &r, &w, &[1.0, 1.05, 1.0 / 1.05], 160.0, 0.02, 10.0);
        assert_eq!(segs.len(), 3, "{segs:?}");
        assert_eq!(segs[0].0, 50);
        assert_eq!(segs[1].0, 100);
        assert!((segs[1].1 - 1.0 / 1.05).abs() < 1e-12);
        assert!((segs[2].2 + 5.0).abs() < 2e-3, "{segs:?}");
    }

    #[test]
    fn weak_prologue_at_its_own_offset_is_a_segment() {
        // A prologue under a remixed bed: 12 weak but tight anchors at
        // −4.006, then the episode at −3.714 with strong ones (7 frames
        // apart).
        let a = anchors(&[(-4.006, 7.0, 12), (-3.714, 30.0, 150)]);
        let s = segment(&a, &SyncParams::default());
        assert_eq!(s.len(), 2, "{s:#?}");
        assert!((s[0].offset + 4.006).abs() < 1e-3);
        assert_eq!(s[0].u_start, 0.0);
        assert!((s[1].offset + 3.714).abs() < 1e-3);
    }

    #[test]
    fn scattered_weak_anchors_stay_unmatched() {
        // Repeated sounds: weak anchors at scattered offsets form nothing.
        let mut a = anchors(&[(0.0, 7.0, 12), (2.0, 30.0, 100)]);
        for (k, x) in a.iter_mut().take(12).enumerate() {
            x.r = x.u + (k as f64 * 37.0) % 11.0 - 5.0;
        }
        let s = segment(&a, &SyncParams::default());
        assert_eq!(s.len(), 1, "{s:#?}");
        assert!((s[0].offset - 2.0).abs() < 1e-3);
    }

    #[test]
    fn isolated_outliers_do_not_split() {
        let mut a = anchors(&[(0.5, 20.0, 60)]);
        a[20].r += 3.0;
        a[21].r -= 0.7;
        let s = segment(&a, &SyncParams::default());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].inliers.len(), 58);
    }
}
