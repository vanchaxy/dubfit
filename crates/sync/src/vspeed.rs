//! Variable speed: piecewise **offset + speed** segments.
//!
//! Some web dubs cut the audio into stretches of a few minutes and
//! play each one at its own speed (0.95, 1.05, 1/1.05, 1/0.95, …). A 5 %
//! speed error smears an 8 s GCC chunk by 400 ms and moves the bed's pitch
//! by almost a semitone, so neither the constant-speed anchors nor
//! chromaprint at speed 1 see those stretches. This module takes over when
//! the constant-speed analysis shows signs of it:
//!
//! 1. **Speed scan** (chromaprint): the dub is fingerprinted at a ±8 % grid
//!    of speeds (1 % steps) plus every exact candidate; each 10 s slot of
//!    the dub keeps the speed and offset with the lowest bit error.
//! 2. **Probes** (GCC-PHAT on resampled 8 s chunks): around each matched
//!    slot the speed is searched at 0.25 % steps over ±1 %, then 0.05 %
//!    steps, plus the exact candidates nearby; the PSR picks the speed.
//! 3. **Anchors**: every 4 s chunk is resampled at the speed of the nearest
//!    strong probes. Anchors are chunk *centres*, so a small residual speed
//!    error does not bias them.
//! 4. **Segmentation**: PELT with a linear cost — the offset `r − c·t` is
//!    piecewise constant for a slope `c` taken per segment from a candidate
//!    set (change points in slope *and* offset). A loose first pass with
//!    the probe speeds gives regions whose slope is then measured by
//!    Theil–Sen and snapped to an exact ratio; the anchors are re-measured
//!    at that ratio and a second, tight pass gives the final segments.
//! 5. **Refinement** at 48 kHz (offsets, boundaries to ~1 ms, each side of
//!    a boundary on its own line) and the per-segment **pitch class**.

use std::time::Instant;

use rayon::prelude::*;

use crate::analyze::{RBound, SyncInput, bound_from, classify_gaps};
use crate::anchors::RawAnchor;
use crate::fingerprint::{
    CoarseWindow, Fingerprint, coarse_windows, coarse_windows_tempo, fingerprint,
};
use crate::gcc::{FftCache, PhatOptions, measure_in_window};
use crate::model::*;
use crate::params::{STANDARD_RATIOS, SyncParams, VARIABLE_RATIOS, VSpeedParams, all_ratios};
use crate::pitch::{PitchParams, measure as pitch_measure};
use crate::refine::{Line, Refiner, Tie};
use crate::segment::pelt_linear;
use crate::signal::{Signal, rms, time_scale};
use crate::speed::{snap_exact, theil_sen};
use crate::stats::{mad, median, weighted_median};

/// One coarse slot of the dub (raw dub analysis time) with the speed whose
/// fingerprint matched it best.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub t0: f64,
    pub t1: f64,
    pub speed: f64,
    /// `r = speed · t + offset`.
    pub offset: f64,
    pub bit_error: f64,
    /// Matched by tempo voting on the unresampled fingerprint (pitch
    /// preserved), not by a resampled one.
    pub tempo: bool,
}

impl Slot {
    fn mid(&self) -> f64 {
        0.5 * (self.t0 + self.t1)
    }
}

/// Speeds fingerprinted by the scan: 1, the ±5 % ratios, the fps ratios,
/// then the grid; any speed closer than 0.3 steps to an earlier one is
/// skipped (chromaprint cannot tell them apart).
pub fn scan_speeds(vp: &VSpeedParams) -> Vec<f64> {
    let mut cand: Vec<f64> = vec![1.0];
    cand.extend(VARIABLE_RATIOS.iter().map(|r| r.value));
    cand.extend(STANDARD_RATIOS.iter().map(|r| r.value));
    let n = (vp.range / vp.coarse_step).round() as i64;
    cand.extend((-n..=n).map(|k| 1.0 + k as f64 * vp.coarse_step));
    let mut out: Vec<f64> = Vec::new();
    for s in cand {
        if (s - 1.0).abs() > vp.range + 1e-9 {
            continue;
        }
        if out.iter().all(|&x| (x - s).abs() >= 0.3 * vp.coarse_step) {
            out.push(s);
        }
    }
    out
}

/// Windows of one speed, converted to raw dub time.
fn windows_at(
    rf: &Fingerprint,
    dub: &[f32],
    rate: u32,
    speed: f64,
    p: &SyncParams,
) -> Vec<CoarseWindow> {
    let scaled = time_scale(dub, speed);
    let df = fingerprint(&scaled, rate);
    drop(scaled);
    let mut w = coarse_windows(rf, &df, &p.coarse);
    for x in &mut w {
        x.dub_start /= speed;
        x.dub_end /= speed;
    }
    w
}

/// Result of the chromaprint speed scan.
#[derive(Debug, Clone)]
pub struct Scan {
    /// Best matched speed per slot (unmatched slots are left out).
    pub slots: Vec<Slot>,
    pub n_slots: usize,
    /// Slots that match only at a speed more than 1.2 % from the global one.
    pub extra: usize,
    pub speeds: Vec<f64>,
    pub secs: f64,
}

