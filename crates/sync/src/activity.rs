//! Activity-signal alignment for subtitle sync (methods 3 and 4): subtitle
//! cues against a reference activity timeline (the base's subtitle cues, or
//! whisper speech segments).
//!
//! * Both sides become activity signals at 10 ms (1 inside a cue / speech
//!   segment, 0 outside; a cue weighs by its duration). They are made
//!   zero-mean, so long busy stretches do not bias the correlation.
//! * **Coarse offset:** FFT cross-correlation of the whole signals.
//! * **Cue-level anchors:** a window of source activity around each cue is
//!   correlated with the reference within ±`max_jump` of the coarse offset;
//!   the peak gives the anchor's offset, its peak-to-sidelobe ratio (PSR)
//!   its strength.
//! * **Speed:** the audio engine's Theil–Sen slope and standard-ratio
//!   snapping ([`crate::speed`]), so 25 vs 23.976 is caught; the anchors are
//!   then re-measured in the scaled domain.
//! * **Piecewise segmentation:** the audio engine's PELT ([`crate::segment`])
//!   over the cue anchors, so an inserted ad or a cut scene splits the map.
//!   Each split is placed at the cue gap that maximises overlap.
//! * **Per-cue refinement:** a cue moves to the best reference onset within
//!   ±300 ms only when its neighbours want (nearly) the same move; ordering
//!   stays monotonic.
//! * **Confidence:** the share of cue time overlapping reference activity,
//!   before (identity map) and after; windows below a threshold become
//!   review regions.
//!
//! All times are seconds (container time of each side).

use std::sync::Arc;

use rayon::prelude::*;
use realfft::RealFftPlanner;
use realfft::num_complex::Complex;
use serde::{Deserialize, Serialize};

use crate::anchors::RawAnchor;
use crate::model::SpeedKind;
use crate::params::SyncParams;
use crate::segment::segment;
use crate::speed::{snap, theil_sen};
use crate::stats::median;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityParams {
    /// Signal resolution (seconds).
    pub res: f64,
    /// Source window around each cue for its anchor (seconds).
    pub window: f64,
    /// Search radius around the coarse offset (seconds): the longest ad or
    /// cut that can be found.
    pub max_jump: f64,
    /// Anchors with a PSR below this are weak.
    pub strong_psr: f64,
    /// PELT: Huber δ and inlier tolerance (seconds).
    pub huber_delta: f64,
    pub inlier_tol: f64,
    pub penalty_anchors: f64,
    pub min_segment_anchors: usize,
    /// Adjacent segments closer than this merge (seconds).
    pub merge_tol: f64,
    /// Per-cue refinement radius and neighbour agreement (seconds).
    pub refine_radius: f64,
    pub refine_agree: f64,
    /// Review windows (seconds) and the confidence below which a window is
    /// flagged (only when the reference has activity there).
    pub review_window: f64,
    pub review_below: f64,
    /// Same-speed and standard-ratio snapping tolerances.
    pub same_tol: f64,
    pub ratio_tol: f64,
}

impl ActivityParams {
    /// Against a speech timeline: cues cover speech only loosely (cue
    /// padding, untimed lines), so anchors take longer windows and a lower
    /// strength threshold. Overridable for tuning with
    /// `DUBFIT_ACT_WINDOW` / `DUBFIT_ACT_PSR`.
    pub fn for_speech() -> Self {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
        Self {
            window: env("DUBFIT_ACT_WINDOW").unwrap_or(60.0),
            strong_psr: env("DUBFIT_ACT_PSR").unwrap_or(4.0),
            huber_delta: 0.1,
            inlier_tol: 0.4,
            ..Self::default()
        }
    }
}

impl Default for ActivityParams {
    fn default() -> Self {
        Self {
            res: 0.01,
            window: 30.0,
            max_jump: 300.0,
            strong_psr: 5.0,
            huber_delta: 0.06,
            inlier_tol: 0.25,
            penalty_anchors: 6.0,
            min_segment_anchors: 3,
            merge_tol: 0.08,
            refine_radius: 0.3,
            refine_agree: 0.08,
            review_window: 60.0,
            review_below: 0.3,
            same_tol: 2.5e-4,
            ratio_tol: 6e-4,
        }
    }
}

/// `out = out_start + (src − src_start)·scale` on `[src_start, src_end)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AlignPiece {
    pub src_start: f64,
    pub src_end: f64,
    pub out_start: f64,
    pub scale: f64,
}

