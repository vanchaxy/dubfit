//! MatchMap → EDL (the gap table, frame-aligned edits).
//!
//! * Segment `k` maps output `[ref_start, ref_end)` to the dub with the
//!   ideal offset `dub − out = −offset_k · rate`. Offsets are realised in
//!   whole dub frames with [`FrameGrid::fit_offsets`], each rounded against
//!   its own absolute ideal, so the error never accumulates across edits
//!   (≤ ½ frame per segment). The residual of every segment is reported.
//! * Segment edges snap to the nearest frame boundary (error diffusion over
//!   boundaries: each edge is rounded independently of earlier ones).
//! * Gaps follow the diff table: ref-only → Fill, dub-only → cut (nothing
//!   in the output), both → Fill (review), repeat → cut (review). Ref
//!   content past the dub's end is `Ask`: a review item with `keep`,
//!   `fill`, `silence` and `cut` alternatives (default `keep`).
//! * Gaps shorter than `min_gap_secs` extend the neighbouring dub item
//!   when the dub has content there.
//! * **Variable speed.** Each segment maps the output to the dub on
//!   its own line. Resampled segments become Dub items with their exact
//!   [`Speed`]; tempo-changed ones (pitch preserved) are *not* fixed: the
//!   derived EDL keeps them unresampled and a [`ReviewKind::Speed`] item
//!   offers `keep`, `fill` and `resample`. [`speed_plan`] chooses a
//!   whole-track single encode ([`Mode::Variable`], sample-exact) or
//!   per-segment patches (same-fps EDL with speed items) by encode budget
//!   and join count.

use bitstream::{FrameGrid, Rounding};
use serde::{Deserialize, Serialize};
use sync::{GapAction, GapKind, MatchMap, PitchClass};

use crate::error::EdlError;
use crate::model::{Edl, EdlItem, Gains, Mode, Samples, Speed};
use crate::review::{ReviewItem, ReviewKind, ReviewOption};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeriveOptions {
    /// Dub samples per codec frame (the edit grid).
    pub frame_samples: u32,
    /// Dub (= output) sample rate.
    pub rate: u32,
    pub channels: u16,
    /// Dub length in stream samples (whole units).
    pub dub_samples: Samples,
    /// Reference length in samples at `rate`; the output length target.
    pub ref_samples: Samples,
    /// Default fill crossfade (30 ms, 5–80 allowed).
    pub fill_xfade_ms: f32,
    /// Crossfade at Dub→Dub and silence bridges.
    pub bridge_xfade_ms: f32,
    /// Gaps shorter than this are closed by extending the dub.
    pub min_gap_secs: f64,
    /// Retime path: the exact stretch `num/den` (= ref/dub
    /// speed). The dub is resampled by it first, so `dub_start` values are
    /// samples of the **retimed** dub and the grid is one sample.
    #[serde(default)]
    pub retime: Option<(i64, i64)>,
    /// Variable-speed maps: whole-track encode vs patches.
    #[serde(default)]
    pub speed_strategy: SpeedStrategy,
}

/// How a variable-speed map is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedStrategy {
    /// [`speed_plan`] decides.
    #[default]
    Auto,
    /// One encode of the whole track ([`Mode::Variable`]).
    WholeTrack,
    /// Copy the unit-speed segments, encode the off-speed ones as patches.
    Patches,
}

/// Above this share of the runtime (off-speed audio + bridges), patches
/// are not worth it: one whole-track encode.
pub const MAX_PATCH_PERCENT: f64 = 35.0;
/// More joins than this: one whole-track encode.
pub const MAX_PATCH_JOINS: usize = 24;

/// The planner's choice for a variable-speed map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedPlan {
    pub whole_track: bool,
    /// Off-speed matched audio (any pitch class), seconds of output.
    pub off_speed_secs: f64,
    /// Joins between copied and re-encoded audio in patch mode.
    pub joins: usize,
    /// Estimated patch-mode budget, % of the runtime.
    pub patch_percent: f64,
    pub reason: String,
}

