//! Stage C: speed model (Theil–Sen slope, snapping to a standard ratio).

use crate::model::SpeedKind;
use crate::params::{StandardRatio, SyncParams, all_ratios};
use crate::stats::median;

/// Theil–Sen slope of `y` against `x` that is robust to piecewise-constant
/// offsets: pairwise slopes are taken only between points at least
/// `min_dx` apart, the densest cluster of slopes (width `cluster`) is
/// located first — pairs that straddle an offset jump scatter, pairs inside
/// one segment agree — and the median of the slopes in it is returned.
pub fn theil_sen(points: &[(f64, f64)], min_dx: f64, cluster: f64) -> Option<f64> {
    let mut slopes = Vec::new();
    for (i, a) in points.iter().enumerate() {
        for b in &points[i + 1..] {
            let dx = b.0 - a.0;
            if dx.abs() >= min_dx {
                slopes.push((b.1 - a.1) / dx);
            }
        }
    }
    if slopes.is_empty() {
        return None;
    }
    slopes.sort_by(f64::total_cmp);
    // Densest window of width `cluster` (two pointers).
    let (mut best, mut best_lo, mut lo) = (0usize, 0usize, 0usize);
    for hi in 0..slopes.len() {
        while slopes[hi] - slopes[lo] > cluster {
            lo += 1;
        }
        if hi + 1 - lo > best {
            best = hi + 1 - lo;
            best_lo = lo;
        }
    }
    Some(median(&slopes[best_lo..best_lo + best]))
}

/// Snaps a measured slope (`ref_t = slope · dub_t`).
pub fn snap(measured: f64, p: &SyncParams) -> (SpeedKind, f64, Option<String>) {
    if (measured - 1.0).abs() < p.same_fps_tol {
        return (SpeedKind::Same, 1.0, None);
    }
    let best = all_ratios()
        .min_by(|a, b| {
            (a.value - measured)
                .abs()
                .total_cmp(&(b.value - measured).abs())
        })
        .expect("non-empty table");
    if (best.value - measured).abs() < p.ratio_tol {
        (SpeedKind::Standard, best.value, Some(best.name.to_string()))
    } else {
        (SpeedKind::NonStandard, measured, None)
    }
}

/// Largest drift a snapped ratio may cost over the track (stage C):
/// 2 ms.
pub const MAX_SNAP_DRIFT: f64 = 0.002;

/// Stage C snapping with the drift rule: snap to 1 or a nominal ratio
/// only if `|measured − nominal| × duration ≤ 2 ms`, or if the difference
/// is within `3σ` of the slope's own uncertainty (capped by the classic
/// tolerances); otherwise the **measured** ratio is used as is (real
/// releases use 25→23.9759, 23.97596412, …: no confirmation needed).
pub fn snap_drift(
    measured: f64,
    p: &SyncParams,
    pts: &[(f64, f64)],
    sigma: f64,
) -> (SpeedKind, f64, Option<String>) {
    // The drift a nominal ratio would leave, measured on the anchors
    // themselves (median offsets of the first and last fifth), so a
    // slope bias of the fit cannot turn a constant-speed dub into a
    // retime (a 1e-6 bias is 6.6 ms over 110 minutes).
    let ok = |nominal: f64, cap: f64| {
        let d = (measured - nominal).abs();
        let drift = line_drift(pts, nominal).unwrap_or(d * span(pts));
        drift.abs() <= p.max_snap_drift_secs.unwrap_or(MAX_SNAP_DRIFT)
            || d <= (3.0 * sigma).min(cap)
    };
    if ok(1.0, p.same_fps_tol) {
        return (SpeedKind::Same, 1.0, None);
    }
    let best = all_ratios()
        .min_by(|a, b| {
            (a.value - measured)
                .abs()
                .total_cmp(&(b.value - measured).abs())
        })
        .expect("non-empty table");
    if ok(best.value, p.ratio_tol) {
        (SpeedKind::Standard, best.value, Some(best.name.to_string()))
    } else {
        (SpeedKind::NonStandard, measured, None)
    }
}

fn span(pts: &[(f64, f64)]) -> f64 {
    match (pts.first(), pts.last()) {
        (Some(a), Some(b)) => (b.0 - a.0).max(1.0),
        _ => 1.0,
    }
}