/// Fingerprints the dub at every scan speed (in batches, to bound memory)
/// and keeps, per 10 s slot, the best-matching speed.
pub fn scan(
    rf: &Fingerprint,
    dub: &[f32],
    rate: u32,
    global: (f64, &[CoarseWindow]),
    p: &SyncParams,
) -> Scan {
    let t = Instant::now();
    let vp = &p.vspeed;
    let speeds = scan_speeds(vp);
    // Resampled fingerprints (pitch moves with the speed), then tempo
    // voting on the unresampled one (pitch preserved).
    let mut per: Vec<(f64, bool, Vec<CoarseWindow>)> = Vec::new();
    for batch in speeds.chunks(8) {
        let got: Vec<(f64, bool, Vec<CoarseWindow>)> = batch
            .par_iter()
            .map(|&s| (s, false, windows_at(rf, dub, rate, s, p)))
            .collect();
        per.extend(got);
    }
    let df0 = fingerprint(dub, rate);
    let tempo: Vec<(f64, bool, Vec<CoarseWindow>)> = speeds
        .par_iter()
        .filter(|&&s| s != 1.0)
        .map(|&s| (s, true, coarse_windows_tempo(rf, &df0, &p.coarse, s)))
        .collect();
    per.extend(tempo);
    let dur = dub.len() as f64 / rate as f64;
    let hop = p.coarse.hop_secs;
    let half = 0.5 * p.coarse.window_secs;
    let n_slots = ((dur - 2.0 * half) / hop).floor().max(0.0) as usize + 1;
    let (g_speed, g_windows) = global;
    let g_raw: Vec<(f64, bool)> = g_windows
        .iter()
        .map(|w| (0.5 * (w.dub_start + w.dub_end) / g_speed, w.matched))
        .collect();
    let mut slots = Vec::new();
    let mut extra = 0usize;
    for k in 0..n_slots {
        let c = half + k as f64 * hop;
        let mut best: Option<Slot> = None;
        let mut far_only = true;
        for (s, tempo, ws) in &per {
            let Some(w) = ws.iter().filter(|w| w.matched).min_by(|a, b| {
                (0.5 * (a.dub_start + a.dub_end) - c)
                    .abs()
                    .total_cmp(&(0.5 * (b.dub_start + b.dub_end) - c).abs())
            }) else {
                continue;
            };
            if (0.5 * (w.dub_start + w.dub_end) - c).abs() > 0.6 * hop {
                continue;
            }
            if (s - g_speed).abs() <= 0.012 {
                far_only = false;
            }
            if best.is_none_or(|b| w.bit_error < b.bit_error) {
                best = Some(Slot {
                    t0: w.dub_start,
                    t1: w.dub_end,
                    speed: *s,
                    offset: w.offset,
                    bit_error: w.bit_error,
                    tempo: *tempo,
                });
            }
        }
        if let Some(b) = best {
            let g_matched = g_raw
                .iter()
                .any(|&(m, ok)| ok && (m - c).abs() <= 0.6 * hop);
            if !g_matched && far_only {
                extra += 1;
            }
            slots.push(b);
        }
    }
    Scan {
        slots,
        n_slots,
        extra,
        speeds,
        secs: t.elapsed().as_secs_f64(),
    }
}

/// A centre-based anchor in raw analysis time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VAnchor {
    /// Chunk centre in the raw dub.
    pub t: f64,
    /// Where that centre is in the reference.
    pub r: f64,
    pub psr: f64,
    /// Speed the chunk was scaled at.
    pub speed: f64,
    /// Scaled by grains (pitch kept) rather than resampled.
    pub grain: bool,
}

/// Grain length (analysis rate samples) of the granular scaling.
const GRAIN: usize = 320;
/// PELT penalty of the variable path, in anchors' worth: a run of 5
/// consistent anchors (20 s at the 4 s hop) may form its own segment, so
/// parts under a minute (whose time-stretched anchors are weaker) are not
/// absorbed by their neighbours. The constant-speed path keeps 8.
const VAR_PENALTY_ANCHORS: f64 = 5.0;
/// Second-pass Huber δ and inlier band (s).
const VAR_DELTA: f64 = 0.03;
const VAR_INLIER: f64 = 0.1;
/// Strong threshold of grain-scaled anchors.
const GRAIN_STRONG_PSR: f64 = 5.0;

struct Gcc<'a> {
    fft: FftCache,
    reference: &'a [f32],
    dub: Signal<'a>,
    sr: f64,
    n_chunk: usize,
    pad: usize,
    opts: PhatOptions,
}

impl Gcc<'_> {
    /// Measures the dub chunk starting near raw time `t0`, scaled to
    /// `speed` (resampled, or by grains when `grain`), around the line `l`.
    fn measure(&self, t0: f64, speed: f64, l: Line, grain: bool) -> Option<VAnchor> {
        let s0 = (t0 * speed * self.sr).round() as i64;
        if s0 < 0 {
            return None;
        }
        let chunk = if grain && speed != 1.0 {
            self.dub.grain_range(speed, s0, self.n_chunk, GRAIN)
        } else {
            self.dub.scaled_range(speed, s0, self.n_chunk)
        };
        if rms(&chunk) < 1e-4 {
            return None;
        }
        let t0 = s0 as f64 / (self.sr * speed);
        let len = self.n_chunk as f64 / self.sr;
        let tc = t0 + 0.5 * len / speed;
        // Expected reference start: the line at the centre, minus half.
        let e = ((l.at(tc) - 0.5 * len) * self.sr).round() as i64;
        let m = measure_in_window(&self.fft, &chunk, self.reference, e, self.pad, &self.opts)?;
        Some(VAnchor {
            t: tc,
            r: (e as f64 + m.pos) / self.sr + 0.5 * len,
            psr: m.psr,
            speed,
            grain,
        })
    }

    fn best_of(&self, t0: f64, speeds: &[f64], l: Line, modes: &[bool]) -> Option<VAnchor> {
        speeds
            .iter()
            .flat_map(|&s| modes.iter().map(move |&g| (s, g)))
            .filter_map(|(s, g)| self.measure(t0, s, l, g))
            .max_by(|a, b| a.psr.total_cmp(&b.psr))
    }
}

/// A probe: the best speed found by GCC around one slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probe {
    pub anchor: VAnchor,
}

impl Probe {
    fn line(&self) -> Line {
        Line {
            speed: self.anchor.speed,
            offset: self.anchor.r - self.anchor.speed * self.anchor.t,
        }
    }
}