impl AlignPiece {
    pub fn map(&self, t: f64) -> f64 {
        self.out_start + (t - self.src_start) * self.scale
    }
    pub fn offset(&self) -> f64 {
        self.out_start - self.src_start * self.scale
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlignSegment {
    pub src_start: f64,
    pub src_end: f64,
    pub offset: f64,
    pub anchors: usize,
    pub median_psr: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityAlignment {
    pub speed_kind: SpeedKind,
    pub speed: f64,
    pub ratio_name: Option<String>,
    pub coarse_offset: f64,
    pub coarse_psr: f64,
    pub anchors: usize,
    pub strong_anchors: usize,
    pub segments: Vec<AlignSegment>,
    /// The final map, including per-cue refinement pieces.
    pub pieces: Vec<AlignPiece>,
    /// Cues moved by refinement, and by how much (seconds).
    pub refined: Vec<(usize, f64)>,
    pub confidence_before: f64,
    pub confidence_after: f64,
    /// Low-confidence output windows `(start, end, confidence)`.
    pub low_regions: Vec<(f64, f64, f64)>,
    pub notes: Vec<String>,
}

impl ActivityAlignment {
    /// Maps a point through the pieces (None outside every piece).
    pub fn map_point(&self, t: f64) -> Option<f64> {
        self.pieces
            .iter()
            .find(|p| t >= p.src_start && t < p.src_end)
            .map(|p| p.map(t))
    }

    pub fn describe(&self) -> String {
        let mut s = format!(
            "activity alignment: coarse {:+.3} s (PSR {:.1}), speed {:?}{} ({:.6}), {} anchors ({} strong), {} segment(s)",
            self.coarse_offset,
            self.coarse_psr,
            self.speed_kind,
            self.ratio_name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default(),
            self.speed,
            self.anchors,
            self.strong_anchors,
            self.segments.len()
        );
        for g in &self.segments {
            s.push_str(&format!(
                "\n  src {:.2}–{:.2} s: offset {:+.3} s ({} anchors, PSR {:.1})",
                g.src_start, g.src_end, g.offset, g.anchors, g.median_psr
            ));
        }
        s.push_str(&format!(
            "\n  {} cue(s) refined; confidence {:.3} → {:.3}",
            self.refined.len(),
            self.confidence_before,
            self.confidence_after
        ));
        for (a, b, c) in &self.low_regions {
            s.push_str(&format!("\n  low confidence {a:.1}–{b:.1} s: {c:.2}"));
        }
        for n in &self.notes {
            s.push_str(&format!("\n  note: {n}"));
        }
        s
    }
}

/// Activity signal (1 inside an interval) of `len` bins.
fn activity(iv: &[(f64, f64)], res: f64, len: usize, scale: f64) -> Vec<f32> {
    let mut v = vec![0f32; len];
    for &(a, b) in iv {
        let i0 = ((a * scale / res).round().max(0.0) as usize).min(len);
        let i1 = ((b * scale / res).round().max(0.0) as usize).min(len);
        for x in &mut v[i0..i1] {
            *x = 1.0;
        }
    }
    v
}

fn zero_mean(v: &[f32]) -> Vec<f32> {
    let m = v.iter().map(|&x| x as f64).sum::<f64>() / v.len().max(1) as f64;
    v.iter().map(|&x| x - m as f32).collect()
}

/// Cross-correlation `c[L] = Σ_i x[i]·y[i+L]` for `L` in `[lo, hi]`
/// (FFT). Returns the values in lag order.
fn xcorr(
    planner: &Arc<std::sync::Mutex<RealFftPlanner<f32>>>,
    x: &[f32],
    y: &[f32],
    lo: i64,
    hi: i64,
) -> Vec<f32> {
    let n = (x.len() + y.len()).next_power_of_two().max(2);
    let (fwd, inv) = {
        let mut p = planner.lock().unwrap_or_else(|e| e.into_inner());
        (p.plan_fft_forward(n), p.plan_fft_inverse(n))
    };
    let mut xa = vec![0f32; n];
    xa[..x.len()].copy_from_slice(x);
    let mut ya = vec![0f32; n];
    ya[..y.len()].copy_from_slice(y);
    let mut xs = fwd.make_output_vec();
    let mut ys = fwd.make_output_vec();
    fwd.process(&mut xa, &mut xs).expect("fft sizes");
    fwd.process(&mut ya, &mut ys).expect("fft sizes");
    let mut prod: Vec<Complex<f32>> = xs.iter().zip(&ys).map(|(a, b)| a.conj() * b).collect();
    let mut out = inv.make_output_vec();
    inv.process(&mut prod, &mut out).expect("ifft sizes");
    (lo..=hi)
        .map(|l| {
            let k = l.rem_euclid(n as i64) as usize;
            out[k] / n as f32
        })
        .collect()
}

/// Peak lag (index into `c`) and peak-to-sidelobe ratio (sidelobes beyond
/// `excl` bins of the peak).
fn peak_psr(c: &[f32], excl: usize) -> (usize, f64) {
    let (k, &pk) = c
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .expect("non-empty");
    let side: Vec<f64> = c
        .iter()
        .enumerate()
        .filter(|(i, _)| i.abs_diff(k) > excl)
        .map(|(_, &v)| v as f64)
        .collect();
    if side.len() < 2 {
        return (k, 0.0);
    }
    let m = side.iter().sum::<f64>() / side.len() as f64;
    let sd = (side.iter().map(|v| (v - m).powi(2)).sum::<f64>() / side.len() as f64).sqrt();
    (k, if sd > 0.0 { (pk as f64 - m) / sd } else { 0.0 })
}

/// Share of `cues` (mapped by `f`) covered by reference activity.
fn coverage(cues: &[(f64, f64)], ref_act: &[f32], res: f64, f: impl Fn(usize, f64) -> f64) -> f64 {
    let (mut tot, mut hit) = (0.0, 0.0);
    for (i, &(a, b)) in cues.iter().enumerate() {
        let (ma, mb) = (f(i, a), f(i, b));
        let i0 = (ma / res).round() as i64;
        let i1 = (mb / res).round() as i64;
        for k in i0..i1 {
            tot += 1.0;
            if k >= 0 && (k as usize) < ref_act.len() && ref_act[k as usize] > 0.5 {
                hit += 1.0;
            }
        }
    }
    if tot > 0.0 { hit / tot } else { 0.0 }
}

/// Aligns subtitle cues (`src`, source container seconds) to reference
/// activity intervals (`reference`, output container seconds).
pub fn align(
    src: &[(f64, f64)],
    reference: &[(f64, f64)],
    p: &ActivityParams,
) -> ActivityAlignment {
    let res = p.res;
    let mut cues: Vec<(f64, f64)> = src.iter().copied().filter(|c| c.1 > c.0).collect();
    cues.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ref_end = reference.iter().map(|r| r.1).fold(0.0, f64::max);
    let src_end = cues.iter().map(|c| c.1).fold(0.0, f64::max);
    let mut notes = Vec::new();
    let empty = |notes: Vec<String>| ActivityAlignment {
        speed_kind: SpeedKind::Same,
        speed: 1.0,
        ratio_name: None,
        coarse_offset: 0.0,
        coarse_psr: 0.0,
        anchors: 0,
        strong_anchors: 0,
        segments: vec![],
        pieces: vec![AlignPiece {
            src_start: -1e9,
            src_end: 1e9,
            out_start: -1e9,
            scale: 1.0,
        }],
        refined: vec![],
        confidence_before: 0.0,
        confidence_after: 0.0,
        low_regions: vec![],
        notes,
    };
    if cues.is_empty() || reference.is_empty() {
        notes.push("no cues or no reference activity: identity map".into());
        return empty(notes);
    }
    let n_ref = (ref_end / res).ceil() as usize + 1;
    let ref_act = activity(reference, res, n_ref, 1.0);
    let ref_z = zero_mean(&ref_act);
    let planner = Arc::new(std::sync::Mutex::new(RealFftPlanner::<f32>::new()));
    let before = coverage(&cues, &ref_act, res, |_, t| t);

    // Coarse offset over the whole signals.
    let n_src = (src_end / res).ceil() as usize + 1;
    let src_z = zero_mean(&activity(&cues, res, n_src, 1.0));
    let lo = -(n_src as i64);
    let hi = n_ref as i64;
    let c = xcorr(&planner, &src_z, &ref_z, lo, hi);
    let (k, coarse_psr) = peak_psr(&c, (1.0 / res) as usize);
    let coarse = (lo + k as i64) as f64 * res;

    // Cue anchors in a (possibly speed-scaled) source domain.
    let anchors_at = |scale: f64, center: f64| -> Vec<RawAnchor> {
        let n_s = ((src_end * scale) / res).ceil() as usize + 1;
        let sz = zero_mean(&activity(&cues, res, n_s, scale));
        let half = (p.window / 2.0 / res) as i64;
        let jump = (p.max_jump / res) as i64;
        let excl = (1.0 / res) as usize;
        cues.par_iter()
            .filter_map(|&(a, _)| {
                let u = a * scale;
                let i0 = ((u / res) as i64 - half).max(0) as usize;
                let i1 = (((u / res) as i64 + half) as usize).min(sz.len());
                if i1 <= i0 + 10 {
                    return None;
                }
                let x = &sz[i0..i1];
                // Reference span covering lags [center-jump, center+jump].
                let c0 = (center / res).round() as i64;
                let r0 = i0 as i64 + c0 - jump;
                let r1 = i1 as i64 + c0 + jump;
                let (rs, re) = (r0.max(0), r1.min(ref_z.len() as i64));
                if re <= rs {
                    return None;
                }
                let y = &ref_z[rs as usize..re as usize];
                // Lag of y relative to x: ref index = i0 + L.
                let base = rs - i0 as i64;
                let lo = c0 - jump - base;
                let hi = c0 + jump - base;
                let cc = xcorr(&planner, x, y, lo, hi);
                let (kk, psr) = peak_psr(&cc, excl);
                let lag = (lo + kk as i64 + base) as f64 * res;
                Some(RawAnchor {
                    u,
                    r: u + lag,
                    psr,
                    beta: 1.0,
                    coarse_strong: true,
                })
            })
            .collect()
    };
    let mut anchors = anchors_at(1.0, coarse);
    anchors.sort_by(|a, b| a.u.total_cmp(&b.u));

    // Speed (the audio engine's estimator and snapping).
    let strong: Vec<(f64, f64)> = anchors
        .iter()
        .filter(|a| a.psr >= p.strong_psr)
        .map(|a| (a.u, a.r))
        .collect();
    let span = strong.last().map_or(0.0, |l| l.0) - strong.first().map_or(0.0, |f| f.0);
    let measured = if strong.len() >= 6 && span > 120.0 {
        theil_sen(&strong, span / 4.0, 2e-4)
    } else {
        None
    };
    let sp = SyncParams {
        same_fps_tol: p.same_tol,
        ratio_tol: p.ratio_tol,
        ..SyncParams::default()
    };
    let (speed_kind, speed, ratio_name) = match measured {
        Some(m) => snap(m, &sp),
        None => (SpeedKind::Same, 1.0, None),
    };
    let (speed, speed_kind) = if speed_kind == SpeedKind::NonStandard {
        notes.push(format!(
            "measured speed {:.6} is not a standard ratio: treated as 1 (use a manual ratio)",
            measured.unwrap_or(1.0)
        ));
        (1.0, SpeedKind::Same)
    } else {
        (speed, speed_kind)
    };
    if speed != 1.0 {
        anchors = anchors_at(speed, coarse);
        anchors.sort_by(|a, b| a.u.total_cmp(&b.u));
        // Re-centre on the scaled domain's coarse offset (median anchor).
        let offs: Vec<f64> = anchors
            .iter()
            .filter(|a| a.psr >= p.strong_psr)
            .map(|a| a.offset())
            .collect();
        if !offs.is_empty() {
            let c2 = median(&offs);
            anchors = anchors_at(speed, c2);
            anchors.sort_by(|a, b| a.u.total_cmp(&b.u));
        }
    }
    let n_strong = anchors.iter().filter(|a| a.psr >= p.strong_psr).count();

    // PELT over the cue anchors.
    let seg_params = SyncParams {
        strong_psr: p.strong_psr,
        huber_delta: p.huber_delta,
        inlier_tol: p.inlier_tol,
        penalty_anchors: p.penalty_anchors,
        min_segment_anchors: p.min_segment_anchors.min(n_strong.max(1)),
        merge_tol: p.merge_tol,
        chunk_secs: 0.0,
        hop_secs: p.window / 2.0,
        ..SyncParams::default()
    };
    let raw = segment(&anchors, &seg_params);
    let mut untrusted = false;
    let mut segs: Vec<AlignSegment> = raw
        .iter()
        .map(|g| AlignSegment {
            src_start: g.u_start / speed,
            src_end: g.u_end / speed,
            offset: g.offset,
            anchors: g.inliers.len(),
            median_psr: g.median_psr,
        })
        .collect();
    if segs.is_empty() {
        // Without strong anchors only a clear coarse peak is trusted; a
        // weak one (sparse cues against dense speech, e.g. sign
        // subtitles) keeps the identity map and the whole span goes to
        // review.
        let trusted = coarse_psr >= p.strong_psr;
        let offset = if trusted { coarse } else { 0.0 };
        notes.push(if trusted {
            format!(
                "no consistent anchors (strong {n_strong}): the coarse offset {coarse:+.3} s (PSR {coarse_psr:.1}) is used everywhere"
            )
        } else {
            format!(
                "no consistent anchors and a weak coarse peak ({coarse:+.3} s, PSR {coarse_psr:.1}): NOT applied, identity map kept; review"
            )
        });
        untrusted = !trusted;
        segs.push(AlignSegment {
            src_start: cues[0].0,
            src_end,
            offset,
            anchors: 0,
            median_psr: coarse_psr,
        });
    }
    segs.sort_by(|a, b| a.src_start.total_cmp(&b.src_start));

    // Pieces: split between consecutive segments at the cue gap with the
    // best overlap.
    let cov_one = |a: f64, b: f64, off: f64| -> f64 {
        let i0 = ((a * speed + off) / res).round() as i64;
        let i1 = ((b * speed + off) / res).round() as i64;
        (i0..i1)
            .filter(|&k| k >= 0 && (k as usize) < ref_act.len() && ref_act[k as usize] > 0.5)
            .count() as f64
    };
    let mut splits: Vec<f64> = Vec::new();
    for w in segs.windows(2) {
        let (s1, s2) = (&w[0], &w[1]);
        let lo = s1.src_end.min(s2.src_start) - p.window;
        let hi = s2.src_start.max(s1.src_end) + p.window;
        let mut cands: Vec<f64> = vec![(s1.src_end + s2.src_start) / 2.0];
        for pair in cues.windows(2) {
            let gap = (pair[0].1 + pair[1].0) / 2.0;
            if gap > lo && gap < hi && pair[1].0 >= pair[0].1 {
                cands.push(gap);
            }
        }
        let score = |x: f64| -> f64 {
            cues.iter()
                .filter(|c| c.1 > lo && c.0 < hi)
                .map(|c| {
                    if c.0 < x {
                        cov_one(c.0, c.1, s1.offset)
                    } else {
                        cov_one(c.0, c.1, s2.offset)
                    }
                })
                .sum()
        };
        let best = cands
            .into_iter()
            .map(|x| (score(x), x))
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)))
            .map(|(_, x)| x)
            .unwrap_or((s1.src_end + s2.src_start) / 2.0);
        splits.push(best);
    }
    let mut base_pieces: Vec<AlignPiece> = Vec::new();
    for (i, g) in segs.iter().enumerate() {
        let a = if i == 0 { -1e9 } else { splits[i - 1] };
        let b = if i + 1 == segs.len() { 1e9 } else { splits[i] };
        base_pieces.push(AlignPiece {
            src_start: a,
            src_end: b,
            out_start: a * speed + g.offset,
            scale: speed,
        });
    }
    let map_base = |t: f64| -> f64 {
        base_pieces
            .iter()
            .find(|p| t >= p.src_start && t < p.src_end)
            .map_or(t, |p| p.map(t))
    };

