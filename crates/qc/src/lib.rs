//! QC: every check is pass / warn / fail with timestamps.
//!
//! * [`final_sync`]: output vs reference over the whole runtime (a full
//!   `sync` analysis of the rendered stream): every strong anchor within
//!   ½ codec frame + 2 ms, none above 20 ms.
//! * [`integrity`], [`continuity`]: re-scan of the output.
//! * [`transients`]: spectral-flux spike at every join ±100 ms, compared
//!   with the same statistic of the intended signal (so a real onset in
//!   the programme does not count), plus the join's residual SNR.
//! * [`join_loudness`]: BS.1770 short-term loudness 3 s before/after each
//!   fill boundary.
//! * [`duration`], [`budget`], [`peak`].

pub mod loudness;
pub mod stretch;
pub mod transient;

use bitstream::FrameIndex;
use serde::{Deserialize, Serialize};
use sync::MatchMap;

pub use transient::{JoinCheck, TransientParams, transients};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub message: String,
    pub value: Option<f64>,
    pub at_secs: Vec<f64>,
}

impl Check {
    pub fn new(name: &str, status: Status, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status,
            message: message.into(),
            value: None,
            at_secs: vec![],
        }
    }
    pub fn value(mut self, v: f64) -> Self {
        self.value = Some(v);
        self
    }
    pub fn at(mut self, t: Vec<f64>) -> Self {
        self.at_secs = t;
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub checks: Vec<Check>,
    pub joins: Vec<JoinCheck>,
    pub sync: Option<SyncSummary>,
}

impl QcReport {
    pub fn overall(&self) -> Status {
        self.checks
            .iter()
            .map(|c| c.status)
            .max()
            .unwrap_or(Status::Pass)
    }

    pub fn push(&mut self, c: Check) {
        self.checks.push(c);
    }

    pub fn describe(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        for c in &self.checks {
            let _ = write!(
                s,
                "  {:<5} {:<18} {}",
                format!("{:?}", c.status).to_uppercase(),
                c.name,
                c.message
            );
            if !c.at_secs.is_empty() {
                let shown: Vec<String> = c
                    .at_secs
                    .iter()
                    .take(8)
                    .map(|t| format!("{t:.3}"))
                    .collect();
                let _ = write!(
                    s,
                    " @ {}{}",
                    shown.join(", "),
                    if c.at_secs.len() > 8 { " …" } else { "" }
                );
            }
            s.push('\n');
        }
        for j in &self.joins {
            let _ = writeln!(
                s,
                "        join @ {:>10.3} s {:<14} flux ratio out {:>6.2} / intended {:>6.2} → excess {:+5.1} dB, SNR {:>5.1} dB, level {:>6.1} dBFS: {:?}",
                j.at_secs,
                j.kind,
                j.ratio_out,
                j.ratio_intended,
                j.excess_db,
                j.snr_db,
                j.level_dbfs,
                j.status
            );
        }
        let _ = writeln!(s, "  overall: {:?}", self.overall());
        s
    }
}

/// Final-sync statistics (output vs reference).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncSummary {
    pub segments: usize,
    /// 48 kHz-refined offset of each segment (`ref − out`), ms.
    pub segment_offsets_ms: Vec<f64>,
    /// Strong anchors that are inliers of their segment.
    pub strong_anchors: usize,
    /// Strong anchors far from their segment's offset (false peaks).
    pub outlier_anchors: usize,
    pub median_ms: f64,
    pub max_abs_ms: f64,
    /// Strong anchors outside the ½-frame + 2 ms tolerance.
    pub outside_tolerance: usize,
    pub tolerance_ms: f64,
    /// Expected offset (the EDL residual), ms.
    pub expected_ms: Option<f64>,
    /// Per matched region (variable-speed renders): `(start s, end s,
    /// anchors, median ms, p95 |ms|)`.
    #[serde(default)]
    pub regions: Vec<RegionSync>,
    /// Onset-envelope offset per window (variable-speed renders).
    #[serde(default)]
    pub onset_regions: Vec<OnsetRow>,
    /// The fail limit it was judged with (the sync tolerance), ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ms: Option<f64>,
    /// The codec frame, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_ms: Option<f64>,
    /// Each matched section's main level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<edl::SectionLevel>,
    /// Stretches that differ from their section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stretches: Vec<edl::Stretch>,
}