fn probe_slot(g: &Gcc<'_>, slot: &Slot, vp: &VSpeedParams) -> Option<Probe> {
    let l = Line {
        speed: slot.speed,
        offset: slot.offset,
    };
    let len = g.n_chunk as f64 / g.sr;
    let t0 = slot.mid() - 0.5 * len / slot.speed;
    let j1 = (vp.probe_range / vp.probe_step).round() as i64;
    let lv1: Vec<f64> = (-j1..=j1)
        .map(|j| slot.speed * (1.0 + j as f64 * vp.probe_step))
        .collect();
    let a1 = g.best_of(t0, &lv1, l, &[false, true])?;
    let s1 = a1.speed;
    let j2 = (vp.probe_step / vp.fine_step).round() as i64;
    let mut lv2: Vec<f64> = (-j2..=j2)
        .filter(|&j| j != 0)
        .map(|j| s1 * (1.0 + j as f64 * vp.fine_step))
        .collect();
    lv2.extend(
        all_ratios()
            .map(|r| r.value)
            .filter(|v| ((v - s1) / s1).abs() <= vp.probe_step * 1.2),
    );
    lv2.push(1.0);
    lv2.retain(|v| ((v - s1) / s1).abs() <= vp.probe_step * 1.2);
    let a2 = g.best_of(t0, &lv2, l, &[a1.grain]);
    let best = match a2 {
        Some(a) if a.psr > a1.psr => a,
        _ => a1,
    };
    Some(Probe { anchor: best })
}

/// The variable-speed analysis result before the MatchMap is assembled.
struct VSeg {
    line: Line,
    measured: f64,
    ratio: SegmentRatio,
    sigma_rel: f64,
    /// Strong inlier anchors (indices into the anchor list).
    inliers: Vec<usize>,
    t_start: f64,
    t_end: f64,
    n_anchors: usize,
    median_psr: f64,
    mad: f64,
}

/// Relative snap tolerance of a segment (stage C): the 2 ms
/// drift rule over the segment, or 3σ of the slope (capped by `snap_tol`).
fn snap_tol(span: f64, sigma_rel: f64, vp: &VSpeedParams) -> f64 {
    (crate::speed::MAX_SNAP_DRIFT / span.max(1.0)).max((3.0 * sigma_rel).min(vp.snap_tol))
}

/// Exact ratio of a measured slope: a candidate (fps or ±5 %) within the
/// tolerance, else the measured value on a 1e-6 grid.
fn ratio_of(measured: f64, tol: f64) -> (f64, SegmentRatio) {
    if (measured - 1.0).abs() < tol {
        return (
            1.0,
            SegmentRatio {
                num: 1,
                den: 1,
                name: Some("1".into()),
            },
        );
    }
    if let Some(c) = snap_exact(measured, tol) {
        return (
            c.value,
            SegmentRatio {
                num: c.num,
                den: c.den,
                name: Some(c.name.to_string()),
            },
        );
    }
    let den = 1_000_000u64;
    let num = (measured * den as f64).round() as u64;
    let g = gcd(num, den);
    (
        num as f64 / den as f64,
        SegmentRatio {
            num: num / g,
            den: den / g,
            name: None,
        },
    )
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

/// Slope of a set of anchors (Theil–Sen) and its relative standard error.
fn slope_of(pts: &[(f64, f64)], cluster: f64) -> Option<(f64, f64)> {
    if pts.len() < 3 {
        return None;
    }
    let span = pts.last()?.0 - pts.first()?.0;
    if span < 6.0 {
        return None;
    }
    let s = theil_sen(pts, (span / 4.0).clamp(4.0, 60.0), cluster)?;
    let ys: Vec<f64> = pts.iter().map(|&(t, r)| r - s * t).collect();
    let mu = median(&ys);
    let sd_r = 1.4826 * mad(&ys, mu);
    let tm = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
    let sd_t = (pts.iter().map(|p| (p.0 - tm).powi(2)).sum::<f64>() / pts.len() as f64).sqrt();
    let sigma = sd_r.max(2e-4) / (sd_t.max(1.0) * (pts.len() as f64).sqrt());
    Some((s, sigma / s))
}

/// Clusters probe speeds (sorted, split at gaps > `gap`, PSR-weighted
/// median per cluster).
fn cluster_speeds(probes: &[Probe], gap: f64) -> Vec<f64> {
    let mut v: Vec<(f64, f64)> = probes
        .iter()
        .map(|p| (p.anchor.speed, p.anchor.psr))
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for x in v {
        if let Some(l) = cur.last()
            && (x.0 - l.0) / l.0 > gap
        {
            out.push(weighted_median(&cur));
            cur.clear();
        }
        cur.push(x);
    }
    if !cur.is_empty() {
        out.push(weighted_median(&cur));
    }
    out
}

/// PELT pass over strong anchors with the slope set; returns segments as
/// (slope, offset, member indices).
fn pass(
    a: &[VAnchor],
    strong: &[usize],
    slopes: &[f64],
    delta: f64,
    inlier: f64,
    p: &SyncParams,
) -> Vec<(f64, f64, Vec<usize>)> {
    if strong.is_empty() || slopes.is_empty() {
        return vec![];
    }
    let t: Vec<f64> = strong.iter().map(|&i| a[i].t).collect();
    let r: Vec<f64> = strong.iter().map(|&i| a[i].r).collect();
    let w: Vec<f64> = strong.iter().map(|&i| a[i].psr.min(30.0)).collect();
    // Capped so a run of weaker (grain-scaled, tempo-changed) anchors can
    // still pay for its own segment next to strong resampled ones.
    let penalty = VAR_PENALTY_ANCHORS * median(&w).min(2.0 * GRAIN_STRONG_PSR);
    let segs = pelt_linear(&t, &r, &w, slopes, penalty, delta, p.loss_cap);
    let mut out = Vec::new();
    let mut s0 = 0;
    for (end, c, mu) in segs {
        let members: Vec<usize> = (s0..end)
            .filter(|&k| (r[k] - c * t[k] - mu).abs() <= inlier)
            .map(|k| strong[k])
            .collect();
        s0 = end;
        if members.len() >= p.min_segment_anchors {
            out.push((c, mu, members));
        }
    }
    out
}

/// Measures every chunk start in `[t_lo, t_hi)` on line `l` (scaled by
/// grains when `grain`).
fn anchors_on_line(
    g: &Gcc<'_>,
    t_lo: f64,
    t_hi: f64,
    hop: f64,
    l: Line,
    grain: bool,
) -> Vec<VAnchor> {
    let len = g.n_chunk as f64 / g.sr;
    let mut starts = Vec::new();
    let mut t0 = (t_lo / hop).floor() * hop;
    while t0 + len / l.speed <= t_hi + 1e-9 {
        if t0 >= t_lo - 1e-9 {
            starts.push(t0);
        }
        t0 += hop;
    }
    starts
        .par_iter()
        .filter_map(|&t0| g.measure(t0, l.speed, l, grain))
        .collect()
}

/// Inputs shared with the constant-speed analysis.
pub(crate) struct Context<'a> {
    pub input: &'a SyncInput<'a>,
    pub rf: &'a Fingerprint,
    /// Global speed and its coarse windows (scaled domain).
    pub global: (f64, &'a [CoarseWindow]),
    /// Constant-speed anchors (scaled domain at `applied`) and the speed.
    pub anchors: &'a [RawAnchor],
    pub applied: f64,
    /// Dub-side unmatched interior time of the constant-speed map (s).
    pub unmatched_interior: f64,
    pub fraction: f64,
}

/// Seconds of dub (raw time) whose local slope (90 s windows of strong
/// constant-speed anchors) differs from the applied speed by more than
/// 3e-4: a speed change too small for the chromaprint scan to see.
pub(crate) fn local_drift(ctx: &Context<'_>, p: &SyncParams) -> f64 {
    let pts: Vec<(f64, f64)> = ctx
        .anchors
        .iter()
        .filter(|a| a.psr >= p.strong_psr)
        .map(|a| (a.u, a.r))
        .collect();
    if pts.len() < 10 {
        return 0.0;
    }
    let end = pts.last().map_or(0.0, |x| x.0);
    let mut drifting: Vec<(f64, f64)> = Vec::new();
    let mut w0 = 0.0;
    while w0 < end {
        let win: Vec<(f64, f64)> = pts
            .iter()
            .copied()
            .filter(|x| x.0 >= w0 && x.0 < w0 + 90.0)
            .collect();
        if win.len() >= 8
            && let [first, .., last] = win[..]
            && last.0 - first.0 >= 45.0
            && let Some(s) = theil_sen(&win, 20.0, 5e-5)
            && (s - 1.0).abs() > 3e-4
        {
            drifting.push((first.0, last.0));
        }
        w0 += 30.0;
    }
    // Union length.
    let mut tot = 0.0;
    let mut cur: Option<(f64, f64)> = None;
    for (a, b) in drifting {
        match cur {
            Some((ca, cb)) if a <= cb => cur = Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                tot += cb - ca;
                cur = Some((a, b));
            }
            None => cur = Some((a, b)),
        }
    }
    if let Some((a, b)) = cur {
        tot += b - a;
    }
    tot / ctx.applied
}

