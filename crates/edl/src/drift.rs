//! Small constant drift (tens of ppm): a frame-copy plan next to the full
//! retime.
//!
//! A dub converted with a rounded factor (25 → 23.976 with 0.959 instead
//! of 0.959040959) runs a few tens of ppm off. The full retime re-encodes
//! the whole track once (sync < 1 ms). The frame-copy plan keeps the dub's
//! frames:
//!
//! * Each matched part is mapped around its own centre, so the drift error
//!   is ±half of the part's drift instead of 0…full.
//! * The realised offsets are whole codec frames `L_j = L0 + j·dir·N`; the
//!   frame grid adds at most ½ frame.
//! * Where a part would still exceed the sync limit, one whole frame is
//!   dropped (the dub runs long, R < 1) or one silence frame is inserted
//!   (R > 1) at the fewest points that keep it within the limit. Each such
//!   correction may sit anywhere in its window (both sides within the
//!   limit); the session moves it to the quietest point of the dub there.
//!
//! In output samples `t` the ideal `dub − out` of part k is the line
//! `I(t) = a + b·t` with `b = 1/R − 1`, `a = −offset_k·rate/R`.

use serde::{Deserialize, Serialize};
use sync::MatchMap;

use crate::derive::{DeriveOptions, Derived, Residual, derive, needs_tempo};
use crate::error::EdlError;
use crate::model::{EdlItem, Samples};
use crate::review::{ReviewItem, ReviewKind, ReviewOption};

/// Largest |R − 1| that gets a frame-copy plan (100 ppm).
pub const MAX_FRAME_COPY_DRIFT: f64 = 1e-4;
/// Default sync limit of the plan choice (ms).
pub const DEFAULT_SYNC_LIMIT_MS: f64 = 20.0;
/// Allowed sync limits (ms).
pub const SYNC_LIMIT_RANGE_MS: (f64, f64) = (1.0, 100.0);
/// A ratio matches a rounded conversion within this (0.5 ppm).
const CAUSE_TOL: f64 = 5e-7;
/// Quiet points offered per correction, and their minimum spacing (s).
pub const QUIET_POINTS: usize = 3;
pub const QUIET_SPACING_SECS: f64 = 5.0;

/// The plan choice for a small drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftChoice {
    /// Frame copy when it meets the sync limit, else the retime.
    #[default]
    Auto,
    FrameCopy,
    Retime,
}

impl DriftChoice {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "frame_copy" | "frame-copy" | "framecopy" => Some(Self::FrameCopy),
            "retime" | "full" | "full_retime" => Some(Self::Retime),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::FrameCopy => "frame_copy",
            Self::Retime => "retime",
        }
    }
}

/// What the session asks for.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DriftOptions {
    pub choice: DriftChoice,
    pub sync_limit_ms: f64,
}

impl Default for DriftOptions {
    fn default() -> Self {
        Self {
            choice: DriftChoice::Auto,
            sync_limit_ms: DEFAULT_SYNC_LIMIT_MS,
        }
    }
}

impl DriftOptions {
    /// The limit clamped to the allowed range.
    pub fn limit_ms(&self) -> f64 {
        if self.sync_limit_ms.is_finite() {
            self.sync_limit_ms
                .clamp(SYNC_LIMIT_RANGE_MS.0, SYNC_LIMIT_RANGE_MS.1)
        } else {
            DEFAULT_SYNC_LIMIT_MS
        }
    }
}

/// A rounded conversion factor that explains a ratio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoundedCause {
    /// The factor used (`0.959`).
    pub rounded: String,
    /// The exact factor (`0.959040959`).
    pub exact: String,
    /// "speed corrected 0.959 → 0.959040959 (rounded conversion)".
    pub text: String,
}

/// Names a ratio that is a rounded conversion factor over its exact value
/// (either way round), within 0.5 ppm.
pub fn rounded_cause(r: f64) -> Option<RoundedCause> {
    const PAIRS: &[(f64, &str, f64, &str)] = &[
        (24000.0 / 25025.0, "0.959040959", 0.959, "0.959"),
        (25025.0 / 24000.0, "1.042708333", 1.043, "1.043"),
        (25025.0 / 24000.0, "1.042708333", 1.0427, "1.0427"),
        (25.0 / 24.0, "1.041666667", 1.042, "1.042"),
        (25.0 / 24.0, "1.041666667", 1.0417, "1.0417"),
        (1000.0 / 1001.0, "0.999000999", 0.999, "0.999"),
        (1001.0 / 1000.0, "1.001", 1.001_001_001, "1.001001001"),
        (24000.0 / 1001.0, "23.976023976", 23.976, "23.976"),
    ];
    if !r.is_finite() || (r - 1.0).abs() <= CAUSE_TOL {
        return None;
    }
    for &(exact, exact_s, rounded, rounded_s) in PAIRS {
        let q = rounded / exact;
        if (r - q).abs() <= CAUSE_TOL || (r - 1.0 / q).abs() <= CAUSE_TOL {
            // 1001/1000 is exact; its "rounded" partner is 24/23.976.
            let (used, ex) = if exact_s == "1.001" {
                (exact_s, rounded_s)
            } else {
                (rounded_s, exact_s)
            };
            return Some(RoundedCause {
                rounded: used.into(),
                exact: ex.into(),
                text: format!("speed corrected {used} → {ex} (rounded conversion)"),
            });
        }
    }
    None
}

/// The constant ratio `ref/dub` of a map.
fn ratio_of(map: &MatchMap) -> f64 {
    map.speed.applied
}