/// Chooses whole-track vs patches for a variable map.
pub fn speed_plan(map: &MatchMap, o: &DeriveOptions) -> SpeedPlan {
    let runtime = map.reference.duration_secs.max(1e-9);
    let off: Vec<&sync::Segment> = map.segments.iter().filter(|s| s.is_off_speed()).collect();
    let off_speed_secs: f64 = off.iter().map(|s| s.ref_len()).sum();
    // Each off-speed run has two joins unless it touches the file edges.
    let mut joins = 0usize;
    for (k, s) in map.segments.iter().enumerate() {
        if !s.is_off_speed() {
            continue;
        }
        let prev_off = k > 0 && map.segments[k - 1].is_off_speed();
        if !prev_off {
            joins += 1;
        }
        let next_off = map.segments.get(k + 1).is_some_and(|n| n.is_off_speed());
        if !next_off {
            joins += 1;
        }
    }
    let bridge = 3.0 * o.frame_samples as f64 / o.rate.max(1) as f64;
    let patch_percent = (off_speed_secs + joins as f64 * bridge) / runtime * 100.0;
    let rate_ok = o.rate == map.reference.rate;
    let (whole, reason) = match o.speed_strategy {
        SpeedStrategy::WholeTrack => (true, "whole-track encode requested".to_string()),
        SpeedStrategy::Patches if rate_ok => (false, "patches requested".to_string()),
        _ if !rate_ok => (
            true,
            format!(
                "dub is {} Hz, the reference {} Hz: patches cannot be spliced, so one whole-track encode",
                o.rate, map.reference.rate
            ),
        ),
        _ if patch_percent > MAX_PATCH_PERCENT => (
            true,
            format!(
                "{patch_percent:.1} % of the runtime would be re-encoded as patches (> {MAX_PATCH_PERCENT} %): one whole-track encode"
            ),
        ),
        _ if joins > MAX_PATCH_JOINS => (
            true,
            format!("{joins} joins (> {MAX_PATCH_JOINS}): one whole-track encode"),
        ),
        _ => (
            false,
            format!(
                "patches: {patch_percent:.1} % of the runtime re-encoded, {joins} joins; the rest is copied"
            ),
        ),
    };
    SpeedPlan {
        whole_track: whole,
        off_speed_secs,
        joins,
        patch_percent,
        reason,
    }
}

impl DeriveOptions {
    /// Options for `map` with the dub's frame grid and length.
    pub fn for_map(map: &MatchMap, channels: u16) -> Result<Self, EdlError> {
        Self::for_map_with_ratio(map, channels, None)
    }

    /// As [`for_map`](Self::for_map); `ratio` confirms (or overrides) the
    /// retime ratio, which a non-standard speed requires.
    pub fn for_map_with_ratio(
        map: &MatchMap,
        channels: u16,
        ratio: Option<(i64, i64)>,
    ) -> Result<Self, EdlError> {
        let n = map
            .dub
            .frame_samples
            .ok_or_else(|| EdlError::Derive("dub frame size unknown".into()))?;
        let units = map
            .dub
            .frame_count
            .ok_or_else(|| EdlError::Derive("dub frame count unknown".into()))?;
        let rate = map.dub.rate;
        let retime = match (map.speed.kind, ratio) {
            (sync::SpeedKind::Variable, Some(_)) => {
                return Err(EdlError::Derive(
                    "a variable-speed map has an exact ratio per segment; --ratio does not apply"
                        .into(),
                ));
            }
            (_, Some((a, b))) => {
                if a <= 0 || b <= 0 {
                    return Err(EdlError::Derive(format!("bad ratio {a}/{b}")));
                }
                let k = a as f64 / b as f64;
                if (k - map.speed.applied).abs() > 1e-4 {
                    return Err(EdlError::Derive(format!(
                        "ratio {a}/{b} ({k:.7}) does not match the measured speed {:.7}",
                        map.speed.applied
                    )));
                }
                if a == b { None } else { Some((a, b)) }
            }
            (sync::SpeedKind::Same | sync::SpeedKind::Variable, None) => None,
            (sync::SpeedKind::Standard, None) => {
                let name = map.speed.ratio_name.as_deref().unwrap_or("");
                let (num, den) = sync::exact_ratio(name).ok_or_else(|| {
                    EdlError::Derive(format!("standard ratio '{name}' has no exact rational"))
                })?;
                Some((num as i64, den as i64))
            }
            (sync::SpeedKind::NonStandard, None) => {
                // The measured ratio, used as is (sync stage C).
                let den = 1_000_000_000i64;
                let num = (map.speed.applied * den as f64).round() as i64;
                let g = {
                    let (mut a, mut b) = (num, den);
                    while b != 0 {
                        (a, b) = (b, a % b);
                    }
                    a.max(1)
                };
                Some((num / g, den / g))
            }
        };
        let dub_samples = units as Samples * n as Samples;
        Ok(Self {
            frame_samples: if retime.is_some() { 1 } else { n },
            rate,
            channels,
            dub_samples: match retime {
                Some((a, b)) => {
                    ((dub_samples as i128 * a as i128 + b as i128 / 2) / b as i128) as Samples
                }
                None => dub_samples,
            },
            retime,
            ref_samples: (map.reference.duration_secs * rate as f64).round() as Samples,
            fill_xfade_ms: 30.0,
            bridge_xfade_ms: 20.0,
            min_gap_secs: 0.05,
            speed_strategy: SpeedStrategy::Auto,
        })
    }
}