/// Drift (s) over the whole span of `pts` (sorted by `t`) if the line had
/// slope `slope`. The residuals `r − slope·t` are split into runs at
/// offset jumps (> 50 ms: ads, cuts); within each run of ≥ 10 points the
/// median offset of its last fifth minus its first fifth gives the run's
/// drift rate; the length-weighted rate is extrapolated to the full span.
/// Robust to a slope bias of the fit and to piecewise offsets. None
/// without a usable run.
pub fn line_drift(pts: &[(f64, f64)], slope: f64) -> Option<f64> {
    let ys: Vec<f64> = pts.iter().map(|&(t, r)| r - slope * t).collect();
    // Runs of consecutive points whose offset stays near the run median
    // (outliers are skipped, a lasting change starts a new run).
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for i in 0..pts.len() {
        let placed = runs.last_mut().is_some_and(|run| {
            let tail: Vec<f64> = run.iter().rev().take(5).map(|&j| ys[j]).collect();
            if (ys[i] - median(&tail)).abs() <= 0.05 {
                run.push(i);
                true
            } else {
                false
            }
        });
        if !placed {
            runs.push(vec![i]);
        }
    }
    // A lasting sub-frame step (a whole-frame cut leaves a residual of up
    // to half a frame, ±10.7 ms, that changes at every edit) is not drift:
    // split the runs there too, or the first-vs-last-fifth rule reads a
    // 5.5 ms step as a 4 ppm speed.
    let runs: Vec<Vec<usize>> = runs
        .into_iter()
        .flat_map(|r| split_at_steps(r, pts, &ys))
        .collect();
    let (mut rate_len, mut len) = (0.0, 0.0);
    for run in runs.iter().filter(|r| r.len() >= 10) {
        let k = (run.len() / 5).max(2);
        let med = |q: &[usize]| -> (f64, f64) {
            let t: Vec<f64> = q.iter().map(|&j| pts[j].0).collect();
            let y: Vec<f64> = q.iter().map(|&j| ys[j]).collect();
            (median(&t), median(&y))
        };
        let (t0, y0) = med(&run[..k]);
        let (t1, y1) = med(&run[run.len() - k..]);
        let l = pts[*run.last().unwrap()].0 - pts[run[0]].0;
        if t1 - t0 < 1.0 {
            continue;
        }
        rate_len += (y1 - y0) / (t1 - t0) * l;
        len += l;
    }
    (len > 0.0).then(|| rate_len / len * span(pts))
}

/// Smallest offset step (s) between the medians of the [`STEP_WIN`]
/// anchors before and after a point that counts as a step, plus
/// [`STEP_RATE`] × the time between them (a real drift grows smoothly).
const STEP_MIN: f64 = 0.001;
const STEP_RATE: f64 = 2e-5;
const STEP_WIN: usize = 5;

/// Splits a run of point indices at abrupt lasting offset steps
/// (recursively at the largest one).
fn split_at_steps(run: Vec<usize>, pts: &[(f64, f64)], ys: &[f64]) -> Vec<Vec<usize>> {
    let w = STEP_WIN;
    if run.len() < 2 * w + 1 {
        return vec![run];
    }
    let mut best: Option<(usize, f64)> = None;
    for i in w..=run.len() - w {
        let before: Vec<f64> = run[i - w..i].iter().map(|&j| ys[j]).collect();
        let after: Vec<f64> = run[i..i + w].iter().map(|&j| ys[j]).collect();
        let step = (median(&after) - median(&before)).abs();
        let dt = pts[run[i]].0 - pts[run[i - 1]].0;
        let excess = step - (STEP_MIN + STEP_RATE * dt.max(0.0));
        if excess > 0.0 && best.is_none_or(|b| excess > b.1) {
            best = Some((i, excess));
        }
    }
    match best {
        Some((i, _)) => {
            let tail = run[i..].to_vec();
            let mut out = split_at_steps(run[..i].to_vec(), pts, ys);
            out.extend(split_at_steps(tail, pts, ys));
            out
        }
        None => vec![run],
    }
}

/// Relative standard error of a slope fitted to `pts` (`ref` vs `dub`):
/// robust residual spread over the spread of `dub` times.
pub fn slope_sigma(pts: &[(f64, f64)], slope: f64) -> f64 {
    if pts.len() < 3 {
        return f64::INFINITY;
    }
    let ys: Vec<f64> = pts.iter().map(|&(t, r)| r - slope * t).collect();
    let mu = median(&ys);
    let dev: Vec<f64> = ys.iter().map(|y| (y - mu).abs()).collect();
    let sd_r = 1.4826 * median(&dev);
    let tm = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
    let sd_t = (pts.iter().map(|p| (p.0 - tm).powi(2)).sum::<f64>() / pts.len() as f64).sqrt();
    sd_r.max(2e-4) / (sd_t.max(1.0) * (pts.len() as f64).sqrt())
}