/// Whether a map gets a frame-copy plan: one constant speed other than 1
/// within [`MAX_FRAME_COPY_DRIFT`], not a pitch-preserved master, the dub
/// at the reference's rate.
pub fn frame_copy_eligible(map: &MatchMap, o: &DeriveOptions) -> bool {
    let r = ratio_of(map);
    matches!(
        map.speed.kind,
        sync::SpeedKind::Standard | sync::SpeedKind::NonStandard
    ) && !map.is_variable()
        && !needs_tempo(map)
        && o.rate == map.reference.rate
        && (r - 1.0).abs() <= MAX_FRAME_COPY_DRIFT
        && (r - 1.0).abs() > 0.0
        && !map.segments.is_empty()
}

/// One matched part of the frame-copy plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartDrift {
    pub segment: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    /// The drift across the part (before centring), ms.
    pub drift_ms: f64,
    /// The largest error after centring, the grid and the corrections, ms.
    pub worst_ms: f64,
    /// Whole-frame corrections in this part.
    pub fixes: usize,
}

/// The frame-copy plan's numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameCopyPlan {
    pub worst_ms: f64,
    /// The worst sync the corrections were planned for (the limit, or
    /// what whole frames could reach), ms.
    pub reach_ms: f64,
    pub meets_limit: bool,
    pub corrections: usize,
    /// Frames dropped (R < 1) or inserted (R > 1).
    pub drop: bool,
    /// One codec frame, ms.
    pub frame_ms: f64,
    #[serde(default)]
    pub reencoded_secs: Option<f64>,
    #[serde(default)]
    pub percent: Option<f64>,
    pub parts: Vec<PartDrift>,
}

/// The full retime's numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetimePlan {
    /// Ratio `num/den` the dub is resampled by.
    pub num: i64,
    pub den: i64,
    pub worst_ms: f64,
    pub reencoded_secs: f64,
    pub percent: f64,
}

/// Both plans, the choice and the reason (kept with the analysis).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriftPlans {
    /// Measured `ref/dub` ratio.
    pub ratio: f64,
    /// (R − 1) in ppm.
    pub ppm: f64,
    /// Drift over the reference runtime, ms.
    pub drift_ms: f64,
    pub runtime_secs: f64,
    #[serde(default)]
    pub cause: Option<RoundedCause>,
    pub limit_ms: f64,
    /// What was asked (`auto` unless forced).
    pub choice: DriftChoice,
    /// What was used: `frame_copy` or `retime`.
    pub picked: DriftChoice,
    pub reason: String,
    pub frame_copy: FrameCopyPlan,
    pub retime: RetimePlan,
}

impl DriftPlans {
    pub fn is_frame_copy(&self) -> bool {
        self.picked == DriftChoice::FrameCopy
    }

    /// The pick for `choice` and the limit; fills `picked` and `reason`.
    pub fn decide(&mut self) {
        let fc = &self.frame_copy;
        let (picked, reason) = match self.choice {
            DriftChoice::FrameCopy => (
                DriftChoice::FrameCopy,
                format!(
                    "frame copy chosen: worst sync {:.0} ms, {} frame correction(s)",
                    fc.worst_ms, fc.corrections
                ),
            ),
            DriftChoice::Retime => (
                DriftChoice::Retime,
                "full re-encode chosen: sync < 1 ms, the whole track re-encoded once".into(),
            ),
            DriftChoice::Auto if fc.meets_limit => (
                DriftChoice::FrameCopy,
                format!(
                    "frame copy: worst sync {:.0} ms is within the {:.0} ms limit with {} frame correction(s); the full re-encode would re-encode the whole track",
                    fc.worst_ms, self.limit_ms, fc.corrections
                ),
            ),
            DriftChoice::Auto => (
                DriftChoice::Retime,
                format!(
                    "full re-encode: frame copy reaches only {:.0} ms, over the {:.0} ms limit",
                    fc.worst_ms, self.limit_ms
                ),
            ),
        };
        self.picked = picked;
        self.reason = reason;
    }

    /// One line for the analysis summary.
    pub fn summary(&self) -> String {
        format!(
            "small drift {:+.1} ppm ({:.0} ms over {:.0} s){}: frame copy worst {:.1} ms, {} correction(s){}; full re-encode sync < 1 ms; limit {:.0} ms → {}",
            self.ppm,
            self.drift_ms,
            self.runtime_secs,
            self.cause
                .as_ref()
                .map(|c| format!(", {}", c.text))
                .unwrap_or_default(),
            self.frame_copy.worst_ms,
            self.frame_copy.corrections,
            self.frame_copy
                .reencoded_secs
                .map(|s| format!(", {s:.2} s re-encoded"))
                .unwrap_or_default(),
            self.limit_ms,
            self.picked.as_str()
        )
    }
}

/// One frame correction as the session places it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameFix {
    /// Review item id.
    pub review: u32,
    pub part: usize,
    pub segment: usize,
    /// Allowed points `[lo, hi]` (on the grid).
    pub lo: Samples,
    pub hi: Samples,
    /// The current point.
    pub at: Samples,
    /// Level before the point (`dub − out`).
    pub level_before: Samples,
    /// +1: one dub frame dropped; −1: one silence frame inserted.
    pub dir: i64,
    /// The part's ideal line.
    pub a: f64,
    pub b: f64,
    /// The part's worst error without this correction's own (ms).
    pub others_ms: f64,
    /// The part's drift before centring (ms), for the words.
    pub part_drift_ms: f64,
}

impl FrameFix {
    /// The review item's range: the window plus one frame (an inserted
    /// silence frame starts at the point).
    pub fn range(&self, n: Samples) -> (Samples, Samples) {
        (self.lo - n, self.hi + n)
    }