/// Runs the variable-speed analysis when the constant-speed result shows
/// signs of it. Returns the variable map, or None to keep the constant
/// map (with the reason in `notes`).
pub(crate) fn maybe_variable(
    ctx: &Context<'_>,
    p: &SyncParams,
    notes: &mut Vec<String>,
) -> Option<MatchMap> {
    let vp = &p.vspeed;
    if !vp.enabled {
        return None;
    }
    let da = &ctx.input.dub.analysis;
    let rate = da.rate;
    let dur = da.duration_secs();
    let drift = local_drift(ctx, p);
    let drift_trig = drift >= 60.0_f64.max(0.03 * dur);
    let scan_needed = drift_trig || ctx.fraction < vp.scan_below || ctx.unmatched_interior >= 30.0;
    if !scan_needed {
        return None;
    }
    let sc = scan(ctx.rf, da.data, rate, ctx.global, p);
    let extra_trig = sc.extra
        >= vp
            .min_extra_windows
            .max((vp.min_extra_fraction * sc.n_slots as f64).ceil() as usize);
    notes.push(format!(
        "speed scan: {} speeds, {}/{} slots matched, {} only at a distinct speed; local drift {:.0} s ({:.1} s)",
        sc.speeds.len(),
        sc.slots.len(),
        sc.n_slots,
        sc.extra,
        drift,
        sc.secs
    ));
    if !extra_trig && !drift_trig {
        return None;
    }
    let map = analyze_variable(ctx, &sc, p, notes)?;
    let speeds: Vec<f64> = map.segments.iter().map(|s| s.speed).collect();
    let all_same = speeds
        .iter()
        .all(|s| (s - speeds[0]).abs() < 2e-5 && (speeds[0] - ctx.applied).abs() < 2e-5);
    if all_same {
        notes.push(
            "variable-speed analysis found one speed everywhere: kept the constant map".into(),
        );
        return None;
    }
    Some(map)
}