/// Final sync check from a MatchMap of **reference vs output**.
///
/// The output should match the reference everywhere at offset ≈ the EDL
/// residual. Judged: every segment's (48 kHz-refined) offset and every
/// strong anchor that is an inlier of its segment (within 50 ms of the
/// segment offset, as in the sync crate's segmentation) must be within
/// ½ frame + 2 ms, none above 20 ms. A genuinely shifted region forms its
/// own segment and fails; isolated strong anchors at wild offsets (PHAT
/// false peaks in near-silence) are outliers: counted, warned above 1 %.
/// One region window of [`final_sync_regions`]: `(start s, end s, anchors,
/// median ms, p95 |ms|)`.
pub type RegionSync = (f64, f64, usize, f64, f64);

/// Final sync per matched region (variable-speed renders): the output
/// is cut into windows of `window` seconds inside each of `regions`
/// (output seconds), each grown until it holds at least 5 strong inlier
/// anchors; each window's anchors give a
/// median offset, which must stay within ½ frame + 2 ms (pass) and 20 ms
/// (else fail). The anchor spread (p95) is reported: time-stretched
/// sources keep their own jitter of tens of ms after a resample.
pub fn final_sync_regions(
    map: &MatchMap,
    regions: &[(f64, f64)],
    window: f64,
    frame_samples: u32,
    rate: u32,
    fail_ms: f64,
) -> (Check, Vec<RegionSync>) {
    let tol = (frame_samples as f64 / 2.0 / rate as f64 * 1000.0 + 2.0).min(fail_ms);
    // Strong inlier anchors (output time, offset ms) of each region, in
    // order.
    let inl = |x: f64, y: f64| -> Vec<(f64, f64)> {
        map.anchors
            .iter()
            .filter(|q| q.strong && q.dub_t >= x && q.dub_t < y)
            .filter_map(|q| {
                let off = (q.ref_t - q.dub_t) * 1000.0;
                let seg = map.segment_at_dub(q.dub_t)?;
                ((off - seg.offset * 1000.0).abs() <= 50.0).then_some((q.dub_t, off))
            })
            .collect()
    };
    let stats = |x: f64, y: f64, v: &[f64]| -> RegionSync {
        let mut o = v.to_vec();
        o.sort_by(f64::total_cmp);
        let med = o[o.len() / 2];
        let mut ab: Vec<f64> = o.iter().map(|x| x.abs()).collect();
        ab.sort_by(f64::total_cmp);
        let p95 = ab[((ab.len() as f64 * 0.95) as usize).min(ab.len() - 1)];
        (x, y, o.len(), med, p95)
    };
    let mut rows: Vec<RegionSync> = Vec::new();
    for &(a, b) in regions {
        for (x, y, v) in group_windows(&inl(a, b), a, b, window, 5) {
            rows.push(stats(x, y, &v));
        }
    }
    let worst = rows.iter().map(|r| r.3.abs()).fold(0.0, f64::max);
    let over20: Vec<&RegionSync> = rows.iter().filter(|r| r.3.abs() > fail_ms).collect();
    let status = if rows.is_empty() || !over20.is_empty() {
        Status::Fail
    } else if worst > tol {
        Status::Warn
    } else {
        Status::Pass
    };
    let p95 = rows.iter().map(|r| r.4).fold(0.0, f64::max);
    let msg = format!(
        "{} matched region window(s) of ≥ {window:.0} s and ≥ 5 anchors: worst median {worst:.3} ms (tolerance {tol:.2} ms, {} > {fail_ms:.0} ms); anchor spread p95 up to {p95:.1} ms",
        rows.len(),
        over20.len()
    );
    let at: Vec<f64> = over20.iter().map(|r| r.0).collect();
    (
        Check::new("final sync (region anchors)", status, msg)
            .value(worst)
            .at(at),
        rows,
    )
}

/// Groups `(t, value)` points (sorted by `t`) of `[a, b)` into windows of
/// at least `window` seconds holding at least `min` points: a window
/// closes at the first point past its nominal end once it is full; a
/// short remainder joins the last window. A median of one or two
/// correlations on time-stretched audio is noise, not a region's sync.
pub fn group_windows(
    pts: &[(f64, f64)],
    a: f64,
    b: f64,
    window: f64,
    min: usize,
) -> Vec<(f64, f64, Vec<f64>)> {
    let mut out: Vec<(f64, f64, Vec<f64>)> = Vec::new();
    let mut start = a;
    let mut cur: Vec<f64> = Vec::new();
    for &(t, v) in pts {
        if t >= start + window && cur.len() >= min {
            out.push((start, t, std::mem::take(&mut cur)));
            start = t;
        }
        cur.push(v);
    }
    if !cur.is_empty() {
        match out.last_mut() {
            Some(last) if cur.len() < min => {
                last.1 = b;
                last.2.extend(cur);
            }
            _ => out.push((start, b, cur)),
        }
    } else if let Some(last) = out.last_mut() {
        last.1 = b;
    }
    out
}