    /// The items over [`range`](Self::range) with the correction at `at`.
    pub fn items(&self, at: Samples, n: Samples) -> Vec<EdlItem> {
        let (s, e) = self.range(n);
        let after = self.level_before + self.dir * n;
        let mut v = vec![EdlItem::Dub {
            out_start: s,
            dub_start: s + self.level_before,
            len: at - s,
            speed: None,
        }];
        if self.dir > 0 {
            v.push(EdlItem::Dub {
                out_start: at,
                dub_start: at + after,
                len: e - at,
                speed: None,
            });
        } else {
            v.push(EdlItem::Silence {
                out_start: at,
                len: n,
            });
            v.push(EdlItem::Dub {
                out_start: at + n,
                dub_start: at + n + after,
                len: e - at - n,
                speed: None,
            });
        }
        v
    }

    /// The part's worst error (ms) with the correction at `at`.
    pub fn worst_ms_at(&self, at: Samples, n: Samples, rate: f64) -> f64 {
        let i = self.a + self.b * at as f64;
        let after = self.level_before + self.dir * n;
        let local = (self.level_before as f64 - i)
            .abs()
            .max((after as f64 - i).abs());
        (local / rate * 1000.0).max(self.others_ms)
    }
}

/// The frame-copy plan's model, kept with the derivation so the session can
/// place the corrections on quiet points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameCopyModel {
    pub n: Samples,
    pub rate: u32,
    pub fixes: Vec<FrameFix>,
    pub plan: FrameCopyPlan,
    /// Per part: (ends' worst error ms) without the corrections.
    pub part_ends_ms: Vec<f64>,
}

impl FrameCopyModel {
    /// Recomputes the parts' and the plan's worst sync from the current
    /// points.
    pub fn refresh(&mut self) {
        let (n, r) = (self.n, self.rate as f64);
        for (k, p) in self.plan.parts.iter_mut().enumerate() {
            let mut w = self.part_ends_ms.get(k).copied().unwrap_or(0.0);
            for f in self.fixes.iter().filter(|f| f.part == k) {
                w = w.max(f.worst_ms_at(f.at, n, r));
            }
            p.worst_ms = w;
        }
        // Each fix's `others_ms`: the part's worst without its own error.
        for i in 0..self.fixes.len() {
            let part = self.fixes[i].part;
            let mut w = self.part_ends_ms.get(part).copied().unwrap_or(0.0);
            for (j, f) in self.fixes.iter().enumerate() {
                if j != i && f.part == part {
                    let ii = f.a + f.b * f.at as f64;
                    let after = f.level_before + f.dir * n;
                    let l = (f.level_before as f64 - ii)
                        .abs()
                        .max((after as f64 - ii).abs());
                    w = w.max(l / r * 1000.0);
                }
            }
            self.fixes[i].others_ms = w;
        }
        self.plan.worst_ms = self
            .plan
            .parts
            .iter()
            .map(|p| p.worst_ms)
            .fold(0.0, f64::max);
    }
}

/// A part's levels: base `l0`, direction and correction points with
/// their windows.
#[derive(Debug, Clone, PartialEq)]
struct Levels {
    l0: Samples,
    dir: i64,
    /// (default point, lo, hi) per correction.
    fixes: Vec<(Samples, Samples, Samples)>,
    worst: f64,
}