fn analyze_variable(
    ctx: &Context<'_>,
    sc: &Scan,
    p: &SyncParams,
    notes: &mut Vec<String>,
) -> Option<MatchMap> {
    let t_total = Instant::now();
    let vp = &p.vspeed;
    let input = ctx.input;
    let ra = &input.reference.analysis;
    let da = &input.dub.analysis;
    let sr = da.rate as f64;
    let mut timings = Timings::default();
    let mut warnings: Vec<String> = Vec::new();

    let g = Gcc {
        fft: FftCache::default(),
        reference: ra.data,
        dub: Signal::mono(da.data, da.rate),
        sr,
        n_chunk: (p.chunk_secs * sr).round() as usize,
        pad: (p.search_secs * sr).round() as usize,
        opts: PhatOptions {
            beta: p.beta,
            band: p.band_hz.map(|(lo, hi)| (lo, hi, sr)),
            ..Default::default()
        },
    };

    // ---- probes ----
    let t = Instant::now();
    let probes: Vec<Probe> = sc
        .slots
        .par_iter()
        .filter_map(|s| probe_slot(&g, s, vp))
        .collect();
    let strong_probes: Vec<Probe> = probes
        .iter()
        .copied()
        .filter(|q| q.anchor.psr >= p.strong_psr)
        .collect();
    timings.coarse = sc.secs;
    timings.fingerprint = 0.0;
    notes.push(format!(
        "speed probes: {} of {} strong ({:.1} s)",
        strong_probes.len(),
        probes.len(),
        t.elapsed().as_secs_f64()
    ));
    if strong_probes.len() < 2 {
        warnings.push("variable speed: fewer than two strong probes".into());
        return None;
    }

    // ---- anchors at the probe speeds ----
    let t = Instant::now();
    let len = p.chunk_secs;
    let hop = p.hop_secs;
    let dur = da.duration_secs();
    let mut sp_sorted = strong_probes.clone();
    sp_sorted.sort_by(|a, b| a.anchor.t.total_cmp(&b.anchor.t));
    let starts: Vec<f64> = (0..)
        .map(|k| k as f64 * hop)
        .take_while(|t0| t0 + len * 0.96 <= dur)
        .collect();
    let mut anchors: Vec<VAnchor> = starts
        .par_iter()
        .filter_map(|&t0| {
            let tc = t0 + 0.5 * len;
            let i = sp_sorted.partition_point(|q| q.anchor.t < tc);
            let mut lines: Vec<(Line, bool)> = Vec::new();
            for q in [i.checked_sub(1), Some(i)].into_iter().flatten() {
                if let Some(q) = sp_sorted.get(q)
                    && (q.anchor.t - tc).abs() <= 120.0
                {
                    let l = q.line();
                    if !lines.iter().any(|(x, gr)| {
                        *gr == q.anchor.grain
                            && (x.speed - l.speed).abs() < 1e-4
                            && (x.at(tc) - l.at(tc)).abs() < 0.5
                    }) {
                        lines.push((l, q.anchor.grain));
                    }
                }
            }
            lines
                .iter()
                .filter_map(|(l, gr)| g.measure(t0, l.speed, *l, *gr))
                .max_by(|a, b| a.psr.total_cmp(&b.psr))
        })
        .collect();
    anchors.sort_by(|a, b| a.t.total_cmp(&b.t));
    timings.anchors = t.elapsed().as_secs_f64();

    // ---- pass 1: loose, probe-speed slopes ----
    let t = Instant::now();
    // Grain-scaled chunks (tempo-changed audio) correlate less sharply;
    // their line consistency in PELT does the rest.
    let is_strong = |a: &VAnchor| {
        a.psr
            >= if a.grain {
                GRAIN_STRONG_PSR
            } else {
                p.strong_psr
            }
    };
    let strong =
        |a: &[VAnchor]| -> Vec<usize> { (0..a.len()).filter(|&i| is_strong(&a[i])).collect() };
    let mut c1 = cluster_speeds(&strong_probes, 8e-4);
    // The chroma slot speeds too: grain probes pin the speed less well.
    for sl in &sc.slots {
        if c1.iter().all(|c| (c - sl.speed).abs() > 2e-4) {
            c1.push(sl.speed);
        }
    }
    let s1 = strong(&anchors);
    let pass1 = pass(&anchors, &s1, &c1, vp.pass1_delta, vp.pass1_inlier, p);
    // Per region: Theil–Sen slope → exact ratio → re-measured anchors.
    let mut regions: Vec<(f64, f64, Line, bool)> = Vec::new();
    for (c, _, m) in &pass1 {
        let pts: Vec<(f64, f64)> = m.iter().map(|&i| (anchors[i].t, anchors[i].r)).collect();
        let (slope, sig) = slope_of(&pts, 1e-4).unwrap_or((*c, 1e-3));
        let span = pts.last().map_or(0.0, |l| l.0) - pts.first().map_or(0.0, |f| f.0);
        let tol = snap_tol(span, sig, vp);
        let (s, _) = ratio_of(slope, tol);
        let ys: Vec<(f64, f64)> = m
            .iter()
            .map(|&i| (anchors[i].r - s * anchors[i].t, anchors[i].psr.min(30.0)))
            .collect();
        let o = weighted_median(&ys);
        let t_lo = anchors[m[0]].t - 0.5 * len / s - hop;
        let t_hi = anchors[*m.last().unwrap()].t + 0.5 * len / s + hop;
        // Grain or resample: what most of the region's anchors locked with.
        let grains = m.iter().filter(|&&i| anchors[i].grain).count();
        regions.push((
            t_lo,
            t_hi,
            Line {
                speed: s,
                offset: o,
            },
            2 * grains > m.len(),
        ));
    }
    let mut re: Vec<VAnchor> = Vec::new();
    for (lo, hi, l, gr) in &regions {
        re.extend(anchors_on_line(&g, lo.max(0.0), hi.min(dur), hop, *l, *gr));
    }
    // Chunks outside every region keep their first measurement.
    for a in &anchors {
        if !regions.iter().any(|(lo, hi, _, _)| a.t >= *lo && a.t < *hi) {
            re.push(*a);
        }
    }
    re.sort_by(|a, b| a.t.total_cmp(&b.t));
    // De-duplicate chunks measured by two overlapping regions: keep the
    // stronger.
    let mut anchors: Vec<VAnchor> = Vec::new();
    for a in re {
        if let Some(l) = anchors.last_mut()
            && (l.t - a.t).abs() < 0.25 * hop
        {
            if a.psr > l.psr {
                *l = a;
            }
            continue;
        }
        anchors.push(a);
    }

    // ---- pass 2: tight, exact slopes ----
    let mut c2: Vec<f64> = Vec::new();
    for (_, _, l, _) in &regions {
        if c2.iter().all(|c| (c - l.speed).abs() > 2e-5) {
            c2.push(l.speed);
        }
    }
    let s2 = strong(&anchors);
    // Time-stretched audio jitters by tens of ms (WSOLA): a wider inlier
    // band; resampled segments are still refined at 48 kHz.
    let pass2 = pass(&anchors, &s2, &c2, VAR_DELTA, VAR_INLIER, p);
    let mut segs: Vec<VSeg> = Vec::new();
    for (c, _mu, m) in pass2 {
        let pts: Vec<(f64, f64)> = m.iter().map(|&i| (anchors[i].t, anchors[i].r)).collect();
        let (measured, sig) = slope_of(&pts, 2e-5).unwrap_or((c, 1e-3));
        let span = pts.last().map_or(0.0, |l| l.0) - pts.first().map_or(0.0, |f| f.0);
        let tol = snap_tol(span, sig, vp);
        let (s, ratio) = ratio_of(measured, tol);
        let ys: Vec<(f64, f64)> = m
            .iter()
            .map(|&i| (anchors[i].r - s * anchors[i].t, anchors[i].psr.min(30.0)))
            .collect();
        let o = weighted_median(&ys);
        let inl: Vec<usize> = m
            .into_iter()
            .filter(|&i| (anchors[i].r - s * anchors[i].t - o).abs() <= VAR_INLIER)
            .collect();
        if inl.len() < p.min_segment_anchors {
            continue;
        }
        let t_start = anchors[inl[0]].t - 0.5 * len / s;
        let t_end = anchors[*inl.last().unwrap()].t + 0.5 * len / s;
        if t_end - t_start < vp.min_segment_secs {
            continue;
        }
        let offs: Vec<f64> = inl
            .iter()
            .map(|&i| anchors[i].r - s * anchors[i].t)
            .collect();
        let psrs: Vec<f64> = inl.iter().map(|&i| anchors[i].psr).collect();
        segs.push(VSeg {
            line: Line {
                speed: s,
                offset: o,
            },
            measured,
            ratio,
            sigma_rel: sig,
            n_anchors: anchors
                .iter()
                .filter(|a| a.t >= t_start && a.t < t_end)
                .count(),
            median_psr: median(&psrs),
            mad: mad(&offs, o),
            inliers: inl,
            t_start,
            t_end,
        });
    }
    // Merge neighbours on the same line (jitter).
    let mut merged: Vec<VSeg> = Vec::new();
    for s in segs {
        if let Some(l) = merged.last_mut()
            && (l.line.speed - s.line.speed).abs() < 2e-5
            && (l.line.at(s.t_start) - s.line.at(s.t_start)).abs() < p.merge_tol
        {
            l.inliers.extend(s.inliers);
            l.t_end = s.t_end;
            l.n_anchors += s.n_anchors;
            continue;
        }
        merged.push(s);
    }
    let segs = merged;
    timings.segment = t.elapsed().as_secs_f64();
    if segs.is_empty() {
        warnings.push("variable speed: no segment".into());
        return None;
    }

    // ---- refinement at 48 kHz ----
    let t = Instant::now();
    let refined = refine_variable(input, &segs, &anchors, p, &mut warnings);
    timings.refine = t.elapsed().as_secs_f64();

    // ---- assemble in stream-frame time ----
    let ref_info = input.reference.info.clone();
    let dub_info = input.dub.info.clone();
    let dl = dub_info.lead_secs();
    let rl = ref_info.lead_secs();
    let mut segments: Vec<Segment> = Vec::new();
    for (vs, (line, start, end)) in segs.iter().zip(refined) {
        let s = line.speed;
        let mk = |b: &RBound| Boundary {
            dub_t: b.u + dl,
            coarse_dub_t: b.coarse_u + dl,
            refined: b.refined,
            contrast: b.contrast,
            needs_review: b.review,
            note: b.note.clone(),
        };
        let spanned = ((vs.t_end - vs.t_start - len / s) / hop + 1.0).max(1.0);
        let conf = (vs.inliers.len() as f64 / spanned).min(1.0) * (vs.median_psr / 20.0).min(1.0);
        let speed_conf = (vs.inliers.len() as f64 / (vs.inliers.len() as f64 + 5.0))
            * (1.0 - vs.sigma_rel / 2e-4).clamp(0.0, 1.0);
        segments.push(Segment {
            dub_start: start.u + dl,
            dub_end: end.u + dl,
            ref_start: line.at(start.u) + rl,
            ref_end: line.at(end.u) + rl,
            speed: s,
            ratio: Some(vs.ratio.clone()),
            measured_speed: Some(vs.measured),
            speed_confidence: Some(speed_conf),
            pitch: None,
            offset: line.offset + rl - s * dl,
            offset_coarse: vs.line.offset + rl - s * dl,
            offset_refined: (line.offset - vs.line.offset).abs() > 0.0,
            n_anchors: vs.n_anchors,
            n_strong: vs.inliers.len(),
            median_psr: vs.median_psr,
            mad_ms: vs.mad * 1000.0,
            confidence: conf,
            start: mk(&start),
            end: mk(&end),
            weak_spans: vec![],
        });
    }

    // ---- pitch class ----
    let t = Instant::now();
    if let (Some(rp), Some(dp)) = (&input.reference.preview, &input.dub.preview) {
        let classes: Vec<Option<SegmentPitch>> = segments
            .par_iter()
            .map(|sg| {
                if (sg.speed - 1.0).abs() < vp.pitch_min_speed_diff {
                    return None;
                }
                // Back to analysis (decoded) time.
                let l = Line {
                    speed: sg.speed,
                    offset: sg.offset - rl + sg.speed * dl,
                };
                Some(classify_pitch(
                    rp,
                    dp,
                    l,
                    sg.dub_start - dl,
                    sg.dub_end - dl,
                    vp,
                ))
            })
            .collect();
        for (sg, c) in segments.iter_mut().zip(classes) {
            sg.pitch = c;
        }
    } else {
        warnings.push("no 48 kHz preview PCM: pitch classes not measured".into());
    }
    let pitch_secs = t.elapsed().as_secs_f64();
    notes.push(format!("pitch classes: {pitch_secs:.1} s"));

    let gaps = classify_gaps(&mut segments, &ref_info, &dub_info, p);
    for (k, sg) in segments.iter().enumerate() {
        if sg.needs_pitch_review() {
            warnings.push(format!(
                "segment {k} (dub {:.1}–{:.1} s, {}): pitch was preserved or is unclear — review (never time-stretched automatically)",
                sg.dub_start,
                sg.dub_end,
                sg.speed_label()
            ));
        }
    }
    let anchors_out = anchors
        .iter()
        .map(|a| Anchor {
            dub_t: a.t + dl,
            ref_t: a.r + rl,
            psr: a.psr,
            beta: p.beta,
            strong: is_strong(a),
        })
        .collect();
    let coarse = sc
        .slots
        .iter()
        .map(|s| CoarseWindow {
            dub_start: s.t0,
            dub_end: s.t1,
            offset: s.offset,
            votes: 0,
            bit_error: s.bit_error,
            runner_up: None,
            matched: true,
        })
        .collect();
    let n_strong = anchors.iter().filter(|a| is_strong(a)).count();
    timings.total = t_total.elapsed().as_secs_f64();
    warnings.extend(notes.iter().cloned());
    Some(MatchMap {
        version: MATCHMAP_VERSION,
        time_base: TimeBase::StreamFrame,
        reference: ref_info,
        dub: dub_info,
        speed: SpeedModel {
            kind: SpeedKind::Variable,
            applied: 1.0,
            ratio_name: None,
            measured: 1.0,
            search_speed: 1.0,
            anchors_used: n_strong,
            needs_confirmation: false,
        },
        segments,
        gaps,
        anchors: anchors_out,
        coarse,
        warnings,
        timings,
        params: p.clone(),
    })
}