/// Realised offset error of one matched segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Residual {
    pub segment: usize,
    /// Ideal `dub − out` in samples (fractional).
    pub ideal_samples: f64,
    /// Realised `dub − out` (whole frames).
    pub realized_samples: Samples,
    /// `(realized − ideal) / rate`, ms. This is the offset final-sync QC
    /// should measure (`ref_t − out_t`) for the segment's content.
    pub error_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Derived {
    pub edl: Edl,
    pub review: Vec<ReviewItem>,
    pub residuals: Vec<Residual>,
    pub notes: Vec<String>,
    /// Variable-speed maps: the whole-track / patches choice.
    #[serde(default)]
    pub speed_plan: Option<SpeedPlan>,
}

impl Derived {
    pub fn max_abs_residual_ms(&self) -> f64 {
        self.residuals
            .iter()
            .map(|r| r.error_ms.abs())
            .fold(0.0, f64::max)
    }
}

/// How a segment maps output samples to dub positions.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SegMap {
    /// Realised `dub − out` (unit speed).
    Off(Samples),
    /// `dub = a + out · den/num` (EDL samples).
    Line { speed: Speed, a: f64 },
}

impl SegMap {
    fn dub_at(&self, out: f64) -> f64 {
        match *self {
            SegMap::Off(o) => out + o as f64,
            SegMap::Line { speed, a } => a + out * speed.dub_per_out(),
        }
    }
    fn out_at(&self, dub: f64) -> f64 {
        match *self {
            SegMap::Off(o) => dub - o as f64,
            SegMap::Line { speed, a } => (dub - a) / speed.dub_per_out(),
        }
    }
    fn item(&self, a: Samples, b: Samples) -> EdlItem {
        match *self {
            SegMap::Off(off) => dub(a, b, off),
            SegMap::Line { speed, .. } => EdlItem::Dub {
                out_start: a,
                dub_start: self.dub_at(a as f64).round() as Samples,
                len: b - a,
                speed: Some(speed),
            },
        }
    }
}

/// What the derived EDL does with a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Treat {
    /// Unit speed (or a constant-speed map).
    Plain,
    /// Fixed by its exact ratio through the speed/tempo split.
    Fix(Split),
}

/// How a segment's ratio R splits into speed S (libsoxr, moves pitch) and
/// tempo T = R/S (`sox tempo`, keeps pitch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// Pitch moved with the speed: S = R, T = 1.
    Resample,
    /// Pitch preserved: S = 1, T = R.
    Tempo,
    /// Both (e.g. tempo 23.976→25 then speed 25→24): S from the pitch.
    Mixed,
    /// No reliable pitch: S = R, reviewed.
    Unknown,
}

/// Within this |pitch difference| (semitones, 2 cents) of a pure case an
/// unclear measurement takes that case.
const SPLIT_TOL_ST: f64 = 0.02;

/// The split of ratio `r` for a segment with pitch measurement `p`: the
/// resample part S is chosen so the output pitch matches the reference
/// (`S = 2^(p/12)` for a dub bed `p` semitones off), the rest is tempo.
pub fn split_speed(r: Speed, pitch: Option<&sync::SegmentPitch>) -> (Speed, Split) {
    let Some(p) = pitch else {
        return (r, Split::Unknown);
    };
    match p.class {
        PitchClass::Resampled => (r, Split::Resample),
        PitchClass::TempoChanged => (Speed::with_tempo(r.num, r.den, r.num, r.den), Split::Tempo),
        PitchClass::Uncertain => {
            // Neither pure hypothesis within 10 cents: take S from the
            // measured pitch (S = 2^(p/12)), the rest is tempo — a mixed
            // chain, or the nearer pure case when within 2 cents.
            let m = p.measured_semitones;
            let e = 12.0 * r.value().log2();
            if p.frames_used < 8 || !m.is_finite() {
                return (r, Split::Unknown);
            }
            if (m - e).abs() <= SPLIT_TOL_ST {
                return (r, Split::Resample);
            }
            if m.abs() <= SPLIT_TOL_ST {
                return (Speed::with_tempo(r.num, r.den, r.num, r.den), Split::Tempo);
            }
            // S = 2^(m/12) on a 1e6 grid; T = R/S exactly.
            let s_num = (2f64.powf(m / 12.0) * 1e6).round() as i64;
            let t = (r.num as i128 * 1_000_000, r.den as i128 * s_num as i128);
            let g = gcd128(t.0, t.1);
            (
                Speed::with_tempo(r.num, r.den, (t.0 / g) as i64, (t.1 / g) as i64),
                Split::Mixed,
            )
        }
    }
}