pub fn final_sync(
    map: &MatchMap,
    frame_samples: u32,
    rate: u32,
    expected_ms: Option<f64>,
) -> (Check, SyncSummary) {
    final_sync_with(map, frame_samples, rate, expected_ms, None)
}

/// Limits of [`final_sync_with`]: pass within `tol_ms`, fail above
/// `fail_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncLimits {
    pub tol_ms: f64,
    pub fail_ms: f64,
}

impl SyncLimits {
    /// A frame-copy drift fit: pass within the plan's
    /// worst + 2 ms (at least ½ frame + 2 ms), fail above the sync
    /// tolerance (the plan's limit).
    pub fn frame_copy(frame_samples: u32, rate: u32, worst_ms: f64, limit_ms: f64) -> Self {
        let half = frame_samples as f64 / 2.0 / rate.max(1) as f64 * 1000.0;
        Self {
            tol_ms: (half.max(worst_ms) + 2.0).min(limit_ms),
            fail_ms: limit_ms,
        }
    }

    /// Any other fit: pass within ½ frame + 2 ms (or the
    /// tolerance when lower), fail above the sync tolerance.
    pub fn tolerance(frame_samples: u32, rate: u32, tolerance_ms: f64) -> Self {
        let half = frame_samples as f64 / 2.0 / rate.max(1) as f64 * 1000.0;
        Self {
            tol_ms: (half + 2.0).min(tolerance_ms),
            fail_ms: tolerance_ms,
        }
    }
}

