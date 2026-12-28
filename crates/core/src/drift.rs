//! Small-drift frame copy in the session: every whole-frame correction is
//! moved to the quietest point of the dub inside its window, with up to
//! [`edl::drift::QUIET_POINTS`] quiet points offered on its review item.

use edl::drift::{FrameCopyModel, QUIET_POINTS, QUIET_SPACING_SECS, fix_review};
use edl::{Edl, ReviewItem, Samples};
use patch::PcmSource;

/// The picked frame-copy plan of an analysis, if any.
pub fn frame_copy_plan(a: Option<&project::Analysis>) -> Option<&edl::DriftPlans> {
    a.and_then(|a| a.drift.as_deref())
        .filter(|p| p.is_frame_copy())
}

/// Sync parameters for checking a render of the fit: a frame-copy drift fit
/// is analysed at speed 1.
pub fn check_params(a: Option<&project::Analysis>) -> sync::SyncParams {
    let mut p = sync::SyncParams::default();
    if frame_copy_plan(a).is_some() {
        p.max_snap_drift_secs = Some(0.25);
    }
    p
}

/// Final-sync limits of a fit: fail above the project's sync tolerance; a
/// frame-copy drift fit passes within its plan's worst.
pub fn check_limits(
    a: Option<&project::Analysis>,
    n: u32,
    rate: u32,
    tolerance_ms: f64,
) -> qc::SyncLimits {
    match frame_copy_plan(a) {
        Some(p) => qc::SyncLimits::frame_copy(n, rate, p.frame_copy.worst_ms, tolerance_ms),
        None => qc::SyncLimits::tolerance(n, rate, tolerance_ms),
    }
}

/// Frames of ±context scored around a point.
const CONTEXT_FRAMES: i64 = 2;
/// Read the dub in blocks of this many frames.
const BLOCK_FRAMES: i64 = 256;

/// Per-frame mean square of the dub (all channels) over output frames
/// `[f0, f1)` at `dub = out + level`.
fn frame_energy(dub: &dyn PcmSource, n: Samples, f0: i64, f1: i64, level: Samples) -> Vec<f64> {
    let ch = dub.channels().max(1);
    let mut out = Vec::with_capacity((f1 - f0).max(0) as usize);
    let mut f = f0;
    while f < f1 {
        let k = BLOCK_FRAMES.min(f1 - f);
        let buf = dub.read(f * n + level, (k * n) as usize);
        for j in 0..k as usize {
            let s = &buf[j * n as usize * ch..((j + 1) * n as usize * ch).min(buf.len())];
            let e =
                s.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / s.len().max(1) as f64;
            out.push(e);
        }
        f += k;
    }
    out
}

/// Quiet points of one window: `(point, quiet seconds)`, quietest first,
/// at least [`QUIET_SPACING_SECS`] apart.
pub fn quiet_points(
    dub: &dyn PcmSource,
    n: Samples,
    rate: u32,
    lo: Samples,
    hi: Samples,
    level: Samples,
) -> Vec<(Samples, Option<f64>)> {
    let (p0, p1) = (lo / n, hi / n);
    let c = CONTEXT_FRAMES;
    let e = frame_energy(dub, n, p0 - c, p1 + c + 1, level);
    let at = |f: i64| e[(f - (p0 - c)) as usize];
    let mut scored: Vec<(f64, i64)> = (p0..=p1)
        .map(|f| ((f - c..f + c).map(at).sum::<f64>(), f))
        .collect();
    scored.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let min = scored.first().map_or(0.0, |x| x.0 / (2 * c) as f64);
    // Quiet: within 12 dB of the quietest frame, or below −60 dBFS.
    let thr = (min * 16.0).max(1e-6);
    let spacing = (QUIET_SPACING_SECS * rate as f64 / n as f64).round() as i64;
    let mut picked: Vec<i64> = Vec::new();
    for &(_, f) in &scored {
        if picked.len() >= QUIET_POINTS {
            break;
        }
        if picked.iter().all(|&g| (g - f).abs() >= spacing) {
            picked.push(f);
        }
    }
    picked
        .into_iter()
        .map(|f| {
            let quiet = |g: i64| g >= p0 - c && g <= p1 + c && at(g) <= thr;
            let (mut a, mut b) = (f, f);
            while quiet(a - 1) {
                a -= 1;
            }
            while quiet(b) {
                b += 1;
            }
            let secs = ((b - a).max(0) * n) as f64 / rate as f64;
            (f * n, Some(secs))
        })
        .collect()
}

