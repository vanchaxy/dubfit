//! The sync analysis pipeline: stages A–E → [`MatchMap`].

use std::time::Instant;

use rayon::prelude::*;

use crate::anchors::{RawAnchor, fine_anchors};
use crate::error::SyncError;
use crate::fingerprint::{CoarseWindow, Fingerprint, coarse_windows, fingerprint};
use crate::model::*;
use crate::params::{STANDARD_RATIOS, SyncParams};
use crate::refine::{Refiner, Tie};
use crate::segment::{RawSegment, segment};
use crate::signal::{Signal, time_scale};
use crate::source::Track;

use crate::speed::{slope_sigma, snap_drift, theil_sen};

/// One side of an analysis.
#[derive(Debug, Clone)]
pub struct TrackInput<'a> {
    /// Mono analysis PCM (8 kHz in the app; any rate works).
    pub analysis: Signal<'a>,
    /// 48 kHz preview PCM for Stage E (any channel count). Without it,
    /// boundaries stay coarse and are flagged for review.
    pub preview: Option<Signal<'a>>,
    pub info: TrackInfo,
}

#[derive(Debug, Clone)]
pub struct SyncInput<'a> {
    pub reference: TrackInput<'a>,
    pub dub: TrackInput<'a>,
    /// Optional speed hint (`probe::diagnose::fps_hint` value), tried in
    /// the coarse search.
    pub speed_hint: Option<f64>,
}