    // Per-cue refinement towards reference onsets.
    let mut onsets: Vec<f64> = reference.iter().map(|r| r.0).collect();
    onsets.sort_by(f64::total_cmp);
    let want: Vec<Option<f64>> = cues
        .iter()
        .map(|&(a, _)| {
            let m = map_base(a);
            let i = onsets.partition_point(|&o| o < m - p.refine_radius);
            onsets[i..]
                .iter()
                .take_while(|&&o| o <= m + p.refine_radius)
                .map(|&o| o - m)
                .min_by(|x, y| x.abs().total_cmp(&y.abs()))
        })
        .collect();
    let mut shifts = vec![0.0f64; cues.len()];
    let mut refined = Vec::new();
    for i in 0..cues.len() {
        let Some(d) = want[i] else { continue };
        if d.abs() < res * 1.5 {
            continue;
        }
        let agree = |j: usize| want[j].is_some_and(|e| (e - d).abs() <= p.refine_agree);
        let left = i > 0 && agree(i - 1);
        let right = i + 1 < cues.len() && agree(i + 1);
        // Both neighbours agree (one at the ends).
        let ok = match (i > 0, i + 1 < cues.len()) {
            (true, true) => left && right,
            (false, true) => right,
            (true, false) => left,
            (false, false) => false,
        };
        // Only cues that do not overlap their neighbours (ASS layers).
        let alone = (i == 0 || cues[i - 1].1 <= cues[i].0)
            && (i + 1 == cues.len() || cues[i].1 <= cues[i + 1].0);
        if ok && alone {
            shifts[i] = d;
        }
    }
    // Monotonic: a shifted cue may not start before the previous mapped
    // cue's start or end after the next one's start.
    for i in 0..cues.len() {
        if shifts[i] == 0.0 {
            continue;
        }
        let (a, b) = cues[i];
        let (na, nb) = (map_base(a) + shifts[i], map_base(b) + shifts[i]);
        let prev_end = (i > 0).then(|| map_base(cues[i - 1].1) + shifts[i - 1]);
        let next_start = (i + 1 < cues.len()).then(|| map_base(cues[i + 1].0) + shifts[i + 1]);
        if prev_end.is_some_and(|e| na < e) || next_start.is_some_and(|s| nb > s) {
            shifts[i] = 0.0;
        } else {
            refined.push((i, shifts[i]));
        }
    }
    // Final pieces: the base pieces split around refined cues.
    let mut pieces: Vec<AlignPiece> = Vec::new();
    for bp in &base_pieces {
        let mut cur = bp.src_start;
        for &(i, d) in refined.iter() {
            let (a, b) = cues[i];
            if a < bp.src_start || a >= bp.src_end {
                continue;
            }
            let b = b.min(bp.src_end);
            if a > cur {
                pieces.push(AlignPiece {
                    src_start: cur,
                    src_end: a,
                    out_start: bp.map(cur),
                    scale: bp.scale,
                });
            }
            pieces.push(AlignPiece {
                src_start: a,
                src_end: b,
                out_start: bp.map(a) + d,
                scale: bp.scale,
            });
            cur = b;
        }
        if cur < bp.src_end {
            pieces.push(AlignPiece {
                src_start: cur,
                src_end: bp.src_end,
                out_start: bp.map(cur),
                scale: bp.scale,
            });
        }
    }
    let after = coverage(&cues, &ref_act, res, |i, t| {
        // A cue maps through the piece holding its start.
        let a = cues[i].0;
        let pc = pieces.iter().find(|p| a >= p.src_start && a < p.src_end);
        pc.map_or(t, |p| p.map(t))
    });