/// Moves every correction of `model` to its quietest point, rebuilds its
/// review item with the quiet points and splices the first one into
/// `edl`. Returns notes.
pub fn place_frame_fixes(
    edl: &mut Edl,
    review: &mut [ReviewItem],
    model: &mut FrameCopyModel,
    dub: &dyn PcmSource,
) -> Vec<String> {
    let mut notes = Vec::new();
    let n = model.n;
    for i in 0..model.fixes.len() {
        let f = model.fixes[i].clone();
        let points = quiet_points(dub, n, model.rate, f.lo, f.hi, f.level_before);
        if points.is_empty() {
            continue;
        }
        model.fixes[i].at = points[0].0;
        let (s, e) = f.range(n);
        let items = f.items(points[0].0, n);
        let mut trial = edl.clone();
        if let Err(err) = trial.replace_range(s, Some(e), &items) {
            notes.push(format!(
                "frame correction at {:.3} s kept at its balanced point: {err}",
                f.at as f64 / model.rate as f64
            ));
            model.fixes[i].at = f.at;
            continue;
        }
        *edl = trial;
    }
    model.refresh();
    for f in &model.fixes {
        let points = {
            let mut p = quiet_points(dub, n, model.rate, f.lo, f.hi, f.level_before);
            // The chosen point first (it is the quietest unless a splice
            // failed above).
            p.retain(|x| x.0 != f.at);
            let q = quiet_points(dub, n, model.rate, f.at, f.at, f.level_before)
                .first()
                .and_then(|x| x.1);
            p.insert(0, (f.at, q));
            p.truncate(QUIET_POINTS);
            p
        };
        if let Some(r) = review.iter_mut().find(|r| r.id == f.review) {
            *r = fix_review(f, &points, model);
        }
        notes.push(format!(
            "frame correction in part {} at {:.3} s (worst {:.1} ms)",
            f.part + 1,
            f.at as f64 / model.rate as f64,
            f.worst_ms_at(f.at, n, model.rate as f64)
        ));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 48 kHz dub: noise everywhere except a quiet second at
    /// `quiet_at` seconds.
    struct Synth {
        quiet_at: f64,
    }

    impl PcmSource for Synth {
        fn channels(&self) -> usize {
            1
        }
        fn rate(&self) -> u32 {
            48_000
        }
        fn frames(&self) -> i64 {
            48_000 * 3600
        }
        fn lead(&self) -> i64 {
            0
        }
        fn read_decoded(&self, start: i64, n: usize) -> Vec<f32> {
            (0..n as i64)
                .map(|k| {
                    let s = start + k;
                    let t = s as f64 / 48_000.0;
                    if (t - self.quiet_at).abs() < 0.5 {
                        0.0
                    } else {
                        (((s * 7919) % 1000) as f32 / 1000.0 - 0.5) * 0.3
                    }
                })
                .collect()
        }
    }

    #[test]
    fn frame_fix_moves_to_the_quietest_point() {
        let n = 1536;
        let dub = Synth { quiet_at: 100.0 };
        // Window 60–140 s of output; the dub runs 2 s ahead (level).
        let level = 2 * 48_000 / n * n;
        let lo = 60 * 48_000 / n * n;
        let hi = 140 * 48_000 / n * n;
        let p = quiet_points(&dub, n, 48_000, lo, hi, level);
        assert!(!p.is_empty());
        let t = (p[0].0 + level) as f64 / 48_000.0;
        assert!((t - 100.0).abs() < 0.5, "quietest at dub {t} s");
        let q = p[0].1.unwrap();
        assert!((0.8..=1.1).contains(&q), "quiet {q} s");
        // The others are ≥ 5 s away.
        for x in &p[1..] {
            assert!((x.0 - p[0].0).abs() as f64 / 48_000.0 >= 5.0);
        }
    }
}