/// [`final_sync`] with other limits (`None`: ½ frame + 2 ms and 20 ms).
pub fn final_sync_with(
    map: &MatchMap,
    frame_samples: u32,
    rate: u32,
    expected_ms: Option<f64>,
    limits: Option<SyncLimits>,
) -> (Check, SyncSummary) {
    let tol = limits.map_or(
        frame_samples as f64 / 2.0 / rate as f64 * 1000.0 + 2.0,
        |l| l.tol_ms,
    );
    let fail = limits.map_or(20.0, |l| l.fail_ms);
    let strong: Vec<_> = map.anchors.iter().filter(|a| a.strong).collect();
    let mut inliers: Vec<(f64, f64)> = Vec::new();
    let mut outliers: Vec<(f64, f64)> = Vec::new();
    // Outliers outside every matched segment (a kept dub tail, a fill):
    // nothing there to match, so they are listed, never warned.
    let mut unmatched = 0usize;
    for a in &strong {
        let off = (a.ref_t - a.dub_t) * 1000.0;
        let seg = map
            .segments
            .iter()
            .find(|s| a.dub_t >= s.dub_start - 8.0 && a.dub_t < s.dub_end);
        match seg {
            Some(s) if (off - s.offset * 1000.0).abs() <= 50.0 => inliers.push((a.dub_t, off)),
            Some(_) => outliers.push((a.dub_t, off)),
            None => {
                unmatched += 1;
                outliers.push((a.dub_t, off));
            }
        }
    }
    let mut sorted: Vec<f64> = inliers.iter().map(|o| o.1).collect();
    sorted.sort_by(f64::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(f64::NAN);
    let max_abs = sorted.iter().map(|x| x.abs()).fold(0.0, f64::max);
    let seg_offs: Vec<f64> = map.segments.iter().map(|s| s.offset * 1000.0).collect();
    let mut outside: Vec<f64> = inliers
        .iter()
        .filter(|o| o.1.abs() > tol)
        .map(|o| o.0)
        .collect();
    outside.extend(
        map.segments
            .iter()
            .filter(|s| (s.offset * 1000.0).abs() > tol)
            .map(|s| s.dub_start),
    );
    let over20 = inliers.iter().filter(|o| o.1.abs() > fail).count()
        + seg_offs.iter().filter(|o| o.abs() > fail).count();
    let summary = SyncSummary {
        segments: map.segments.len(),
        segment_offsets_ms: seg_offs.clone(),
        strong_anchors: inliers.len(),
        outlier_anchors: outliers.len(),
        median_ms: median,
        max_abs_ms: max_abs,
        outside_tolerance: outside.len(),
        tolerance_ms: tol,
        expected_ms,
        regions: vec![],
        onset_regions: vec![],
        limit_ms: Some(fail),
        frame_ms: Some(frame_samples as f64 / rate.max(1) as f64 * 1000.0),
        levels: vec![],
        stretches: vec![],
    };
    let judged = strong.len() - unmatched;
    let outlier_frac = (outliers.len() - unmatched) as f64 / judged.max(1) as f64;
    let status = if inliers.is_empty() || over20 > 0 {
        Status::Fail
    } else if !outside.is_empty() || outlier_frac > 0.01 {
        Status::Warn
    } else {
        Status::Pass
    };
    let msg = format!(
        "{} strong inlier anchors: median {:+.3} ms, max |{:.3}| ms (tolerance {:.2} ms, {} outside, {} > {fail:.0} ms); {} segment(s) at {} ms; {} outlier anchor(s){}{}{}",
        inliers.len(),
        median,
        max_abs,
        tol,
        outside.len(),
        over20,
        summary.segments,
        seg_offs
            .iter()
            .map(|o| format!("{o:+.3}"))
            .collect::<Vec<_>>()
            .join(", "),
        outliers.len(),
        if outliers.is_empty() {
            String::new()
        } else {
            format!(
                " ({})",
                outliers
                    .iter()
                    .take(4)
                    .map(|o| format!("{:.1} s: {:+.1} ms", o.0, o.1))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
        if unmatched > 0 {
            format!(", {unmatched} of them outside the matched content (not judged)")
        } else {
            String::new()
        },
        expected_ms
            .map(|e| format!("; EDL residual {e:+.3} ms"))
            .unwrap_or_default()
    );
    (
        Check::new("final sync", status, msg)
            .value(max_abs)
            .at(outside),
        summary,
    )
}

/// Re-scan: clean frames and the expected sample count.
pub fn integrity(index: &FrameIndex, expected_samples: u64) -> Check {
    let crc = index.crc_errors();
    let junk = index.junk.len();
    let samples = index.total_samples();
    let rate = index.sample_rate().max(1) as f64;
    let mut problems = Vec::new();
    if !crc.is_empty() {
        problems.push(format!("{} CRC errors", crc.len()));
    }
    if junk > 0 {
        problems.push(format!("{junk} junk spans"));
    }
    if samples != expected_samples {
        problems.push(format!("{samples} samples, expected {expected_samples}"));
    }
    let at = crc
        .iter()
        .map(|&u| index.units[u].start_sample as f64 / rate)
        .collect();
    if problems.is_empty() {
        Check::new(
            "integrity",
            Status::Pass,
            format!("{} units, {samples} samples, 0 errors", index.units.len()),
        )
    } else {
        Check::new("integrity", Status::Fail, problems.join("; ")).at(at)
    }
}

/// Parameter continuity across the output: Hard changes fail, Soft warn.
pub fn continuity(index: &FrameIndex) -> Check {
    let ch = index.param_changes();
    let rate = index.sample_rate().max(1) as f64;
    let hard: Vec<_> = ch
        .iter()
        .filter(|c| {
            c.diffs
                .iter()
                .any(|d| d.class == bitstream::ParamClass::Hard)
        })
        .collect();
    let at: Vec<f64> = ch
        .iter()
        .map(|c| index.units[c.unit].start_sample as f64 / rate)
        .collect();
    if !hard.is_empty() {
        Check::new(
            "continuity",
            Status::Fail,
            format!(
                "{} hard parameter changes (first: {:?})",
                hard.len(),
                hard[0].diffs
            ),
        )
        .at(at)
    } else if !ch.is_empty() {
        let names: std::collections::BTreeSet<&str> = ch
            .iter()
            .flat_map(|c| c.diffs.iter().map(|d| d.name))
            .collect();
        Check::new(
            "continuity",
            Status::Warn,
            format!("{} soft parameter changes ({names:?})", ch.len()),
        )
        .at(at)
    } else {
        Check::new(
            "continuity",
            Status::Pass,
            "identical parameters in every unit",
        )
    }
}

/// Output length vs the base video's reference.
pub fn duration(
    out_samples: i64,
    ref_samples: i64,
    frame_samples: u32,
    rate: u32,
    explained: Option<&str>,
) -> Check {
    let d = out_samples - ref_samples;
    let ms = d as f64 / rate as f64 * 1000.0;
    let msg = format!(
        "output {:.3} s vs reference {:.3} s ({ms:+.3} ms)",
        out_samples as f64 / rate as f64,
        ref_samples as f64 / rate as f64
    );
    if d.abs() <= frame_samples as i64 {
        Check::new("duration", Status::Pass, msg).value(ms)
    } else if let Some(why) = explained {
        Check::new("duration", Status::Info, format!("{msg}; explained: {why}")).value(ms)
    } else {
        Check::new("duration", Status::Warn, msg).value(ms)
    }
}

/// Encode budget: report; warn over 1 % in same-fps mode.
pub fn budget(b: &render::Budget) -> Check {
    let msg = format!(
        "{:.3} s re-encoded of {:.3} s ({:.4} %): {} patch(es) ({} fill, {} bridge), {} silence frames",
        b.reencoded_secs,
        b.runtime_secs,
        b.percent,
        b.patches,
        b.fill_patches,
        b.bridges,
        b.silence_frames
    );
    let st = if b.percent > 1.0 {
        Status::Warn
    } else {
        Status::Info
    };
    Check::new("encode budget", st, msg).value(b.reencoded_secs)
}

/// Peak of the decoded output (copy-only: reported, not judged).
pub fn peak(samples_peak_dbfs: f32, retimed: bool) -> Check {
    let msg = format!("peak {samples_peak_dbfs:.2} dBFS (sample peak of the decoded output)");
    if retimed && samples_peak_dbfs > -0.3 {
        Check::new("peak", Status::Fail, msg).value(samples_peak_dbfs as f64)
    } else {
        Check::new("peak", Status::Info, msg).value(samples_peak_dbfs as f64)
    }
}

/// One onset-measured window: `(start s, end s, offset ms, peak, contrast)`.
pub type OnsetRow = (f64, f64, f64, f64, f64);

/// Final sync per matched region by onset envelopes: pitch-insensitive,
/// so a tempo-changed segment resampled on request (in sync, pitch shifted)
/// is measured as reliably as an untouched one. `regions` are output
/// stream-frame seconds; `out_lead`/`ref_lead` the decoders' leads (s).
/// Windows of `window` s; those with a clear peak (contrast ≥ 4) must
/// stay within ½ frame + 2 ms (pass) and 20 ms (else fail).
#[allow(
    clippy::too_many_arguments,
    reason = "internal step taking the inputs of one pipeline stage"
)]
pub fn final_sync_onset(
    out: &sync::Signal<'_>,
    reference: &sync::Signal<'_>,
    out_lead: f64,
    ref_lead: f64,
    regions: &[(f64, f64)],
    window: f64,
    frame_samples: u32,
    rate: u32,
    fail_ms: f64,
) -> (Check, Vec<OnsetRow>) {
    let tol = (frame_samples as f64 / 2.0 / rate as f64 * 1000.0 + 2.0).min(fail_ms);
    let mut rows = Vec::new();
    for &(a, b) in regions {
        let n = ((b - a) / window).floor().max(1.0) as usize;
        let w = (b - a) / n as f64;
        for i in 0..n {
            let x = a + i as f64 * w;
            if let Some(m) = sync::onset::region_offset(
                out,
                reference,
                x - out_lead,
                w,
                0.25,
                out_lead - ref_lead,
            ) {
                rows.push((x, x + w, m.offset_ms, m.peak, m.contrast));
            }
        }
    }
    let clear: Vec<&OnsetRow> = rows.iter().filter(|r| r.4 >= 4.0).collect();
    let worst = clear.iter().map(|r| r.2.abs()).fold(0.0, f64::max);
    let over20: Vec<f64> = clear
        .iter()
        .filter(|r| r.2.abs() > fail_ms)
        .map(|r| r.0)
        .collect();
    let mut med: Vec<f64> = clear.iter().map(|r| r.2).collect();
    med.sort_by(f64::total_cmp);
    let median = med.get(med.len() / 2).copied().unwrap_or(f64::NAN);
    let status = if clear.is_empty() || !over20.is_empty() {
        Status::Fail
    } else if worst > tol {
        Status::Warn
    } else {
        Status::Pass
    };
    let msg = format!(
        "onset envelopes (pitch-insensitive), {} window(s) of ~{window:.0} s, {} with a clear peak: median {median:+.2} ms, worst |{worst:.2}| ms (tolerance {tol:.2} ms, {} > {fail_ms:.0} ms)",
        rows.len(),
        clear.len(),
        over20.len()
    );
    (
        Check::new("final sync (regions)", status, msg)
            .value(worst)
            .at(over20),
        rows,
    )
}

#[cfg(test)]
mod region_tests {
    use super::group_windows;

    #[test]
    fn windows_grow_to_the_minimum_and_tails_merge() {
        // 12 points: 1 per 10 s from 0 to 110 s, plus a lone one at 300 s.
        let mut pts: Vec<(f64, f64)> = (0..12).map(|i| (i as f64 * 10.0, i as f64)).collect();
        pts.push((300.0, 99.0));
        let w = group_windows(&pts, 0.0, 400.0, 30.0, 5);
        // [0,50) closes at the 6th point (t=50 ≥ 30 and 5 points held).
        assert_eq!(w[0].0, 0.0);
        assert_eq!(w[0].2.len(), 5);
        assert_eq!(w[0].1, 50.0);
        // The remainder (2 points incl. the lone one) joins the last window.
        let last = w.last().unwrap();
        assert_eq!(last.1, 400.0);
        assert!(last.2.contains(&99.0));
        assert!(w.iter().all(|x| x.2.len() >= 5));
        assert_eq!(w.iter().map(|x| x.2.len()).sum::<usize>(), 13);
    }
}

#[cfg(test)]
mod drift_tests {
    use super::*;
    use sync::{
        Anchor, Boundary, MATCHMAP_VERSION, Segment, SpeedKind, SpeedModel, SyncParams, TimeBase,
        Timings, TrackInfo,
    };

    /// One segment at offset 0 whose anchors run a sawtooth of ±`amp` ms.
    fn sawtooth(amp: f64) -> MatchMap {
        let b = |t: f64| Boundary {
            dub_t: t,
            coarse_dub_t: t,
            refined: true,
            contrast: 1.0,
            needs_review: false,
            note: None,
        };
        let anchors: Vec<Anchor> = (0..300)
            .map(|i| {
                let t = 4.0 + i as f64 * 4.0;
                let ph = (i % 60) as f64 / 59.0 * 2.0 - 1.0;
                Anchor {
                    dub_t: t,
                    ref_t: t + ph * amp / 1000.0,
                    psr: 30.0,
                    beta: 1.0,
                    strong: true,
                }
            })
            .collect();
        let info = TrackInfo {
            rate: 48_000,
            frame_samples: Some(1536),
            duration_secs: 1210.0,
            ..TrackInfo::default()
        };
        MatchMap {
            version: MATCHMAP_VERSION,
            time_base: TimeBase::StreamFrame,
            reference: info.clone(),
            dub: info,
            speed: SpeedModel {
                kind: SpeedKind::Same,
                applied: 1.0,
                ratio_name: None,
                measured: 1.0,
                search_speed: 1.0,
                anchors_used: 300,
                needs_confirmation: false,
            },
            segments: vec![Segment {
                dub_start: 0.0,
                dub_end: 1210.0,
                ref_start: 0.0,
                ref_end: 1210.0,
                speed: 1.0,
                ratio: None,
                measured_speed: None,
                speed_confidence: None,
                pitch: None,
                offset: 0.0,
                offset_coarse: 0.0,
                offset_refined: true,
                n_anchors: 300,
                n_strong: 300,
                median_psr: 30.0,
                mad_ms: 5.0,
                confidence: 1.0,
                start: b(0.0),
                end: b(1210.0),
                weak_spans: vec![],
            }],
            gaps: vec![],
            anchors,
            coarse: vec![],
            warnings: vec![],
            timings: Timings::default(),
            params: SyncParams::default(),
        }
    }

    #[test]
    fn frame_copy_limits_pass_within_the_plan() {
        let m = sawtooth(18.5);
        // Default: anchors beyond ½ frame + 2 ms warn.
        assert_eq!(final_sync(&m, 1536, 48_000, None).0.status, Status::Warn);
        let l = SyncLimits::frame_copy(1536, 48_000, 18.6, 20.0);
        assert_eq!(l.fail_ms, 20.0);
        // ½ frame + 2 = 18 ms < the worst + 2 = 20.6 ms, capped by the limit.
        assert!((l.tol_ms - 20.0).abs() < 1e-9);
        assert_eq!(
            final_sync_with(&m, 1536, 48_000, None, Some(l)).0.status,
            Status::Pass
        );
        // Beyond the limit: fail.
        let m = sawtooth(24.0);
        assert_eq!(
            final_sync_with(&m, 1536, 48_000, None, Some(l)).0.status,
            Status::Fail
        );
    }
}