/// Refines offsets and boundaries of the variable segments (analysis
/// time). Returns per segment its refined line and edges.
fn refine_variable(
    input: &SyncInput<'_>,
    segs: &[VSeg],
    anchors: &[VAnchor],
    p: &SyncParams,
    warnings: &mut Vec<String>,
) -> Vec<(Line, RBound, RBound)> {
    let u_max = input.dub.analysis.duration_secs();
    let r_max = input.reference.analysis.duration_secs();
    let mut ext: Vec<(f64, f64)> = segs.iter().map(|s| (s.t_start, s.t_end)).collect();
    for k in 1..ext.len() {
        if ext[k].0 < ext[k - 1].1 {
            let mid = 0.5 * (ext[k].0 + ext[k - 1].1);
            ext[k - 1].1 = mid;
            ext[k].0 = mid;
        }
    }
    let (Some(rp), Some(dp)) = (&input.reference.preview, &input.dub.preview) else {
        warnings.push("no 48 kHz preview PCM: boundaries not refined".into());
        return segs
            .iter()
            .zip(&ext)
            .map(|(s, &(a, b))| {
                (
                    s.line,
                    RBound::coarse(a, "not refined (no 48 kHz PCM)"),
                    RBound::coarse(b, "not refined (no 48 kHz PCM)"),
                )
            })
            .collect();
    };
    let refiner = Refiner {
        reference: *rp,
        dub: *dp,
        speed: 1.0,
        window: p.refine_window,
        step: p.refine_step,
        lag: 4,
    };
    // Valid raw-time range of a line: both signals exist.
    let valid = |l: Line| {
        (
            (-l.offset / l.speed).max(0.0),
            u_max.min((r_max - l.offset) / l.speed),
        )
    };
    let lines: Vec<Line> = segs
        .iter()
        .map(|s| {
            let mut best: Vec<&VAnchor> = s.inliers.iter().map(|&i| &anchors[i]).collect();
            best.sort_by(|a, b| b.psr.total_cmp(&a.psr));
            // 4 s chunks centred on the strongest anchors.
            let starts: Vec<f64> = best.iter().take(5).map(|a| a.t - 2.0 / s.line.speed).collect();
            match refiner.line_offset(s.line, &starts, 0.003) {
                Some(o) if (o - s.line.offset).abs() < 0.002 => Line {
                    speed: s.line.speed,
                    offset: o,
                },
                Some(o) => {
                    warnings.push(format!(
                        "segment at offset {:.4} (×{:.6}): 48 kHz offset {o:.4} disagrees; kept 8 kHz",
                        s.line.offset, s.line.speed
                    ));
                    s.line
                }
                None => s.line,
            }
        })
        .collect();
    // Seamless speed switches: neighbours on different lines whose lines
    // cross inside the gap between them play one continuous dub (no
    // content missing on either side); the gap is only where anchors were
    // too weak. Their boundary is the crossing.
    let mut seamless: Vec<Option<f64>> = vec![None; segs.len()];
    for k in 0..segs.len().saturating_sub(1) {
        let (a, b) = (lines[k], lines[k + 1]);
        if (a.speed - b.speed).abs() < 1e-6 {
            continue;
        }
        let x = (b.offset - a.offset) / (a.speed - b.speed);
        // The coarse extents reach a chunk (plus a hop) past the true edge.
        let m = 2.0 + p.chunk_secs + p.hop_secs;
        if x >= ext[k].1 - m && x <= ext[k + 1].0 + m && x > ext[k].0 && x < ext[k + 1].1 {
            ext[k].1 = x;
            ext[k + 1].0 = x;
            seamless[k] = Some(x);
        }
    }
    let r = p.refine_radius;
    let n = segs.len();
    let mut starts: Vec<RBound> = (0..n).map(|k| RBound::coarse(ext[k].0, "")).collect();
    let mut ends: Vec<RBound> = (0..n).map(|k| RBound::coarse(ext[k].1, "")).collect();
    {
        let l = lines[0];
        let (vlo, vhi) = valid(l);
        let s = ext[0].0;
        let lo = (s - (r - 2.0)).max(vlo);
        let hi = (s + r + 2.0).min(ext[0].1).min(vhi);
        let tie = if lo <= vlo + 1e-9 {
            Tie::Early
        } else {
            Tie::Middle
        };
        starts[0] = bound_from(refiner.line_fit_start(l, lo, hi, tie), s, lo, vlo, p);
    }
    for k in 0..n {
        let l = lines[k];
        let (_, vhi) = valid(l);
        if k + 1 == n {
            let e = ext[k].1;
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (e + r - 2.0).min(vhi);
            let tie = if hi >= vhi - 1e-9 {
                Tie::Late
            } else {
                Tie::Middle
            };
            ends[k] = bound_from(refiner.line_fit_end(l, lo, hi, tie), e, hi, vhi, p);
            continue;
        }
        let l2 = lines[k + 1];
        let (e, s2) = (ext[k].1, ext[k + 1].0);
        if s2 - e < 4.0 {
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (s2 + r + 2.0).min(ext[k + 1].1);
            let fit = refiner.line_fit_switch(l, l2, lo, hi);
            let mut b = bound_from(fit, 0.5 * (e + s2), f64::NAN, f64::NAN, p);
            if let Some(x) = seamless[k] {
                // Near a seamless switch both lines play almost the same
                // material, so the waveform fit discriminates poorly
                // (and not at all for time-stretched audio). The crossing
                // is exact to the lines' precision; the timing error of a
                // boundary misplaced by Δt is only |Δspeed|·Δt.
                b = RBound {
                    u: x,
                    coarse_u: x,
                    refined: true,
                    contrast: b.contrast,
                    review: false,
                    note: Some(format!(
                        "seamless speed switch at the line crossing (waveform fit {:+.3} s, contrast {:.2})",
                        b.u - x,
                        b.contrast
                    )),
                };
            }
            ends[k] = b.clone();
            starts[k + 1] = b;
        } else {
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (e + r - 2.0).min(s2);
            ends[k] = bound_from(
                refiner.line_fit_end(l, lo, hi, Tie::Middle),
                e,
                f64::NAN,
                f64::NAN,
                p,
            );
            let lo = (s2 - r + 2.0).max(e);
            let hi = (s2 + r + 2.0).min(ext[k + 1].1);
            starts[k + 1] = bound_from(
                refiner.line_fit_start(l2, lo, hi, Tie::Middle),
                s2,
                f64::NAN,
                f64::NAN,
                p,
            );
            if starts[k + 1].u < ends[k].u {
                let mid = 0.5 * (starts[k + 1].u + ends[k].u);
                for b in [&mut ends[k], &mut starts[k + 1]] {
                    b.u = mid;
                    b.review = true;
                    b.note = Some("end and start fits crossed".into());
                }
            }
        }
    }
    (0..n)
        .map(|k| (lines[k], starts[k].clone(), ends[k].clone()))
        .collect()
}