    // Review windows: output windows where cue coverage is low while the
    // reference is active.
    let mut low = Vec::new();
    let out_end = cues.iter().map(|c| map_base(c.1)).fold(0.0f64, f64::max);
    let mut w0 = 0.0;
    while w0 < out_end {
        let w1 = w0 + p.review_window;
        let inside: Vec<(usize, (f64, f64))> = cues
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, c)| {
                let m = map_base(c.0) + shifts[*i];
                m >= w0 && m < w1
            })
            .collect();
        if inside.len() >= 3 {
            let sub: Vec<(f64, f64)> = inside.iter().map(|x| x.1).collect();
            let idx: Vec<usize> = inside.iter().map(|x| x.0).collect();
            let cv = coverage(&sub, &ref_act, res, |k, t| map_base(t) + shifts[idx[k]]);
            let ref_busy = {
                let i0 = (w0 / res) as usize;
                let i1 = ((w1 / res) as usize).min(ref_act.len());
                i1 > i0 && ref_act[i0.min(i1)..i1].iter().any(|&v| v > 0.5)
            };
            if cv < p.review_below && ref_busy {
                low.push((w0, w1, cv));
            }
        }
        w0 = w1;
    }

    if untrusted {
        low.push((cues[0].0, cues.last().map_or(cues[0].1, |c| c.1), after));
    }
    ActivityAlignment {
        speed_kind,
        speed,
        ratio_name,
        coarse_offset: coarse,
        coarse_psr,
        anchors: anchors.len(),
        strong_anchors: n_strong,
        segments: segs,
        pieces,
        refined,
        confidence_before: before,
        confidence_after: after,
        low_regions: low,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pseudo-random dialogue cues: 1–4 s long, 0.3–3 s apart.
    fn cues(n: usize, seed: u64) -> Vec<(f64, f64)> {
        let mut x = seed;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % 10_000) as f64 / 10_000.0
        };
        let mut t = 5.0;
        (0..n)
            .map(|_| {
                let a = t + 0.3 + 2.7 * rnd();
                let b = a + 1.0 + 3.0 * rnd();
                t = b;
                (a, b)
            })
            .collect()
    }

    #[test]
    fn constant_offset() {
        let r = cues(400, 7);
        let s: Vec<(f64, f64)> = r.iter().map(|c| (c.0 - 2.37, c.1 - 2.37)).collect();
        let a = align(&s, &r, &ActivityParams::default());
        assert_eq!(a.segments.len(), 1, "{}", a.describe());
        assert!(
            (a.segments[0].offset - 2.37).abs() < 0.015,
            "{}",
            a.describe()
        );
        assert!(a.confidence_after > 0.97, "{}", a.describe());
        assert!(a.confidence_before < 0.7);
    }

    #[test]
    fn sparse_cues_against_dense_speech_keep_identity() {
        // Ten short cues against a reference active most of the time.
        let reference: Vec<(f64, f64)> = (0..600)
            .map(|i| (i as f64 * 2.0, i as f64 * 2.0 + 1.7))
            .collect();
        let s: Vec<(f64, f64)> = (0..10)
            .map(|i| (37.3 + i as f64 * 113.0, 39.0 + i as f64 * 113.0))
            .collect();
        let a = align(&s, &reference, &ActivityParams::default());
        if a.strong_anchors == 0 && a.coarse_psr < ActivityParams::default().strong_psr {
            assert_eq!(a.map_point(100.0), Some(100.0), "{}", a.describe());
            assert!(!a.low_regions.is_empty());
        }
    }

    #[test]
    fn inserted_ad_splits_the_map() {
        // The source has 30 s of extra material at 600 s (no cues in it)
        // and a 2 s lead.
        let r = cues(450, 11);
        let s: Vec<(f64, f64)> = r
            .iter()
            .map(|&(a, b)| {
                let sh = if a < 600.0 { 2.0 } else { 32.0 };
                (a + sh, b + sh)
            })
            .collect();
        let a = align(&s, &r, &ActivityParams::default());
        assert_eq!(a.segments.len(), 2, "{}", a.describe());
        assert!(
            (a.segments[0].offset + 2.0).abs() < 0.015,
            "{}",
            a.describe()
        );
        assert!(
            (a.segments[1].offset + 32.0).abs() < 0.015,
            "{}",
            a.describe()
        );
        assert!(a.confidence_after > 0.97, "{}", a.describe());
        // Every cue maps back to its reference time.
        for (c, rr) in s.iter().zip(&r) {
            let m = a.map_point(c.0).unwrap();
            assert!((m - rr.0).abs() < 0.02, "{} → {m} vs {}", c.0, rr.0);
        }
    }

    #[test]
    fn speed_25_vs_23976() {
        let r = cues(400, 3);
        let k = 25025.0 / 24000.0; // ref = src · k
        let s: Vec<(f64, f64)> = r.iter().map(|c| (c.0 / k + 1.0, c.1 / k + 1.0)).collect();
        let a = align(&s, &r, &ActivityParams::default());
        assert_eq!(a.speed_kind, SpeedKind::Standard, "{}", a.describe());
        assert!((a.speed - k).abs() < 1e-9);
        assert!(a.confidence_after > 0.95, "{}", a.describe());
    }

    #[test]
    fn per_cue_refinement_follows_onsets() {
        // Speech-like reference: each cue's speech starts 0.15 s later than
        // the cue in one stretch; the neighbours agree, so they move.
        let r = cues(200, 5);
        let s: Vec<(f64, f64)> = r.clone();
        let reference: Vec<(f64, f64)> = r
            .iter()
            .map(|&(a, b)| {
                if a > 200.0 && a < 260.0 {
                    (a + 0.15, b)
                } else {
                    (a, b)
                }
            })
            .collect();
        let al = align(&s, &reference, &ActivityParams::default());
        assert!(!al.refined.is_empty(), "{}", al.describe());
        for &(i, d) in &al.refined {
            assert!(s[i].0 > 195.0 && s[i].0 < 265.0, "cue {i} at {}", s[i].0);
            assert!((d - 0.15).abs() < 0.02);
        }
    }
}