/// Snaps a per-segment slope to the nearest exact candidate (fps or ±5 %
/// ratio) within `tol` (relative). Returns the candidate.
pub fn snap_exact(measured: f64, tol: f64) -> Option<&'static StandardRatio> {
    all_ratios()
        .filter(|r| ((r.value - measured) / r.value).abs() < tol)
        .min_by(|a, b| {
            (a.value - measured)
                .abs()
                .total_cmp(&(b.value - measured).abs())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theil_sen_ignores_offset_jumps() {
        // Two segments with slope 1.001 and a +30 s jump half way.
        let pts: Vec<(f64, f64)> = (0..200)
            .map(|i| {
                let x = i as f64 * 4.0;
                (x, 1.001 * x + if i >= 100 { 30.0 } else { 0.0 })
            })
            .collect();
        let s = theil_sen(&pts, 60.0, 2e-5).unwrap();
        assert!((s - 1.001).abs() < 1e-9, "{s}");
    }

    #[test]
    fn drift_rule_ignores_jumps_and_sees_real_drift() {
        // 6600 s, an ad cut (+30 s jump) half way, 1 ms anchor jitter.
        let mk = |slope: f64| -> Vec<(f64, f64)> {
            (0..1650)
                .map(|i| {
                    let t = i as f64 * 4.0;
                    let j = ((i * 7919) % 11) as f64 * 1e-4 - 5e-4;
                    (t, slope * t + if t > 3300.0 { 30.0 } else { 0.0 } + j)
                })
                .collect()
        };
        let p = SyncParams::default();
        // Exactly speed 1: no drift, Same, whatever a biased fit says.
        let pts = mk(1.0);
        assert!(line_drift(&pts, 1.0).unwrap().abs() < 1e-3);
        assert_eq!(snap_drift(1.000_001, &p, &pts, 1e-9).0, SpeedKind::Same);
        // A real 1e-6 drift (6.6 ms over the film): the measured ratio.
        let pts = mk(1.000_001);
        let d = line_drift(&pts, 1.0).unwrap();
        assert!((d - 0.0066).abs() < 1e-3, "{d}");
        assert_eq!(
            snap_drift(1.000_001, &p, &pts, 1e-9).0,
            SpeedKind::NonStandard
        );
    }

    #[test]
    fn drift_rule_ignores_sub_frame_steps() {
        // A same-fps fit of a 1423 s episode: +5.67 ms before a cut at
        // 700 s, +0.17 ms after (whole-frame residuals), 13 µs jitter.
        let pts: Vec<(f64, f64)> = (0..356)
            .map(|i| {
                let t = 8.0 + i as f64 * 4.0;
                let j = ((i * 7919) % 11) as f64 * 2.6e-6 - 1.3e-5;
                (t, t + if t < 700.0 { 0.005_667 } else { 0.000_167 } + j)
            })
            .collect();
        let p = SyncParams::default();
        assert!(line_drift(&pts, 1.0).unwrap().abs() < 5e-4);
        let measured = theil_sen(&pts, 60.0, 2e-5).unwrap();
        assert_eq!(snap_drift(measured, &p, &pts, 1e-9).0, SpeedKind::Same);
    }

    /// A frame-copy output of a 43 ppm dub: 32 ms frame corrections keep
    /// a sawtooth within ±20 ms. The default rule reads the slopes between
    /// the steps as a speed; the QC's wider snap drift reads speed 1.
    #[test]
    fn wider_snap_drift_reads_a_sawtooth_as_speed_one() {
        let pts: Vec<(f64, f64)> = (0..600)
            .map(|i| {
                let t = i as f64 * 4.0;
                let raw = t * 42.7e-6;
                (t, t + raw - 0.032 * ((raw + 0.016) / 0.032).floor())
            })
            .collect();
        let measured = theil_sen(&pts, 60.0, 2e-5).unwrap();
        let p = SyncParams::default();
        assert_eq!(
            snap_drift(measured, &p, &pts, 1e-9).0,
            SpeedKind::NonStandard
        );
        let wide = SyncParams {
            max_snap_drift_secs: Some(0.25),
            ..SyncParams::default()
        };
        assert_eq!(snap_drift(measured, &wide, &pts, 1e-9).0, SpeedKind::Same);
    }

    #[test]
    fn snapping() {
        let p = SyncParams::default();
        assert_eq!(snap(1.000_01, &p).0, SpeedKind::Same);
        let (k, v, n) = snap(1.042_71, &p);
        assert_eq!((k, n.as_deref()), (SpeedKind::Standard, Some("25/23.976")));
        assert!((v - 25.0 * 1001.0 / 24000.0).abs() < 1e-12);
        assert_eq!(snap(1.02, &p).0, SpeedKind::NonStandard);
        assert_eq!(snap(0.959_04, &p).2.as_deref(), Some("23.976/25"));
    }
}