/// Pitch class of one segment: the dub's bed, only *time*-aligned to the
/// reference (frame centres on the segment's line, no resampling), shows
/// `12·log2(speed)` semitones when the speed change was a resample and 0
/// when the pitch was preserved.
pub(crate) fn classify_pitch(
    reference: &Signal<'_>,
    dub: &Signal<'_>,
    l: Line,
    t_start: f64,
    t_end: f64,
    vp: &VSpeedParams,
) -> SegmentPitch {
    let sr = dub.rate as f64;
    let pp = PitchParams {
        max_semitones: 2.0,
        cents_step: 2.0,
        max_frames: vp.pitch_max_frames,
        ..PitchParams::default()
    };
    let fft = pp.fft;
    let half = fft as f64 / (2.0 * sr);
    let span = (t_end - t_start - 2.0 * half - 1.0).max(0.0);
    let n = ((span * sr) / pp.hop as f64).floor() as usize + 1;
    let n = n.min(vp.pitch_max_frames);
    let step = if n > 1 { span / (n - 1) as f64 } else { 0.0 };
    let frames = (0..n).map(|i| {
        let tc = t_start + 0.5 + half + i as f64 * step;
        let d0 = ((tc - half) * sr).round() as i64;
        let r0 = ((l.at(tc) - half) * reference.rate as f64).round() as i64;
        (dub.mono_range(d0, fft), reference.mono_range(r0, fft))
    });
    let res = pitch_measure(frames, dub.rate, &pp);
    let expected = 12.0 * l.speed.log2();
    let m = res.offset_semitones;
    let (class, confidence) = crate::pitch::pitch_class(&res, expected, vp.pitch_tolerance);
    SegmentPitch {
        class,
        measured_semitones: if m.is_finite() { m } else { 0.0 },
        expected_semitones: expected,
        frames_used: res.frames_used,
        peak: if res.peak.is_finite() { res.peak } else { 0.0 },
        confidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_speed_list() {
        let s = scan_speeds(&VSpeedParams::default());
        assert_eq!(s[0], 1.0);
        assert!(s.contains(&0.95) && s.contains(&1.05));
        assert!(s.len() <= 20, "{s:?}");
        for w in [0.92, 1.08, 1.03] {
            assert!(s.iter().any(|x| (x - w).abs() < 0.004), "{w} {s:?}");
        }
    }

    #[test]
    fn ratios_snap_to_exact_candidates() {
        let (v, r) = ratio_of(1.050_01, 6e-5);
        assert_eq!((r.num, r.den), (21, 20));
        assert_eq!(v, 1.05);
        let (_, r) = ratio_of(1.0 / 0.95 + 3e-5, 6e-5);
        assert_eq!((r.num, r.den, r.name.as_deref()), (20, 19, Some("1/0.95")));
        let (v, r) = ratio_of(1.0123, 6e-5);
        assert!(r.name.is_none() && (v - 1.0123).abs() < 1e-9);
        assert_eq!(ratio_of(1.000_01, 6e-5).1.num, 1);
    }
}