fn gcd128(a: i128, b: i128) -> i128 {
    if b == 0 {
        a.abs().max(1)
    } else {
        gcd128(b, a % b)
    }
}

/// True when a constant-speed (retime) map must go through the split: its
/// segments' pitch says tempo-changed (a pitch-corrected master).
pub fn needs_tempo(map: &MatchMap) -> bool {
    map.speed.kind != sync::SpeedKind::Same
        && !map.is_variable()
        && map.segments.iter().any(|s| {
            let r = Speed::new((s.speed * 1e9).round() as i64, 1_000_000_000);
            matches!(
                split_speed(r, s.pitch.as_ref()).1,
                Split::Tempo | Split::Mixed
            )
        })
}

struct Seg {
    s: Samples,
    e: Samples,
    map: SegMap,
    treat: Treat,
}

fn fill(o: &DeriveOptions, a: Samples, b: Samples, x_in: f32, x_out: f32) -> EdlItem {
    EdlItem::Fill {
        out_start: a,
        ref_start: a,
        len: b - a,
        gain: Gains::unity(o.channels as usize),
        xfade_in_ms: x_in,
        xfade_out_ms: x_out,
    }
}

fn dub(a: Samples, b: Samples, off: Samples) -> EdlItem {
    EdlItem::Dub {
        out_start: a,
        dub_start: a + off,
        len: b - a,
        speed: None,
    }
}

/// The MatchMap in the retimed-dub domain: every dub time is multiplied
/// by `k`, so `ref_t = dub'_t + offset` inside each segment.
pub fn retimed_map(map: &MatchMap, num: i64, den: i64) -> MatchMap {
    let k = num as f64 / den as f64;
    let mut m = map.clone();
    for s in &mut m.segments {
        s.dub_start *= k;
        s.dub_end *= k;
        s.start.dub_t *= k;
        s.start.coarse_dub_t *= k;
        s.end.dub_t *= k;
        s.end.coarse_dub_t *= k;
    }
    for g in &mut m.gaps {
        g.dub_start *= k;
        g.dub_end *= k;
        g.overlap_secs *= k;
    }
    for a in &mut m.anchors {
        a.dub_t *= k;
    }
    m.dub.duration_secs *= k;
    m.speed.kind = sync::SpeedKind::Same;
    m.speed.applied = 1.0;
    m
}