/// The fewest corrections that keep `|L − I(t)| ≤ lam` over `[s, e)`
/// (samples), with the best base level; `None` when none is feasible.
fn levels(
    s: Samples,
    e: Samples,
    a: f64,
    b: f64,
    n: Samples,
    lam: f64,
    edge: Samples,
) -> Option<Levels> {
    let i_at = |t: f64| a + b * t;
    let (i0, i1) = (i_at(s as f64), i_at(e as f64));
    let dir: i64 = if b >= 0.0 { 1 } else { -1 };
    let nf = n as f64;
    let span = (i1 - i0).abs();
    let m_max = (span / nf).ceil() as i64 + 2;
    let kmin = ((i0 - lam) / nf).ceil() as i64;
    let kmax = ((i0 + lam) / nf).floor() as i64;
    let t_of = |i: f64| {
        if b.abs() < 1e-15 {
            s as f64
        } else {
            (i - a) / b
        }
    };
    let snap_in = |lo: f64, hi: f64| -> Option<(Samples, Samples)> {
        let lo = ((lo / nf).ceil() as Samples) * n;
        let hi = ((hi / nf).floor() as Samples) * n;
        (lo <= hi).then_some((lo, hi))
    };
    for m in 0..=m_max {
        let mut best: Option<Levels> = None;
        for k in kmin..=kmax {
            let l0 = k * n;
            let lm = l0 + dir * m * n;
            if (lm as f64 - i1).abs() > lam || (l0 as f64 - i0).abs() > lam {
                continue;
            }
            let mut fixes = Vec::new();
            let mut worst = (l0 as f64 - i0).abs().max((lm as f64 - i1).abs());
            let mut ok = true;
            for j in 0..m {
                let lj = (l0 + dir * j * n) as f64;
                let lk = lj + (dir * n) as f64;
                // I(t) must lie within lam of both levels.
                let (ilo, ihi) = (lj.max(lk) - lam, lj.min(lk) + lam);
                if ilo > ihi {
                    ok = false;
                    break;
                }
                let (ta, tb) = (t_of(ilo), t_of(ihi));
                let (ta, tb) = (ta.min(tb), ta.max(tb));
                let lo_lim = (s + edge) as f64;
                let hi_lim = (e - edge - n) as f64;
                let Some((lo, hi)) = snap_in(ta.max(lo_lim), tb.min(hi_lim)) else {
                    ok = false;
                    break;
                };
                // Balanced point: both sides ½ frame.
                let tb_ = t_of(lj + dir as f64 * nf / 2.0);
                let p = (((tb_ / nf).round() as Samples) * n).clamp(lo, hi);
                let ip = i_at(p as f64);
                worst = worst.max((lj - ip).abs()).max((lk - ip).abs());
                fixes.push((p, lo, hi));
            }
            if !ok {
                continue;
            }
            // Windows must not overlap: split at the middle between
            // neighbouring defaults.
            for j in 1..fixes.len() {
                let (p0, _, h0) = fixes[j - 1];
                let (p1, l1, _) = fixes[j];
                if h0 + 2 * n >= l1 {
                    let mid = ((p0 + p1) / 2 / n) * n;
                    fixes[j - 1].2 = (mid - n).max(p0);
                    fixes[j].1 = (mid + n).min(p1);
                }
            }
            if best.as_ref().is_none_or(|b| worst < b.worst) {
                best = Some(Levels {
                    l0,
                    dir,
                    fixes,
                    worst,
                });
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// The frame-copy derivation of a small-drift map with sync limit
/// `limit_ms`: the same-fps EDL, its review items (gaps as usual, one
/// `frame_fix` item per correction), residuals and the model.
pub fn derive_frame_copy(
    map: &MatchMap,
    o: &DeriveOptions,
    limit_ms: f64,
) -> Result<(Derived, FrameCopyModel), EdlError> {
    if !frame_copy_eligible(map, o) {
        return Err(EdlError::Derive(
            "frame copy needs one constant speed within 100 ppm of 1".into(),
        ));
    }
    let big_r = ratio_of(map);
    let rate = o.rate as f64;
    // The dub's own frame grid and length (the options of a retime map
    // are in the resampled domain on a one-sample grid).
    let n = map
        .dub
        .frame_samples
        .ok_or_else(|| EdlError::Derive("dub frame size unknown".into()))?
        .max(1) as Samples;
    let dub_len =
        map.dub
            .frame_count
            .ok_or_else(|| EdlError::Derive("dub frame count unknown".into()))? as Samples
            * n;
    // 1. The flat map: each segment centred at its middle, speed 1.
    let mut flat = map.clone();
    for s in &mut flat.segments {
        let mid = (s.ref_start + s.ref_end) / 2.0;
        let dub_mid = (mid - s.offset) / big_r;
        let off_c = mid - dub_mid;
        s.offset = off_c;
        s.offset_coarse = off_c;
        s.dub_start = s.ref_start - off_c;
        s.dub_end = s.ref_end - off_c;
        s.speed = 1.0;
        s.ratio = None;
        s.measured_speed = None;
    }
    flat.speed.kind = sync::SpeedKind::Same;
    flat.speed.applied = 1.0;
    flat.speed.ratio_name = None;
    let mut so = o.clone();
    so.retime = None;
    so.frame_samples = n as u32;
    so.dub_samples = dub_len;
    let d = derive(&flat, &so)?;

    // 2. Levels per part, over its stretch of the derived EDL.
    let lim0 = limit_ms / 1000.0 * rate;
    let edge = ((rate as Samples).max(16 * n) / n) * n;
    let segs: Vec<(usize, Samples, Samples, f64, f64)> = map
        .segments
        .iter()
        .enumerate()
        .filter_map(|(k, sg)| {
            let s = ((sg.ref_start * rate / n as f64).round() as Samples) * n;
            let e = ((sg.ref_end * rate / n as f64).round() as Samples) * n;
            let s = s.max(0);
            let e = e.min(d.edl.out_len());
            (e > s).then(|| {
                let b = 1.0 / big_r - 1.0;
                let a = -sg.offset * rate / big_r;
                (k, s, e, a, b)
            })
        })
        .collect();
    // The limit the corrections are planned for: grows in 0.5 ms steps
    // until every part is feasible.
    let mut lam = lim0;
    let step = 0.0005 * rate;
    let parts_levels: Vec<Levels> = loop {
        let v: Option<Vec<Levels>> = segs
            .iter()
            .map(|&(_, s, e, a, b)| levels(s, e, a, b, n, lam, edge))
            .collect();
        if let Some(v) = v {
            break v;
        }
        lam += step;
        if lam > lim0 + 2.0 * rate {
            return Err(EdlError::Derive(
                "no frame-copy plan within 2 s of the sync limit".into(),
            ));
        }
    };
    let reach_ms = lam / rate * 1000.0;

    // 3. Rewrite the Dub items piecewise (EDL and review options).
    let lines: Vec<Line> = segs
        .iter()
        .zip(&parts_levels)
        .map(|(&(_, s, e, _, _), lv)| Line {
            s,
            e,
            l0: lv.l0,
            dir: lv.dir,
            points: lv.fixes.iter().map(|f| f.0).collect(),
        })
        .collect();
    let mut out = d.clone();
    let new_items = apply_lines(
        &d.edl.items.iter().cloned().collect::<Vec<_>>(),
        &lines,
        n,
        dub_len,
    );
    out.edl.items = new_items.into_iter().collect();
    out.edl.normalize();
    out.edl.validate()?;
    for it in &mut out.review {
        for opt in &mut it.options {
            if opt.items.iter().any(|x| matches!(x, EdlItem::Dub { .. })) {
                opt.items = apply_lines(&opt.items, &lines, n, dub_len);
            }
        }
    }

    // 4. Residuals at each part's middle; parts; review items.
    out.residuals = segs
        .iter()
        .zip(&parts_levels)
        .zip(&lines)
        .map(|((&(k, s, e, a, b), _), line)| {
            let mid = ((s + e) / 2 / n) * n;
            let lvl = line.level_at(mid, n);
            let ideal = a + b * mid as f64;
            Residual {
                segment: k,
                ideal_samples: ideal,
                realized_samples: lvl,
                error_ms: (lvl as f64 - ideal) / rate * 1000.0,
            }
        })
        .collect();
    let mut parts = Vec::new();
    let mut fixes = Vec::new();
    let mut part_ends_ms = Vec::new();
    let mut next_id = out.review.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    for (pi, (&(k, s, e, a, b), lv)) in segs.iter().zip(&parts_levels).enumerate() {
        let i0 = a + b * s as f64;
        let i1 = a + b * e as f64;
        let lm = lv.l0 + lv.dir * lv.fixes.len() as i64 * n;
        let ends = ((lv.l0 as f64 - i0).abs().max((lm as f64 - i1).abs())) / rate * 1000.0;
        part_ends_ms.push(ends);
        let drift_ms = (i1 - i0).abs() / rate * 1000.0;
        parts.push(PartDrift {
            segment: k,
            start_secs: s as f64 / rate,
            end_secs: e as f64 / rate,
            drift_ms,
            worst_ms: lv.worst / rate * 1000.0,
            fixes: lv.fixes.len(),
        });
        for (j, &(p, lo, hi)) in lv.fixes.iter().enumerate() {
            fixes.push(FrameFix {
                review: next_id,
                part: pi,
                segment: k,
                lo,
                hi,
                at: p,
                level_before: lv.l0 + lv.dir * j as i64 * n,
                dir: lv.dir,
                a,
                b,
                others_ms: 0.0,
                part_drift_ms: drift_ms,
            });
            next_id += 1;
        }
    }
    let corrections = fixes.len();
    let mut model = FrameCopyModel {
        n,
        rate: o.rate,
        fixes,
        plan: FrameCopyPlan {
            worst_ms: 0.0,
            reach_ms,
            meets_limit: lam <= lim0 + 1e-9,
            corrections,
            drop: big_r < 1.0,
            frame_ms: n as f64 / rate * 1000.0,
            reencoded_secs: None,
            percent: None,
            parts,
        },
        part_ends_ms,
    };
    model.refresh();
    let quiet: Vec<Vec<(Samples, Option<f64>)>> =
        model.fixes.iter().map(|f| vec![(f.at, None)]).collect();
    let items: Vec<ReviewItem> = model
        .fixes
        .iter()
        .zip(&quiet)
        .map(|(f, q)| fix_review(f, q, &model))
        .collect();
    out.review.extend(items);
    out.notes.push(format!(
        "frame copy of a {:+.1} ppm drift: parts centred, {} whole-frame correction(s), worst sync {:.1} ms (limit {:.0} ms{})",
        (big_r - 1.0) * 1e6,
        corrections,
        model.plan.worst_ms,
        limit_ms,
        if model.plan.meets_limit {
            String::new()
        } else {
            format!(", whole frames reach only {reach_ms:.1} ms")
        }
    ));
    Ok((out, model))
}

/// The review item of one correction, with its candidate points
/// (point, quiet seconds); the first is the default.
pub fn fix_review(
    f: &FrameFix,
    points: &[(Samples, Option<f64>)],
    m: &FrameCopyModel,
) -> ReviewItem {
    let (n, r) = (m.n, m.rate as f64);
    let (s, e) = f.range(n);
    let what = if f.dir > 0 { "drop" } else { "insert" };
    let options: Vec<ReviewOption> = points
        .iter()
        .enumerate()
        .map(|(i, &(p, q))| ReviewOption {
            name: format!("at_{}", i + 1),
            description: format!(
                "{} one frame at {}{} · worst {:.0} ms",
                what,
                clock(p as f64 / r),
                q.map(|q| format!(" · quiet {q:.1} s")).unwrap_or_default(),
                f.worst_ms_at(p, n, r)
            ),
            items: f.items(p, n),
        })
        .collect();
    let at = points.first().map_or(f.at, |p| p.0);
    let without = {
        // The part's error at its end without this correction.
        let i = f.a + f.b * e as f64;
        (f.level_before as f64 - i).abs() / r * 1000.0
    };
    ReviewItem {
        id: f.review,
        kind: ReviewKind::FrameFix,
        message: format!(
            "frame correction in part {}: {} one frame ({:.0} ms) at {:.3} s; part drift {:.0} ms, worst {:.0} ms, without it {:.0} ms{}",
            f.part + 1,
            what,
            n as f64 / r * 1000.0,
            at as f64 / r,
            f.part_drift_ms,
            f.worst_ms_at(at, n, r),
            without,
            points
                .first()
                .and_then(|p| p.1)
                .map(|q| format!(", quiet {q:.1} s"))
                .unwrap_or_default()
        ),
        out_start: s,
        out_end: e,
        tail: false,
        options,
        default_option: "at_1".into(),
        resolved: None,
        reason: None,
    }
}

/// `h:mm:ss.mmm`.
fn clock(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as i64;
    format!(
        "{}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// A part's piecewise mapping.
#[derive(Debug, Clone)]
struct Line {
    s: Samples,
    e: Samples,
    l0: Samples,
    dir: i64,
    points: Vec<Samples>,
}

impl Line {
    fn level_at(&self, t: Samples, n: Samples) -> Samples {
        let j = self.points.iter().filter(|&&p| p <= t).count() as i64;
        self.l0 + self.dir * j * n
    }
}

/// Rewrites every unit-speed Dub item by the part it belongs to (the
/// part containing its middle, else the nearest): one Dub piece per level,
/// a silence frame at each insert. Pieces outside the dub become silence.
fn apply_lines(items: &[EdlItem], lines: &[Line], n: Samples, dub_len: Samples) -> Vec<EdlItem> {
    let mut out: Vec<EdlItem> = Vec::new();
    for it in items {
        let EdlItem::Dub {
            out_start,
            len,
            speed: None,
            ..
        } = it
        else {
            out.push(it.clone());
            continue;
        };
        let (a, b) = (*out_start, *out_start + *len);
        let mid = (a + b) / 2;
        let Some(line) = lines.iter().min_by_key(|l| {
            if mid >= l.s && mid < l.e {
                0
            } else {
                (l.s - mid).abs().min((l.e - mid).abs())
            }
        }) else {
            out.push(it.clone());
            continue;
        };
        // Cut points inside (a, b).
        let mut cuts: Vec<Samples> = vec![a];
        for &p in &line.points {
            if p > a && p < b {
                cuts.push(p);
            }
        }
        cuts.push(b);
        for w in cuts.windows(2) {
            let (x, y) = (w[0], w[1]);
            let lvl = line.level_at(x, n);
            let mut start = x;
            // An insert: one silence frame at the point.
            if line.dir < 0 && line.points.contains(&x) && x > a {
                let sl = n.min(y - x);
                out.push(EdlItem::Silence {
                    out_start: x,
                    len: sl,
                });
                start = x + sl;
            }
            if start >= y {
                continue;
            }
            // For an insert the level after the point continues the dub
            // where it stopped: dub = out + level, out starts after the
            // silence frame.
            push_dub(&mut out, start, y, lvl, dub_len);
        }
    }
    // Merge silences and continuations.
    let mut e = crate::model::Edl::new(48_000, 1, 1);
    e.items = out.into_iter().filter(|i| !i.is_empty()).collect();
    e.normalize();
    e.items.into_iter().collect()
}

/// `[x, y)` of the output from the dub at `dub = out + lvl`, silence where
/// that falls outside the dub.
fn push_dub(out: &mut Vec<EdlItem>, x: Samples, y: Samples, lvl: Samples, dub_len: Samples) {
    let d0 = x + lvl;
    let d1 = y + lvl;
    let ok0 = d0.max(0).min(dub_len);
    let ok1 = d1.max(0).min(dub_len);
    let (o0, o1) = (ok0 - lvl, ok1 - lvl);
    if o0 > x {
        out.push(EdlItem::Silence {
            out_start: x,
            len: o0.min(y) - x,
        });
    }
    if o1 > o0 {
        out.push(EdlItem::Dub {
            out_start: o0,
            dub_start: o0 + lvl,
            len: o1 - o0,
            speed: None,
        });
    }
    let tail_start = o1.max(o0).max(x);
    if y > tail_start {
        out.push(EdlItem::Silence {
            out_start: tail_start,
            len: y - tail_start,
        });
    }
}

/// The plans for a small-drift map: the frame copy with its model (from
/// [`derive_frame_copy`]) and the retime numbers; `picked` per `opts`.
pub fn plans(
    map: &MatchMap,
    model: &FrameCopyModel,
    retime: (i64, i64),
    opts: &DriftOptions,
) -> DriftPlans {
    let r = ratio_of(map);
    let runtime = map.reference.duration_secs;
    let mut p = DriftPlans {
        ratio: r,
        ppm: (r - 1.0) * 1e6,
        drift_ms: (1.0 / r - 1.0).abs() * runtime * 1000.0,
        runtime_secs: runtime,
        cause: rounded_cause(r),
        limit_ms: opts.limit_ms(),
        choice: opts.choice,
        picked: DriftChoice::Retime,
        reason: String::new(),
        frame_copy: model.plan.clone(),
        retime: RetimePlan {
            num: retime.0,
            den: retime.1,
            worst_ms: 0.0,
            reencoded_secs: runtime,
            percent: 100.0,
        },
    };
    p.decide();
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use sync::{
        Boundary, Gap, GapAction, GapKind, MATCHMAP_VERSION, Segment, SpeedKind, SpeedModel,
        SyncParams, TimeBase, Timings, TrackInfo,
    };

    const RATE: f64 = 48_000.0;
    /// 0.959 instead of 0.959040959: a dub converted with a rounded factor.
    fn r43() -> f64 {
        0.959 / (24000.0 / 25025.0)
    }

    fn info(dur: f64) -> TrackInfo {
        TrackInfo {
            rate: 48_000,
            frame_samples: Some(1536),
            frame_count: Some((dur * RATE / 1536.0).ceil() as u64),
            duration_secs: dur,
            ..TrackInfo::default()
        }
    }

    fn bnd(t: f64) -> Boundary {
        Boundary {
            dub_t: t,
            coarse_dub_t: t,
            refined: true,
            contrast: 1.0,
            needs_review: false,
            note: None,
        }
    }

    /// Five parts split by 1.6 s pauses that the dub lacks (fills), at
    /// constant ratio `r` (`ref = r·dub + offset_k`).
    fn five_parts(r: f64) -> MatchMap {
        // Part 1 is twice as long (about 44 ms of drift); the pauses are
        // not whole frames long.
        let bounds = [
            (2.6, 1030.0),
            (1031.6, 1580.0),
            (1581.6, 2000.0),
            (2001.6, 2240.0),
            (2241.6, 2530.0),
        ];
        let mut segments = Vec::new();
        let mut gaps = Vec::new();
        let mut cut = 0.0; // reference seconds missing in the dub so far
        for (k, &(a, b)) in bounds.iter().enumerate() {
            if k > 0 {
                cut += 1.6 + 0.0071 * k as f64;
            }
            // dub time of ref a: (a − off)/r with off chosen so the dub
            // lacks the pauses: dub = ref − cut − 2.6 + 0.41 (late start).
            let off = a - r * (a - cut - 2.19);
            let ds = (a - off) / r;
            let de = (b - off) / r;
            segments.push(Segment {
                dub_start: ds,
                dub_end: de,
                ref_start: a,
                ref_end: b,
                offset: off,
                offset_coarse: off,
                offset_refined: true,
                n_anchors: 100,
                n_strong: 100,
                median_psr: 40.0,
                mad_ms: 0.1,
                confidence: 1.0,
                start: bnd(ds),
                end: bnd(de),
                weak_spans: vec![],
                speed: r,
                ratio: None,
                measured_speed: None,
                speed_confidence: None,
                pitch: None,
            });
            if k > 0 {
                let prev = &segments[k - 1];
                gaps.push(Gap {
                    kind: GapKind::Fill,
                    action: GapAction::FillFromRef,
                    before: Some(k - 1),
                    after: Some(k),
                    dub_start: prev.dub_end,
                    dub_end: ds,
                    ref_start: prev.ref_end,
                    ref_end: a,
                    overlap_secs: 0.0,
                    needs_review: false,
                });
            }
        }
        gaps.insert(
            0,
            Gap {
                kind: GapKind::Intro,
                action: GapAction::FillFromRef,
                before: None,
                after: Some(0),
                dub_start: 0.0,
                dub_end: segments[0].dub_start,
                ref_start: 0.0,
                ref_end: 2.6,
                overlap_secs: 0.0,
                needs_review: false,
            },
        );
        let dub_dur = segments.last().unwrap().dub_end;
        MatchMap {
            version: MATCHMAP_VERSION,
            time_base: TimeBase::StreamFrame,
            reference: info(2530.0),
            dub: info(dub_dur),
            speed: SpeedModel {
                kind: SpeedKind::NonStandard,
                applied: r,
                ratio_name: None,
                measured: r,
                search_speed: 1.0,
                anchors_used: 100,
                needs_confirmation: false,
            },
            segments,
            gaps,
            anchors: vec![],
            coarse: vec![],
            warnings: vec![],
            timings: Timings::default(),
            params: SyncParams::default(),
        }
    }

    fn opts(map: &MatchMap) -> DeriveOptions {
        DeriveOptions::for_map(map, 6).unwrap()
    }

    /// The largest |realised − ideal| over every Dub item edge (ms).
    fn measured_worst(map: &MatchMap, items: &[EdlItem]) -> f64 {
        let r = map.speed.applied;
        let mut w: f64 = 0.0;
        for it in items {
            if let EdlItem::Dub {
                out_start,
                dub_start,
                len,
                ..
            } = it
            {
                for t in [*out_start, out_start + len] {
                    let ts = t as f64 / RATE;
                    let Some(sg) = map
                        .segments
                        .iter()
                        .find(|s| ts >= s.ref_start - 0.5 && ts <= s.ref_end + 0.5)
                    else {
                        continue;
                    };
                    let ideal = (ts - sg.offset) / r * RATE - t as f64;
                    let real = (dub_start - out_start) as f64;
                    w = w.max((real - ideal).abs() / RATE * 1000.0);
                }
            }
        }
        w
    }

    #[test]
    fn rounded_conversion_is_named() {
        let c = rounded_cause(0.999957343).unwrap();
        assert_eq!(
            c.text,
            "speed corrected 0.959 → 0.959040959 (rounded conversion)"
        );
        assert_eq!(rounded_cause(1.0 / 0.999957343).unwrap().rounded, "0.959");
        assert!(rounded_cause(0.99996).is_none());
        assert!(rounded_cause(1.0).is_none());
        // 24 → 23.976 written 1.001 instead of 1001/1000·…: the classic.
        assert_eq!(
            rounded_cause(1.043 / (25025.0 / 24000.0)).unwrap().rounded,
            "1.043"
        );
    }

    #[test]
    fn eligibility() {
        let m = five_parts(r43());
        assert!(frame_copy_eligible(&m, &opts(&m)));
        let big = five_parts(1000.0 / 1001.0);
        assert!(!frame_copy_eligible(&big, &opts(&big)));
        let mut same = five_parts(1.0);
        same.speed.kind = SpeedKind::Same;
        assert!(!frame_copy_eligible(&same, &opts(&same)));
    }

    #[test]
    fn small_drift_frame_copy_meets_20_ms_with_few_corrections() {
        let m = five_parts(r43());
        let o = opts(&m);
        let (d, model) = derive_frame_copy(&m, &o, 20.0).unwrap();
        let p = &model.plan;
        assert!(p.meets_limit, "{p:?}");
        assert!(p.worst_ms <= 20.0 + 1e-6, "{p:?}");
        assert!(p.drop, "R < 1: the dub runs long, frames are dropped");
        // 43 ppm over ~520 s parts ≈ 22 ms each: centring halves it, the
        // grid adds ≤ 16 ms: some parts need one correction, none more.
        assert!(p.parts.iter().all(|x| x.fixes <= 1), "{:?}", p.parts);
        assert!((p.parts[0].drift_ms - 44.0).abs() < 1.5, "{:?}", p.parts);
        assert_eq!(p.parts[0].fixes, 1, "{:?}", p.parts);
        assert!(p.corrections >= 1);
        assert_eq!(
            d.review
                .iter()
                .filter(|r| r.kind == ReviewKind::FrameFix)
                .count(),
            p.corrections
        );
        // Grid, contiguity, unchanged length.
        assert_eq!(d.edl.mode, crate::Mode::SameFps);
        d.edl.validate().unwrap();
        for it in &d.edl.items {
            assert_eq!(it.out_start() % 1536, 0, "{it:?}");
            if let Some(off) = it.dub_offset() {
                assert_eq!(off % 1536, 0, "{it:?}");
            }
        }
        let flat_len = (2530.0 * RATE / 1536.0).ceil() as i64 * 1536;
        assert_eq!(d.edl.out_len(), flat_len);
        // The reported worst is what the items realise.
        let items: Vec<EdlItem> = d.edl.items.iter().cloned().collect();
        let w = measured_worst(&m, &items);
        assert!(w <= p.worst_ms + 0.05, "items {w} vs plan {}", p.worst_ms);
        // Each correction drops exactly one frame of dub.
        for f in &model.fixes {
            let a = d.edl.item_at(f.at - 1).unwrap();
            let b = d.edl.item_at(f.at).unwrap();
            assert_eq!(
                d.edl.items[b].dub_offset().unwrap() - d.edl.items[a].dub_offset().unwrap(),
                1536
            );
        }
    }

    #[test]
    fn faster_dub_inserts_silence_frames() {
        let m = five_parts(1.0 / r43());
        let o = opts(&m);
        let (d, model) = derive_frame_copy(&m, &o, 20.0).unwrap();
        assert!(!model.plan.drop);
        for f in &model.fixes {
            let i = d.edl.item_at(f.at).unwrap();
            assert!(
                matches!(d.edl.items[i], EdlItem::Silence { len: 1536, .. }),
                "{:?}",
                d.edl.items[i]
            );
        }
        let items: Vec<EdlItem> = d.edl.items.iter().cloned().collect();
        assert!(measured_worst(&m, &items) <= model.plan.worst_ms + 0.05);
    }

    #[test]
    fn tight_limit_reports_what_frames_reach() {
        let m = five_parts(r43());
        let (_, model) = derive_frame_copy(&m, &opts(&m), 10.0).unwrap();
        assert!(!model.plan.meets_limit);
        assert!(model.plan.reach_ms > 10.0 && model.plan.worst_ms > 10.0);
    }

    #[test]
    fn plan_choice_by_limit_and_forced() {
        let m = five_parts(r43());
        let o = opts(&m);
        let (_, at20) = derive_frame_copy(&m, &o, 20.0).unwrap();
        let p = plans(
            &m,
            &at20,
            (959_957_343, 1_000_000_000),
            &DriftOptions::default(),
        );
        assert_eq!(p.picked, DriftChoice::FrameCopy, "{}", p.reason);
        assert!(p.cause.is_some());
        let (_, at10) = derive_frame_copy(&m, &o, 10.0).unwrap();
        let tight = DriftOptions {
            choice: DriftChoice::Auto,
            sync_limit_ms: 10.0,
        };
        assert_eq!(plans(&m, &at10, (1, 1), &tight).picked, DriftChoice::Retime);
        let forced = DriftOptions {
            choice: DriftChoice::Retime,
            ..DriftOptions::default()
        };
        assert_eq!(
            plans(&m, &at20, (1, 1), &forced).picked,
            DriftChoice::Retime
        );
        let forced = DriftOptions {
            choice: DriftChoice::FrameCopy,
            sync_limit_ms: 10.0,
        };
        assert_eq!(
            plans(&m, &at10, (1, 1), &forced).picked,
            DriftChoice::FrameCopy
        );
        assert!(
            p.summary().contains("rounded conversion"),
            "{}",
            p.summary()
        );
    }

    #[test]
    fn another_point_moves_only_that_correction() {
        let m = five_parts(r43());
        let (d, model) = derive_frame_copy(&m, &opts(&m), 20.0).unwrap();
        let f = model.fixes.first().expect("a correction");
        assert!(f.hi > f.lo, "a window, not a point");
        let other = if f.at == f.lo { f.hi } else { f.lo };
        let mut e = d.edl.clone();
        let (s, t) = f.range(model.n);
        e.replace_range(s, Some(t), &f.items(other, model.n))
            .unwrap();
        let before: Vec<i64> = d.edl.boundaries();
        let after: Vec<i64> = e.boundaries();
        let moved: Vec<&i64> = after.iter().filter(|b| !before.contains(b)).collect();
        assert_eq!(moved, vec![&other], "{before:?} → {after:?}");
        assert_eq!(e.out_len(), d.edl.out_len());
        // The worst of the part is still within the reach.
        assert!(f.worst_ms_at(other, model.n, RATE) <= model.plan.reach_ms + 1e-6);
    }

    #[test]
    fn single_part_without_corrections_is_centred() {
        // One 600 s part at 43 ppm: 25.6 ms drift → ±12.8 + grid; a 30 ms
        // limit needs no correction.
        let mut m = five_parts(r43());
        m.segments.truncate(1);
        m.gaps.truncate(1);
        let (d, model) = derive_frame_copy(&m, &opts(&m), 30.0).unwrap();
        assert_eq!(model.plan.corrections, 0);
        assert!(model.plan.worst_ms <= 30.0);
        assert!(d.review.iter().all(|r| r.kind != ReviewKind::FrameFix));
        // The residual is the centre's error, within ½ frame.
        assert!(d.residuals[0].error_ms.abs() <= 16.0 + 1e-6);
    }
}