/// The matcher's own steps, reported as they start:
/// `"fingerprints"` (Stage A), `"anchors"` (Stage B), `"refine"` (Stage E).
pub type Progress<'a> = &'a (dyn Fn(&'static str) + Sync);

/// Analyses two loaded [`Track`]s.
pub fn analyze_tracks(
    reference: &Track,
    dub: &Track,
    p: &SyncParams,
) -> Result<MatchMap, SyncError> {
    analyze_tracks_with(reference, dub, p, &|_| {})
}

/// [`analyze_tracks`] with the matcher's steps reported to `progress`.
pub fn analyze_tracks_with(
    reference: &Track,
    dub: &Track,
    p: &SyncParams,
    progress: Progress<'_>,
) -> Result<MatchMap, SyncError> {
    let input = SyncInput {
        reference: TrackInput {
            analysis: reference.analysis_signal()?,
            preview: reference.preview_signal(),
            info: reference.info.clone(),
        },
        dub: TrackInput {
            analysis: dub.analysis_signal()?,
            preview: dub.preview_signal(),
            info: dub.info.clone(),
        },
        speed_hint: None,
    };
    let mut map = analyze_with(&input, p, progress)?;
    map.timings.load = reference.load_secs + dub.load_secs;
    let mut w = reference.warnings.clone();
    w.extend(dub.warnings.iter().cloned());
    w.append(&mut map.warnings);
    map.warnings = w;
    Ok(map)
}

struct Coarse {
    speed: f64,
    dub: Vec<f32>,
    windows: Vec<CoarseWindow>,
    fraction: f64,
}

fn coarse_at(rf: &Fingerprint, dub: &[f32], rate: u32, speed: f64, p: &SyncParams) -> Coarse {
    let scaled = time_scale(dub, speed);
    let df = fingerprint(&scaled, rate);
    let windows = coarse_windows(rf, &df, &p.coarse);
    let fraction = if windows.is_empty() {
        0.0
    } else {
        windows.iter().filter(|w| w.matched).count() as f64 / windows.len() as f64
    };
    Coarse {
        speed,
        dub: scaled,
        windows,
        fraction,
    }
}

/// Runs stages A–E.
pub fn analyze(input: &SyncInput<'_>, p: &SyncParams) -> Result<MatchMap, SyncError> {
    analyze_with(input, p, &|_| {})
}

/// [`analyze`] with the matcher's steps reported to `progress`.
pub fn analyze_with(
    input: &SyncInput<'_>,
    p: &SyncParams,
    progress: Progress<'_>,
) -> Result<MatchMap, SyncError> {
    let t_total = Instant::now();
    let mut timings = Timings::default();
    let mut warnings = Vec::new();
    let ra = &input.reference.analysis;
    let da = &input.dub.analysis;
    for s in [ra, da] {
        if s.channels != 1 {
            return Err(SyncError::BadAnalysisPcm {
                channels: s.channels,
                rate: s.rate,
            });
        }
    }
    if ra.rate != da.rate {
        return Err(SyncError::BadAnalysisPcm {
            channels: 1,
            rate: da.rate,
        });
    }
    let rate = ra.rate;
    let min_secs = p.chunk_secs * 2.0;
    for s in [ra, da] {
        if s.duration_secs() < min_secs {
            return Err(SyncError::TooShort {
                secs: s.duration_secs(),
            });
        }
    }

    // ---- Stage A (+ speed search) ----
    progress("fingerprints");
    let t = Instant::now();
    let (rf, mut coarse) = rayon::join(
        || fingerprint(ra.data, rate),
        || {
            let df = fingerprint(da.data, rate);
            (da.data.to_vec(), df)
        },
    );
    timings.fingerprint = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let windows = coarse_windows(&rf, &coarse.1, &p.coarse);
    let fraction =
        windows.iter().filter(|w| w.matched).count() as f64 / windows.len().max(1) as f64;
    let mut best = Coarse {
        speed: 1.0,
        dub: std::mem::take(&mut coarse.0),
        windows,
        fraction,
    };
    let hint = input
        .speed_hint
        .filter(|h| (h - 1.0).abs() > p.same_fps_tol);
    if best.fraction < p.speed_search_below || hint.is_some() {
        let mut speeds: Vec<f64> = STANDARD_RATIOS.iter().map(|r| r.value).collect();
        if let Some(h) = hint
            && !speeds.iter().any(|s| (s - h).abs() < p.ratio_tol)
        {
            speeds.push(h);
        }
        let tried: Vec<Coarse> = speeds
            .par_iter()
            .map(|&s| coarse_at(&rf, da.data, rate, s, p))
            .collect();
        if let Some(c) = tried
            .into_iter()
            .max_by(|a, b| a.fraction.total_cmp(&b.fraction))
            && c.fraction > (best.fraction * 1.5).max(best.fraction + 0.15)
        {
            warnings.push(format!(
                "coarse search: speed {:.7} matched {:.0}% of windows (1.0: {:.0}%)",
                c.speed,
                c.fraction * 100.0,
                best.fraction * 100.0
            ));
            best = c;
        }
    }
    timings.coarse = t.elapsed().as_secs_f64();
    if best.fraction < 0.05 {
        warnings.push(format!(
            "only {:.0}% of coarse windows matched",
            best.fraction * 100.0
        ));
    }

    // ---- Stage B ----
    progress("anchors");
    let t = Instant::now();
    let mut anchors = fine_anchors(ra.data, &best.dub, rate, &best.windows, p);
    timings.anchors = t.elapsed().as_secs_f64();

    // ---- Stage C ----
    let t = Instant::now();
    let (speed, anchors_used) = fit_speed(&anchors, best.speed, p, &mut warnings);
    if (speed.applied - best.speed).abs() > p.same_fps_tol * 0.5 {
        // Re-run A and B in the newly scaled domain (once).
        best = coarse_at(&rf, da.data, rate, speed.applied, p);
        anchors = fine_anchors(ra.data, &best.dub, rate, &best.windows, p);
        best.speed = speed.applied;
    }
    timings.speed = t.elapsed().as_secs_f64();
    let applied = speed.applied;
    let speed = SpeedModel {
        search_speed: best.speed,
        anchors_used,
        ..speed
    };

    // The user's sync points: fixed strong anchors.
    {
        let (dl, rl) = (input.dub.info.lead_secs(), input.reference.info.lead_secs());
        for &(d, r) in &p.fixed {
            anchors.push(RawAnchor {
                u: (d - dl) * applied,
                r: r - rl,
                psr: FIXED_PSR,
                beta: 1.0,
                coarse_strong: true,
            });
        }
    }

    // ---- Stage D ----
    let t = Instant::now();
    anchors.sort_by(|a, b| a.u.total_cmp(&b.u));
    let raw = segment(&anchors, p);
    timings.segment = t.elapsed().as_secs_f64();
    if raw.is_empty() {
        // Nothing at one speed: the whole dub may be at a speed the
        // standard-ratio search does not try.
        let ctx = crate::vspeed::Context {
            input,
            rf: &rf,
            global: (best.speed, &best.windows),
            anchors: &anchors,
            applied,
            unmatched_interior: da.duration_secs(),
            fraction: best.fraction,
        };
        let mut notes = Vec::new();
        if let Some(v) = crate::vspeed::maybe_variable(&ctx, p, &mut notes) {
            return Ok(v);
        }
        return Err(SyncError::NoMatch);
    }

    // ---- Stage E ----
    progress("refine");
    let t = Instant::now();
    let u_max = best.dub.len() as f64 / rate as f64;
    let r_max = ra.duration_secs();
    let refined = refine_all(
        input,
        &raw,
        &anchors,
        applied,
        u_max,
        r_max,
        p,
        &mut warnings,
    );
    timings.refine = t.elapsed().as_secs_f64();

    // ---- Build the map in stream-frame time ----
    let ref_info = input.reference.info.clone();
    let dub_info = input.dub.info.clone();
    let dl = dub_info.lead_secs();
    let rl = ref_info.lead_secs();
    let to_dub = |u: f64| u / applied + dl;
    let to_ref = |r: f64| r + rl;
    let mut segments: Vec<Segment> = refined
        .into_iter()
        .zip(&raw)
        .map(|(rs, raw)| {
            let o_stream = rs.offset + rl - applied * dl;
            let mk = |b: &RBound| Boundary {
                dub_t: to_dub(b.u),
                coarse_dub_t: to_dub(b.coarse_u),
                refined: b.refined,
                contrast: b.contrast,
                needs_review: b.review,
                note: b.note.clone(),
            };
            let chunks_spanned =
                ((raw.u_end - raw.u_start - p.chunk_secs) / p.hop_secs + 1.0).max(1.0);
            let conf = (raw.inliers.len() as f64 / chunks_spanned).min(1.0)
                * (raw.median_psr / 20.0).min(1.0);
            Segment {
                dub_start: to_dub(rs.start.u),
                dub_end: to_dub(rs.end.u),
                ref_start: to_ref(rs.start.u + rs.offset),
                ref_end: to_ref(rs.end.u + rs.offset),
                speed: applied,
                ratio: None,
                measured_speed: None,
                speed_confidence: None,
                pitch: None,
                offset: o_stream,
                offset_coarse: raw.offset + rl - applied * dl,
                offset_refined: rs.offset_refined,
                n_anchors: raw.n_anchors,
                n_strong: raw.inliers.len(),
                median_psr: raw.median_psr,
                mad_ms: raw.mad * 1000.0,
                confidence: conf,
                start: mk(&rs.start),
                end: mk(&rs.end),
                weak_spans: raw
                    .weak_spans
                    .iter()
                    .map(|&(a, b)| (to_dub(a), to_dub(b)))
                    .collect(),
            }
        })
        .collect();
    for s in &segments {
        for &(a, b) in &s.weak_spans {
            warnings.push(format!(
                "dub {a:.1}–{b:.1} s: no strong anchors, bridged (same offset on both sides)"
            ));
        }
    }
    // A constant non-unit speed: is the dub resampled (pitch moved) or a
    // pitch-corrected master (tempo-changed)? Decides the speed/tempo
    // split of the retime.
    if (applied - 1.0).abs() >= p.vspeed.pitch_min_speed_diff
        && let (Some(rp), Some(dp)) = (&input.reference.preview, &input.dub.preview)
    {
        for sg in &mut segments {
            let l = crate::refine::Line {
                speed: applied,
                offset: sg.offset - rl + applied * dl,
            };
            sg.pitch = Some(crate::vspeed::classify_pitch(
                rp,
                dp,
                l,
                sg.dub_start - dl,
                sg.dub_end - dl,
                &p.vspeed,
            ));
        }
    }
    let gaps = classify_gaps(&mut segments, &ref_info, &dub_info, p);

    let anchors_out = anchors
        .iter()
        .map(|a| Anchor {
            dub_t: to_dub(a.u),
            ref_t: to_ref(a.r),
            psr: a.psr,
            beta: a.beta,
            strong: a.psr >= p.strong_psr,
        })
        .collect();
    timings.total = t_total.elapsed().as_secs_f64();
    let map = MatchMap {
        version: MATCHMAP_VERSION,
        time_base: TimeBase::StreamFrame,
        reference: ref_info,
        dub: dub_info,
        speed,
        segments,
        gaps,
        anchors: anchors_out,
        coarse: best.windows,
        warnings,
        timings,
        params: p.clone(),
    };

    // ---- variable speed? ----
    let unmatched_interior: f64 = map
        .gaps
        .iter()
        .filter(|g| !matches!(g.kind, GapKind::Intro | GapKind::Outro))
        .map(|g| g.dub_len().max(0.0))
        .sum::<f64>()
        + map
            .segments
            .iter()
            .flat_map(|s| s.weak_spans.iter().map(|(a, b)| b - a))
            .sum::<f64>();
    let ctx = crate::vspeed::Context {
        input,
        rf: &rf,
        global: (best.speed, &map.coarse),
        anchors: &anchors,
        applied,
        unmatched_interior,
        fraction: best.fraction,
    };
    let mut notes = Vec::new();
    if let Some(mut v) = crate::vspeed::maybe_variable(&ctx, p, &mut notes) {
        v.timings.load = map.timings.load;
        v.timings.fingerprint += map.timings.fingerprint;
        v.timings.total += map.timings.total;
        return Ok(v);
    }
    let mut map = map;
    map.warnings.extend(notes);
    Ok(map)
}

/// The PSR given to a sync point's anchor: far above any measured one.
pub const FIXED_PSR: f64 = 1000.0;

/// Runs the matcher on a window of each track: the reference's
/// `[ref_win.0, ref_win.1)` against the dub's `[dub_win.0, dub_win.1)`
/// (stream seconds), at one speed (no speed search, no variable speed),
/// with `p.fixed` in absolute stream seconds. The map comes back in the
/// tracks' absolute stream-frame time, its gaps classified against the
/// whole tracks.
pub fn analyze_window(
    reference: &Track,
    dub: &Track,
    ref_win: (f64, f64),
    dub_win: (f64, f64),
    p: &SyncParams,
) -> Result<MatchMap, SyncError> {
    // Slices start on a whole decoded second, so the analysis and the
    // preview slices start at the same instant.
    fn slice<'a>(sig: &Signal<'a>, from: f64, to: f64) -> (Signal<'a>, f64) {
        let lead = sig.lead_secs();
        let a = ((from - lead).max(0.0)).floor();
        let b = (to - lead).max(a);
        let n = sig.frames();
        let i0 = ((a * sig.rate as f64) as usize).min(n);
        let i1 = ((b * sig.rate as f64).ceil() as usize).clamp(i0, n);
        let ch = sig.channels;
        (
            Signal {
                data: &sig.data[i0 * ch..i1 * ch],
                channels: ch,
                rate: sig.rate,
                lead_samples: sig.lead_samples,
            },
            a,
        )
    }
    let ra = reference.analysis_signal()?;
    let da = dub.analysis_signal()?;
    let (ras, r0) = slice(&ra, ref_win.0, ref_win.1);
    let (das, d0) = slice(&da, dub_win.0, dub_win.1);
    let rp = reference
        .preview_signal()
        .map(|s| slice(&s, ref_win.0, ref_win.1).0);
    let dp = dub
        .preview_signal()
        .map(|s| slice(&s, dub_win.0, dub_win.1).0);
    let mut q = p.clone();
    q.speed_search_below = 0.0;
    q.vspeed.enabled = false;
    q.fixed = p
        .fixed
        .iter()
        .filter(|(d, r)| *d >= dub_win.0 && *d < dub_win.1 && *r >= ref_win.0 && *r < ref_win.1)
        .map(|&(d, r)| (d - d0, r - r0))
        .collect();
    let input = SyncInput {
        reference: TrackInput {
            analysis: ras,
            preview: rp,
            info: reference.info.clone(),
        },
        dub: TrackInput {
            analysis: das,
            preview: dp,
            info: dub.info.clone(),
        },
        speed_hint: None,
    };
    let mut map = analyze(&input, &q)?;
    for s in &mut map.segments {
        s.dub_start += d0;
        s.dub_end += d0;
        s.ref_start += r0;
        s.ref_end += r0;
        s.offset += r0 - s.speed * d0;
        s.offset_coarse += r0 - s.speed * d0;
        s.start.dub_t += d0;
        s.start.coarse_dub_t += d0;
        s.end.dub_t += d0;
        s.end.coarse_dub_t += d0;
        for w in &mut s.weak_spans {
            w.0 += d0;
            w.1 += d0;
        }
    }
    for a in &mut map.anchors {
        a.dub_t += d0;
        a.ref_t += r0;
    }
    map.coarse.clear();
    map.gaps = classify_gaps(&mut map.segments, &reference.info, &dub.info, &q);
    map.params = p.clone();
    Ok(map)
}

/// Stage C on anchors measured at `search_speed`.
fn fit_speed(
    anchors: &[RawAnchor],
    search_speed: f64,
    p: &SyncParams,
    warnings: &mut Vec<String>,
) -> (SpeedModel, usize) {
    let pts: Vec<(f64, f64)> = anchors
        .iter()
        .filter(|a| a.psr >= p.strong_psr)
        .map(|a| (a.u, a.r))
        .collect();
    let slope = if pts.len() >= 10 {
        theil_sen(&pts, 60.0, 2e-5)
    } else {
        None
    };
    let measured = match slope {
        Some(s) => s * search_speed,
        None => {
            warnings.push(format!(
                "speed: only {} strong anchors; assuming {search_speed}",
                pts.len()
            ));
            search_speed
        }
    };
    let sigma = slope.map_or(f64::INFINITY, |s| slope_sigma(&pts, s));
    // Anchors in raw dub time against the reference (for the drift rule).
    let mut raw: Vec<(f64, f64)> = pts.iter().map(|&(u, r)| (u / search_speed, r)).collect();
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (kind, applied, ratio_name) = snap_drift(measured, p, &raw, sigma);
    if kind == SpeedKind::NonStandard {
        let base = if measured > 1.02 { 25.0 } else { 24.0 };
        warnings.push(format!(
            "speed: measured ratio {measured:.9} (≈ {base} → {:.5} fps), no nominal ratio within 2 ms of drift: used as measured",
            base / measured
        ));
    }
    (
        SpeedModel {
            kind,
            applied,
            ratio_name,
            measured,
            search_speed,
            anchors_used: pts.len(),
            needs_confirmation: false,
        },
        pts.len(),
    )
}

/// A boundary in analysis (scaled) time.
#[derive(Debug, Clone)]
pub(crate) struct RBound {
    pub(crate) u: f64,
    pub(crate) coarse_u: f64,
    pub(crate) refined: bool,
    pub(crate) contrast: f64,
    pub(crate) review: bool,
    pub(crate) note: Option<String>,
}

impl RBound {
    pub(crate) fn coarse(u: f64, note: &str) -> Self {
        Self {
            u,
            coarse_u: u,
            refined: false,
            contrast: 0.0,
            review: true,
            note: Some(note.to_string()),
        }
    }
}

struct RSeg {
    offset: f64,
    offset_refined: bool,
    start: RBound,
    end: RBound,
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal step taking the inputs of one pipeline stage"
)]
fn refine_all(
    input: &SyncInput<'_>,
    raw: &[RawSegment],
    anchors: &[RawAnchor],
    speed: f64,
    u_max: f64,
    r_max: f64,
    p: &SyncParams,
    warnings: &mut Vec<String>,
) -> Vec<RSeg> {
    // Coarse extents, made non-overlapping.
    let mut ext: Vec<(f64, f64)> = raw.iter().map(|s| (s.u_start, s.u_end)).collect();
    for k in 1..ext.len() {
        if ext[k].0 < ext[k - 1].1 {
            let mid = 0.5 * (ext[k].0 + ext[k - 1].1);
            ext[k - 1].1 = mid;
            ext[k].0 = mid;
        }
    }
    // Valid u range for an offset: both signals exist.
    let valid = |o: f64| ((-o).max(0.0), u_max.min(r_max - o));

    let (Some(rp), Some(dp)) = (&input.reference.preview, &input.dub.preview) else {
        warnings.push("no 48 kHz preview PCM: boundaries not refined".into());
        return raw
            .iter()
            .zip(&ext)
            .map(|(s, &(a, b))| RSeg {
                offset: s.offset,
                offset_refined: false,
                start: RBound::coarse(a, "not refined (no 48 kHz PCM)"),
                end: RBound::coarse(b, "not refined (no 48 kHz PCM)"),
            })
            .collect();
    };
    let refiner = Refiner {
        reference: *rp,
        dub: *dp,
        speed,
        window: p.refine_window,
        step: p.refine_step,
        lag: 4,
    };

    // Offsets at 48 kHz from the strongest inliers.
    let offsets: Vec<(f64, bool)> = raw
        .iter()
        .map(|s| {
            let mut best: Vec<&RawAnchor> = s.inliers.iter().map(|&i| &anchors[i]).collect();
            best.sort_by(|a, b| b.psr.total_cmp(&a.psr));
            let starts: Vec<f64> = best.iter().take(5).map(|a| a.u + 2.0).collect();
            match refiner.refine_offset(s.offset, &starts, 0.003) {
                Some(o) if (o - s.offset).abs() < 0.002 => (o, true),
                Some(o) => {
                    warnings.push(format!(
                        "segment at offset {:.4}: 48 kHz offset {o:.4} disagrees; kept 8 kHz",
                        s.offset
                    ));
                    (s.offset, false)
                }
                None => (s.offset, false),
            }
        })
        .collect();

    let r = p.refine_radius;
    let n = raw.len();
    let mut starts: Vec<RBound> = Vec::with_capacity(n);
    let mut ends: Vec<RBound> = Vec::with_capacity(n);
    for k in 0..n {
        let (o, _) = offsets[k];
        let (vlo, vhi) = valid(o);
        // Start of k.
        if k == 0 {
            let s = ext[0].0;
            let lo = (s - (r - 2.0)).max(vlo);
            let hi = (s + r + 2.0).min(ext[0].1).min(vhi);
            let tie = if lo <= vlo + 1e-9 {
                Tie::Early
            } else {
                Tie::Middle
            };
            let mut b = bound_from(refiner.fit_start(o, lo, hi, tie), s, lo, vlo, p);
            // An uncertain start fit (weak contrast, at the search edge:
            // a remixed bed) never starts the first section later than its
            // first matched chunk, and reaches back to where both tracks
            // exist when that chunk is within two hops of it: anchors
            // can't be measured closer to the edge.
            if b.review && b.u > s {
                b.u = s;
                b.note = Some("uncertain start fit: kept at the first matched chunk".into());
            }
            if b.review && s - vlo <= 2.0 * p.hop_secs + 1e-6 && b.u > vlo {
                b.u = vlo;
                b.note = Some(
                    "uncertain start fit: the match reaches back to where both tracks begin".into(),
                );
            }
            starts.push(b);
        } else {
            // Filled below together with the previous end.
            starts.push(RBound::coarse(ext[k].0, ""));
        }
        ends.push(RBound::coarse(ext[k].1, ""));
    }
    for k in 0..n {
        let (o, _) = offsets[k];
        let (_, vhi) = valid(o);
        if k + 1 == n {
            let e = ext[k].1;
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (e + r - 2.0).min(vhi);
            let tie = if hi >= vhi - 1e-9 {
                Tie::Late
            } else {
                Tie::Middle
            };
            ends[k] = bound_from(refiner.fit_end(o, lo, hi, tie), e, hi, vhi, p);
            continue;
        }
        let (o2, _) = offsets[k + 1];
        let (e, s2) = (ext[k].1, ext[k + 1].0);
        if s2 - e < 4.0 {
            // Contiguous in the dub: one switch point.
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (s2 + r + 2.0).min(ext[k + 1].1);
            let fit = refiner.fit_switch(o, o2, lo, hi);
            let b = bound_from(fit, 0.5 * (e + s2), f64::NAN, f64::NAN, p);
            ends[k] = b.clone();
            starts[k + 1] = b;
        } else {
            let lo = (e - r - 2.0).max(ext[k].0);
            let hi = (e + r - 2.0).min(s2);
            ends[k] = bound_from(
                refiner.fit_end(o, lo, hi, Tie::Middle),
                e,
                f64::NAN,
                f64::NAN,
                p,
            );
            let lo = (s2 - r + 2.0).max(e);
            let hi = (s2 + r + 2.0).min(ext[k + 1].1);
            starts[k + 1] = bound_from(
                refiner.fit_start(o2, lo, hi, Tie::Middle),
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
        .map(|k| RSeg {
            offset: offsets[k].0,
            offset_refined: offsets[k].1,
            start: starts[k].clone(),
            end: ends[k].clone(),
        })
        .collect()
}

/// Turns a fit into a boundary. `edge_at`/`file_edge` say whether the
/// region bound touched by the fit is a file edge (then not suspicious).
pub(crate) fn bound_from(
    fit: Option<crate::refine::Fit>,
    coarse: f64,
    edge_at: f64,
    file_edge: f64,
    p: &SyncParams,
) -> RBound {
    match fit {
        None => RBound::coarse(coarse, "refinement failed (silence or region too small)"),
        Some(f) => {
            let at_file_edge = f.at_edge
                && edge_at.is_finite()
                && (f.at - edge_at).abs() < 0.05
                && (edge_at - file_edge).abs() < 1e-6;
            let mut note = None;
            let mut review = false;
            if f.contrast < p.min_contrast || !f.contrast.is_finite() {
                review = true;
                note = Some(format!("weak contrast {:.3}", f.contrast));
            } else if f.at_edge && !at_file_edge {
                review = true;
                note = Some("boundary at the edge of the search region".into());
            }
            RBound {
                u: f.at,
                coarse_u: coarse,
                refined: true,
                // Kept finite: the MatchMap is JSON.
                contrast: if f.contrast.is_finite() {
                    f.contrast
                } else {
                    0.0
                },
                review,
                note,
            }
        }
    }
}

/// Builds the diff-style gap list (stream-frame time) and moves segment
/// starts past repeats (each segment on its own speed).
pub(crate) fn classify_gaps(
    segs: &mut [Segment],
    reference: &TrackInfo,
    dub: &TrackInfo,
    p: &SyncParams,
) -> Vec<Gap> {
    let tol = p.gap_tol;
    let mut gaps = Vec::new();
    let Some(first) = segs.first() else {
        return gaps;
    };
    // Intro.
    let (d, r) = (first.dub_start, first.ref_start);
    if d > 1e-3 || r > 1e-3 {
        let action = match (d > tol, r > tol) {
            (true, true) => GapAction::CutAndFill,
            (true, false) => GapAction::CutDub,
            (false, true) => GapAction::FillFromRef,
            (false, false) => GapAction::None,
        };
        gaps.push(Gap {
            kind: GapKind::Intro,
            action,
            before: None,
            after: Some(0),
            dub_start: 0.0,
            dub_end: d.max(0.0),
            ref_start: 0.0,
            ref_end: r.max(0.0),
            overlap_secs: 0.0,
            needs_review: first.start.needs_review,
        });
    }
    for k in 0..segs.len() - 1 {
        let (a, b) = (&segs[k], &segs[k + 1]);
        let dub_gap = b.dub_start - a.dub_end;
        let ref_gap = b.ref_start - a.ref_end;
        let review = a.end.needs_review || b.start.needs_review;
        let (mut dub_gap, mut ref_gap) = (dub_gap, ref_gap);
        if ref_gap < 0.0 && -ref_gap <= p.overlap_min {
            // A tiny negative reference gap is boundary jitter (typically a
            // start fitted into silence): start segment k+1 where the
            // reference continues and classify by what is left.
            let rep = -ref_gap;
            let bm = &mut segs[k + 1];
            let speed = bm.speed;
            bm.dub_start += rep / speed;
            bm.ref_start += rep;
            dub_gap += rep / speed;
            ref_gap = 0.0;
        } else if ref_gap < 0.0 {
            // The dub repeats |ref_gap| of content: skip it in segment k+1.
            let rep = -ref_gap;
            let new_start = b.dub_start + rep / b.speed;
            let gap = Gap {
                kind: GapKind::Overlap,
                action: GapAction::CutRepeat,
                before: Some(k),
                after: Some(k + 1),
                dub_start: a.dub_end,
                dub_end: new_start,
                ref_start: a.ref_end,
                ref_end: a.ref_end,
                overlap_secs: rep,
                needs_review: true,
            };
            let bm = &mut segs[k + 1];
            bm.dub_start = new_start;
            bm.ref_start += rep;
            gaps.push(gap);
            continue;
        }
        let (a, b) = (&segs[k], &segs[k + 1]);
        let (kind, action) = match (dub_gap > tol, ref_gap > tol) {
            (true, false) => (GapKind::Cut, GapAction::CutDub),
            (false, true) => (GapKind::Fill, GapAction::FillFromRef),
            (true, true) => (GapKind::Replacement, GapAction::CutAndFill),
            (false, false) if dub_gap.max(ref_gap) <= 1e-3 => continue,
            (false, false) if dub_gap >= ref_gap => (GapKind::Cut, GapAction::CutDub),
            (false, false) => (GapKind::Fill, GapAction::FillFromRef),
        };
        gaps.push(Gap {
            kind,
            action,
            before: Some(k),
            after: Some(k + 1),
            dub_start: a.dub_end,
            dub_end: b.dub_start,
            ref_start: a.ref_end,
            ref_end: b.ref_start,
            overlap_secs: 0.0,
            needs_review: review || kind == GapKind::Replacement,
        });
    }
    // Outro.
    let last = segs
        .last()
        .expect("segs has a first segment (checked above)");
    let (d0, r0) = (last.dub_end, last.ref_end);
    let (d, r) = (dub.duration_secs - d0, reference.duration_secs - r0);
    if d > 1e-3 || r > 1e-3 {
        let action = match (d > tol, r > tol) {
            (true, true) => GapAction::Ask,
            (true, false) => GapAction::CutDub,
            (false, true) => GapAction::Ask,
            (false, false) => GapAction::None,
        };
        gaps.push(Gap {
            kind: GapKind::Outro,
            action,
            before: Some(segs.len() - 1),
            after: None,
            dub_start: d0,
            dub_end: d0 + d.max(0.0),
            ref_start: r0,
            ref_end: r0 + r.max(0.0),
            overlap_secs: 0.0,
            needs_review: last.end.needs_review || r > tol,
        });
    }
    gaps
}