pub fn derive(map: &MatchMap, o: &DeriveOptions) -> Result<Derived, EdlError> {
    // A pitch-corrected constant-speed master goes through the variable
    // path (one whole-track encode with S = 1, T = R).
    // A non-48 kHz dub's full re-encode also takes it: the output is
    // 48 kHz, upsampled in the same soxr pass.
    let tempo_master = needs_tempo(map)
        || (map.speed.kind != sync::SpeedKind::Same && !map.is_variable() && o.rate != 48_000);
    if let Some((num, den)) = o.retime.filter(|_| !tempo_master) {
        if num <= 0 || den <= 0 {
            return Err(EdlError::Derive(format!("bad retime ratio {num}/{den}")));
        }
        let scaled = retimed_map(map, num, den);
        let mut so = o.clone();
        so.retime = None;
        so.frame_samples = 1;
        let mut d = derive(&scaled, &so)?;
        d.edl.mode = crate::Mode::Retime { num, den };
        d.notes.push(format!(
            "retime {num}/{den}: dub positions are samples of the dub resampled by {:.9}",
            num as f64 / den as f64
        ));
        return Ok(d);
    }
    let variable = map.is_variable() || tempo_master;
    if map.speed.kind != sync::SpeedKind::Same && !variable {
        return Err(EdlError::Derive(format!(
            "speed {:?} ({:.7}) needs the retime path: set DeriveOptions::retime",
            map.speed.kind, map.speed.applied
        )));
    }
    if map.segments.is_empty() {
        return Err(EdlError::Derive(
            "the MatchMap has no matched segment".into(),
        ));
    }
    let mut notes = Vec::new();
    let plan = variable.then(|| speed_plan(map, o));
    if tempo_master {
        notes.push(format!(
            "speed {:.7}: the dub keeps the reference pitch (pitch-corrected master): speed/tempo split S = 1, T = R",
            map.speed.applied
        ));
    }
    let whole = plan.as_ref().is_some_and(|p| p.whole_track);
    // Whole-track: the output rate is the reference's, one-sample grid;
    // dub positions are on the same grid (dub time × rate).
    let (rate, grid_n, mode) = if whole {
        (map.reference.rate, 1u32, Mode::Variable)
    } else {
        (o.rate, o.frame_samples, Mode::SameFps)
    };
    if let Some(p) = &plan {
        notes.push(format!(
            "variable speed: {:.1} s off-speed, {} join(s); {}",
            p.off_speed_secs, p.joins, p.reason
        ));
    }
    let n = grid_n as Samples;
    let r = rate as f64;
    let grid = FrameGrid::new(grid_n);
    let snap = |t: f64| {
        grid.snap((t * r).round() as Samples, Rounding::Nearest)
            .sample
    };
    let up = |x: f64| grid.snap(x.ceil() as Samples, Rounding::Up).sample;
    let down = |x: f64| grid.snap(x.floor() as Samples, Rounding::Down).sample;
    let (dub_end, out_total) = if whole {
        let d = (o.dub_samples as f64 * r / o.rate as f64).floor() as Samples;
        (d, (map.reference.duration_secs * r).round() as Samples)
    } else {
        (
            o.dub_samples.div_euclid(n) * n,
            grid.snap(o.ref_samples, Rounding::Up).sample,
        )
    };
    let min_gap = (o.min_gap_secs * r).round() as Samples;

    // Per segment: treatment and mapping.
    let seg_speed = |s: &sync::Segment| -> Speed {
        match &s.ratio {
            Some(q) => Speed::new(q.num as i64, q.den as i64),
            None => match map.speed.ratio_name.as_deref().and_then(sync::exact_ratio) {
                Some((a, b)) if (s.speed - a as f64 / b as f64).abs() < 1e-9 => {
                    Speed::new(a as i64, b as i64)
                }
                _ => Speed::new((s.speed * 1e9).round() as i64, 1_000_000_000),
            },
        }
    };
    let splits: Vec<(Speed, Split)> = map
        .segments
        .iter()
        .map(|s| split_speed(seg_speed(s), s.pitch.as_ref()))
        .collect();
    let treat: Vec<Treat> = map
        .segments
        .iter()
        .enumerate()
        .map(|(k, s)| {
            if !variable || !s.is_off_speed() {
                Treat::Plain
            } else {
                Treat::Fix(splits[k].1)
            }
        })
        .collect();
    let ideal: Vec<f64> = map.segments.iter().map(|s| -s.offset * r).collect();
    let plain_ideal: Vec<Samples> = ideal.iter().map(|x| x.round() as Samples).collect();
    let fit = grid.fit_offsets(&plain_ideal, false);
    let maps: Vec<SegMap> = map
        .segments
        .iter()
        .enumerate()
        .map(|(k, sg)| match treat[k] {
            Treat::Plain => SegMap::Off(fit.frames[k] * n),
            Treat::Fix(_) => {
                let sp = splits[k].0;
                SegMap::Line {
                    speed: sp,
                    a: -sg.offset * r * sp.dub_per_out(),
                }
            }
        })
        .collect();
    let mut residuals: Vec<Residual> = Vec::new();

    // Grid-snapped, clamped segments in output order.
    let mut segs: Vec<(usize, Seg)> = Vec::new();
    for (k, sg) in map.segments.iter().enumerate() {
        let m = maps[k];
        let mut s = snap(sg.ref_start).max(up(m.out_at(0.0))).max(0);
        let mut e = snap(sg.ref_end)
            .min(down(m.out_at(dub_end as f64)))
            .min(out_total);
        if let Some((_, prev)) = segs.last() {
            s = s.max(prev.e);
        }
        if e <= s {
            notes.push(format!(
                "segment {k} vanished after frame snapping; dropped"
            ));
            continue;
        }
        // Keep the output monotonic even if the map is not.
        e = e.max(s);
        residuals.push(match m {
            SegMap::Off(off) => Residual {
                segment: k,
                ideal_samples: ideal[k],
                realized_samples: off,
                error_ms: (off as f64 - ideal[k]) / r * 1000.0,
            },
            SegMap::Line { speed, .. } => {
                let want = m.dub_at(s as f64);
                let got = want.round();
                Residual {
                    segment: k,
                    ideal_samples: want - s as f64,
                    realized_samples: got as Samples - s,
                    error_ms: (got - want) * speed.value() / r * 1000.0,
                }
            }
        });
        segs.push((
            k,
            Seg {
                s,
                e,
                map: m,
                treat: treat[k],
            },
        ));
    }
    if segs.is_empty() {
        return Err(EdlError::Derive("no segment survives snapping".into()));
    }

    let find_gap = |before: Option<usize>, after: Option<usize>| {
        map.gaps
            .iter()
            .find(|g| g.before == before && g.after == after)
    };

    let mut items: Vec<EdlItem> = Vec::new();
    let mut review: Vec<ReviewItem> = Vec::new();
    let mut next_id = 1u32;
    // Intro.
    {
        let (k0, s) = (segs[0].0, segs[0].1.s);
        if s > 0 {
            if s < min_gap && segs[0].1.map.dub_at(0.0) >= 0.0 {
                // Tiny lead-in: start the dub at 0.
                segs[0].1.s = 0;
                notes.push(format!(
                    "intro gap of {:.1} ms closed by extending segment {k0}",
                    s as f64 / r * 1000.0
                ));
            } else {
                // Variable speed: the first segment's line may continue
                // back to the start (the anchors were only too weak there);
                // offered, and the default, when the dub has content.
                let m0 = segs[0].1.map;
                let extend = (variable && m0.dub_at(0.0) >= 0.0).then(|| m0.item(0, s));
                let filled = fill(o, 0, s, 0.0, o.fill_xfade_ms);
                items.push(extend.as_ref().unwrap_or(&filled).clone());
                if let Some(g) = find_gap(None, Some(k0))
                    && (g.needs_review || extend.is_some())
                {
                    let mut options = Vec::new();
                    if let Some(x) = &extend {
                        options.push(opt(
                            "extend",
                            &format!(
                                "continue segment {k0}'s mapping (speed {}) back to the start",
                                x.speed().map_or("×1".into(), |s| s.label())
                            ),
                            vec![x.clone()],
                        ));
                    }
                    options.push(opt("fill", "fill from the reference", vec![filled]));
                    options.push(opt(
                        "silence",
                        "silence",
                        vec![EdlItem::Silence {
                            out_start: 0,
                            len: s,
                        }],
                    ));
                    review.push(ReviewItem {
                        id: next_id,
                        kind: ReviewKind::Gap,
                        message: format!(
                            "intro: ref has {:.3} s before the first match (dub {:.3} s)",
                            g.ref_len(),
                            g.dub_len()
                        ),
                        out_start: 0,
                        out_end: s,
                        tail: false,
                        options,
                        default_option: if extend.is_some() { "extend" } else { "fill" }.into(),
                        resolved: None,
                        reason: None,
                    });
                    next_id += 1;
                }
            }
        }
    }

    // Segments and the gaps between them.
    for i in 0..segs.len() {
        let (k, ref sg) = segs[i];
        items.push(sg.map.item(sg.s, sg.e));
        let Some((k2, next)) = segs.get(i + 1) else {
            break;
        };
        let gap = find_gap(Some(k), Some(*k2));
        if next.s > sg.e {
            let (a, b) = (sg.e, next.s);
            let it = fill(o, a, b, o.fill_xfade_ms, o.fill_xfade_ms);
            items.push(it.clone());
            if let Some(g) = gap
                && (g.needs_review || g.kind == GapKind::Replacement)
            {
                review.push(ReviewItem {
                    id: next_id,
                    kind: ReviewKind::Gap,
                    message: format!(
                        "{:?} between segments {k} and {k2}: dub {:.3} s, ref {:.3} s",
                        g.kind,
                        g.dub_len(),
                        g.ref_len()
                    ),
                    out_start: a,
                    out_end: b,
                    tail: false,
                    options: vec![
                        opt("fill", "fill from the reference", vec![it]),
                        opt(
                            "silence",
                            "silence",
                            vec![EdlItem::Silence {
                                out_start: a,
                                len: b - a,
                            }],
                        ),
                    ],
                    default_option: "fill".into(),
                    resolved: None,
                    reason: None,
                });
                next_id += 1;
            }
        } else if let Some(g) = gap
            && g.needs_review
        {
            review.push(ReviewItem {
                id: next_id,
                kind: ReviewKind::Gap,
                message: format!(
                    "{:?} between segments {k} and {k2}: cut {:.3} s of dub{}",
                    g.kind,
                    g.dub_len(),
                    if g.overlap_secs > 0.0 {
                        format!(" (repeat {:.3} s)", g.overlap_secs)
                    } else {
                        String::new()
                    }
                ),
                out_start: sg.e,
                out_end: sg.e,
                tail: false,
                options: vec![opt("accept", "cut as derived", vec![])],
                default_option: "accept".into(),
                resolved: None,
                reason: None,
            });
            next_id += 1;
        }
    }

    // Outro.
    let (kl, last) = (segs[segs.len() - 1].0, &segs[segs.len() - 1].1);
    let (e, lmap) = (last.e, last.map);
    if e < out_total {
        let g = find_gap(Some(kl), None);
        let keep_end = down(lmap.out_at(dub_end as f64)).min(out_total).max(e);
        if out_total - e < min_gap && keep_end >= out_total {
            if let Some(EdlItem::Dub { len, .. }) = items.last_mut() {
                *len += out_total - e;
            }
            notes.push(format!(
                "outro gap of {:.1} ms closed by extending the dub",
                (out_total - e) as f64 / r * 1000.0
            ));
        } else if out_total - e < min_gap {
            // A tail shorter than a gap the dub cannot cover (e.g. a
            // sub-frame rounding of the reference length): no review item.
            if keep_end > e {
                items.push(lmap.item(e, keep_end));
            }
            notes.push(format!(
                "outro: the reference runs {:.1} ms past the dub's end (< {:.0} ms): the output ends with the dub",
                (out_total - keep_end) as f64 / r * 1000.0,
                o.min_gap_secs * 1000.0
            ));
        } else {
            let keep = if keep_end > e {
                vec![lmap.item(e, keep_end)]
            } else {
                vec![]
            };
            // Keep the dub's own end, then silence to the reference end (the
            // track then matches the video's length; silence frames only).
            let mut keep_silence_items = keep.clone();
            if keep_end < out_total {
                keep_silence_items.push(EdlItem::Silence {
                    out_start: keep_end,
                    len: out_total - keep_end,
                });
            }
            let mut opts = vec![
                opt(
                    "keep",
                    &format!(
                        "leave as is: keep the dub to its end; output ends at {:.3} s ({:.3} s short of the reference)",
                        keep_end as f64 / r,
                        (out_total - keep_end) as f64 / r
                    ),
                    keep.clone(),
                ),
                opt(
                    "fill",
                    "cut the dub tail and fill to the reference end from the reference",
                    vec![fill(o, e, out_total, o.fill_xfade_ms, 0.0)],
                ),
                opt(
                    "silence",
                    "cut the dub tail and pad with silence",
                    vec![EdlItem::Silence {
                        out_start: e,
                        len: out_total - e,
                    }],
                ),
                opt("cut", "end the output at the last match", vec![]),
            ];
            // The recommended ending: the dub's own end, then silence, so
            // the track matches the video's length; "keep" only when the
            // dub reaches the reference end anyway.
            let default = if keep_end < out_total {
                "keep_silence"
            } else {
                "keep"
            };
            if keep_end < out_total {
                opts.insert(
                    1,
                    opt(
                        "keep_silence",
                        &crate::review::keep_silence_description((out_total - keep_end) as f64 / r),
                        keep_silence_items.clone(),
                    ),
                );
            }
            items.extend(if default == "keep_silence" {
                keep_silence_items
            } else {
                keep
            });
            review.push(ReviewItem {
                id: next_id,
                kind: ReviewKind::Gap,
                message: format!(
                    "outro: reference runs {:.3} s past the last match (dub has {:.3} s more){}",
                    (out_total - e) as f64 / r,
                    (lmap.out_at(dub_end as f64) - e as f64).max(0.0) / r,
                    match g {
                        Some(g) if g.action == GapAction::Ask => " [Ask]",
                        _ => "",
                    }
                ),
                out_start: e,
                out_end: out_total,
                tail: true,
                options: opts,
                default_option: default.into(),
                resolved: None,
                reason: None,
            });
            next_id += 1;
        }
    }

    // Boundaries flagged for review that no gap item covers.
    for (k, sg) in &segs {
        let seg = &map.segments[*k];
        for (b, pos) in [(&seg.start, sg.s), (&seg.end, sg.e)] {
            if b.needs_review
                && !review
                    .iter()
                    .any(|it| pos >= it.out_start - min_gap && pos <= it.out_end + min_gap)
            {
                review.push(ReviewItem {
                    id: next_id,
                    kind: ReviewKind::Boundary,
                    message: format!(
                        "segment {k} boundary at {:.3} s has low contrast ({:.2}){}",
                        pos as f64 / r,
                        b.contrast,
                        b.note
                            .as_deref()
                            .map(|n| format!(": {n}"))
                            .unwrap_or_default()
                    ),
                    out_start: pos,
                    out_end: pos,
                    tail: false,
                    options: vec![opt("accept", "keep the boundary", vec![])],
                    default_option: "accept".into(),
                    resolved: None,
                    reason: None,
                });
                next_id += 1;
            }
        }
    }

    // Every tempo part (T ≠ 1) and every unclear split is listed: tempo
    // fixes are applied (pre-resolved, overridable); unclear ones block.
    for (k, sg) in &segs {
        let seg = &map.segments[*k];
        let SegMap::Line { speed, .. } = sg.map else {
            continue;
        };
        let Treat::Fix(split) = sg.treat else {
            continue;
        };
        if split == Split::Resample {
            continue;
        }
        let p = seg.pitch.as_ref();
        let m = p.map_or(0.0, |p| p.measured_semitones);
        let e = p.map_or(0.0, |p| p.expected_semitones);
        let r_only = Speed::new(speed.num, speed.den);
        let t_only = Speed::with_tempo(speed.num, speed.den, speed.num, speed.den);
        let (sn, sd) = speed.resample_part();
        let residual_cents = (m - 12.0 * (sn as f64 / sd as f64).log2()) * 100.0;
        let what = match split {
            Split::Tempo => format!(
                "pitch preserved (dub bed {m:+.2} st vs reference; a resample would show {e:+.2} st): fixed by `sox tempo` {:.6}, pitch error {residual_cents:+.1} cents",
                speed.tempo_value()
            ),
            Split::Mixed => format!(
                "mixed chain (dub bed {m:+.2} st, resample would show {e:+.2}): tempo {:.6} × resample {:.6}, pitch error {residual_cents:+.1} cents",
                speed.tempo_value(),
                sn as f64 / sd as f64
            ),
            _ => format!(
                "pitch class unclear (dub bed {m:+.2} st; resample would show {e:+.2} st, {} frames): resampled, check by ear",
                p.map_or(0, |p| p.frames_used)
            ),
        };
        let keep = keep_items(o, sg, n);
        let drift = (sg.e - sg.s) as f64 / r * (1.0 - 1.0 / speed.value()).abs();
        let mut options = vec![];
        if split != Split::Unknown {
            options.push(opt(
                "tempo",
                &format!("speed/tempo split as derived: {}", speed.label()),
                vec![sg.map.item(sg.s, sg.e)],
            ));
        } else {
            options.push(opt(
                "tempo",
                "pitch-preserving tempo change by the whole ratio (sox tempo)",
                vec![line_item(sg, t_only)],
            ));
        }
        options.push(opt(
            "resample",
            &format!(
                "resample only by the exact ratio (in sync; pitch moves {:+.2} semitone)",
                -12.0 * speed.value().log2()
            ),
            vec![line_item(sg, r_only)],
        ));
        options.push(opt(
            "keep",
            &format!(
                "keep as is (not retimed, aligned at the segment start; drifts up to {drift:.2} s by its end)"
            ),
            keep,
        ));
        options.push(opt(
            "fill",
            "fill from the original (reference) audio",
            vec![fill(o, sg.s, sg.e, o.fill_xfade_ms, o.fill_xfade_ms)],
        ));
        let default = if split == Split::Unknown {
            "resample"
        } else {
            "tempo"
        };
        review.push(ReviewItem {
            id: next_id,
            kind: ReviewKind::Speed,
            message: format!(
                "segment {k} at {:.3}–{:.3} s: speed {} — {what}",
                sg.s as f64 / r,
                sg.e as f64 / r,
                speed.label()
            ),
            out_start: sg.s,
            out_end: sg.e,
            tail: false,
            options,
            default_option: default.into(),
            // Applied fixes are listed but do not block the render.
            resolved: (split != Split::Unknown).then(|| default.to_string()),
            reason: None,
        });
        next_id += 1;
    }

    let mut edl = Edl::new(rate, grid_n, o.channels);
    edl.mode = mode;
    edl.bridge_xfade_ms = o.bridge_xfade_ms;
    edl.items = items.into_iter().filter(|i| !i.is_empty()).collect();
    edl.normalize();
    edl.validate()?;
    Ok(Derived {
        edl,
        review,
        residuals,
        notes,
        speed_plan: plan,
    })
}

/// The segment's range on its line with another speed split.
fn line_item(sg: &Seg, sp: Speed) -> EdlItem {
    let mut it = sg.map.item(sg.s, sg.e);
    if let EdlItem::Dub { speed, .. } = &mut it {
        *speed = Some(sp);
    }
    it
}

/// A tempo-changed segment left unresampled: the dub from the segment's
/// start at unit speed (start on the grid), then a fill from the
/// reference when the dub stretch is shorter than the output range.
fn keep_items(o: &DeriveOptions, sg: &Seg, n: Samples) -> Vec<EdlItem> {
    let d0 = sg.map.dub_at(sg.s as f64);
    let d1 = sg.map.dub_at(sg.e as f64);
    let off = (((d0 - sg.s as f64) / n as f64).round() as Samples) * n;
    let avail = ((d1 - d0).floor() as Samples).div_euclid(n) * n;
    let len = avail.min(sg.e - sg.s).max(0);
    let mut v = Vec::new();
    if len > 0 {
        v.push(dub(sg.s, sg.s + len, off));
    }
    if sg.s + len < sg.e {
        v.push(fill(o, sg.s + len, sg.e, o.fill_xfade_ms, o.fill_xfade_ms));
    }
    v
}

fn opt(name: &str, description: &str, items: Vec<EdlItem>) -> ReviewOption {
    ReviewOption {
        name: name.into(),
        description: description.into(),
        items,
    }
}
