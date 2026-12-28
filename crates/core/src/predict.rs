//! The predicted final sync and its suggestions in Check: the edit list
//! applied to the dub's 8 kHz analysis audio, measured against the base
//! with QC's matcher and anchor code, its anchors grouped into stretches;
//! every stretch over the sync tolerance becomes a `sync_step` review item
//! with its fix and cost.

use anyhow::{Result, anyhow};
use edl::predict::shift_items;
use edl::{
    Edl, EdlItem, Mode, ReviewItem, ReviewKind, ReviewOption, Samples, Stretch, StretchFix,
    StretchKind, SyncPrediction,
};
use qc::stretch::{GroupParams, group, quietest, refine_step, reliable_points, worst_ms};
use sync::{Signal, SyncInput, SyncParams, TrackInfo, TrackInput};

use crate::editor::short_tc;

/// The job message of the `check` stage.
pub const STAGE: &str = "checking the predicted sync";

/// Samples of `sig` (mono) at `t` seconds, linearly interpolated, decoder
/// lead taken off; 0 outside.
fn at(sig: &Signal<'_>, t: f64) -> f32 {
    let x = t * sig.rate as f64 - sig.lead_samples;
    if x < 0.0 {
        return 0.0;
    }
    let i = x.floor() as usize;
    let f = (x - i as f64) as f32;
    match (sig.data.get(i), sig.data.get(i + 1)) {
        (Some(a), Some(b)) => a + (b - a) * f,
        (Some(a), None) => *a,
        _ => 0.0,
    }
}

/// The planned result at the analysis rate of `dub` (mono): Dub items from
/// the dub, fills and mutes from the reference, silence as zeros. `None`
/// for a whole-track retime (its items are not on the output grid).
pub fn planned_audio(edl: &Edl, dub: &Signal<'_>, reference: &Signal<'_>) -> Option<Vec<f32>> {
    if matches!(edl.mode, Mode::Retime { .. }) {
        return None;
    }
    let ar = dub.rate as f64;
    let er = edl.rate as f64;
    let n = (edl.out_len() as f64 / er * ar).round() as usize;
    let mut out = vec![0f32; n];
    for it in &edl.items {
        let j0 = ((it.out_start() as f64 / er) * ar).round() as usize;
        let j1 = (((it.out_end() as f64 / er) * ar).round() as usize).min(n);
        match it {
            EdlItem::Dub {
                out_start,
                dub_start,
                speed,
                ..
            } => {
                let dpo = speed.map_or(1.0, |s| s.dub_per_out());
                for (j, o) in (j0..).zip(out.get_mut(j0..j1).unwrap_or_default()) {
                    let p = *dub_start as f64 + (j as f64 / ar * er - *out_start as f64) * dpo;
                    *o = at(dub, p / er);
                }
            }
            EdlItem::Fill {
                out_start,
                ref_start,
                ..
            }
            | EdlItem::Mute {
                out_start,
                ref_start,
                ..
            } => {
                for (j, o) in (j0..).zip(out.get_mut(j0..j1).unwrap_or_default()) {
                    let p = *ref_start as f64 + (j as f64 / ar * er - *out_start as f64);
                    *o = at(reference, p / er);
                }
            }
            EdlItem::Silence { .. } => {}
        }
    }
    Some(out)
}

/// The matched sections of an edit list (output seconds): runs of
/// neighbouring unit-speed Dub items with one offset; each speed item is
/// its own section.
pub fn sections_of(edl: &Edl) -> Vec<(f64, f64)> {
    let er = edl.rate as f64;
    let mut v: Vec<(Samples, Samples, Option<Samples>)> = Vec::new();
    for it in &edl.items {
        if !matches!(it, EdlItem::Dub { .. }) {
            continue;
        }
        let off = it.dub_offset();
        match v.last_mut() {
            Some(l) if off.is_some() && l.2 == off && l.1 == it.out_start() => l.1 = it.out_end(),
            _ => v.push((it.out_start(), it.out_end(), off)),
        }
    }
    v.into_iter()
        .map(|(a, b, _)| (a as f64 / er, b as f64 / er))
        .collect()
}

/// The codec's name from its frame length (for the words).
pub fn codec_word(frame_samples: u32) -> &'static str {
    match frame_samples {
        1024 => "AAC",
        1536 => "AC-3",
        512 => "DTS",
        960 => "Opus",
        _ => "audio",
    }
}

fn count_word(k: i64) -> String {
    match k {
        1 => "one".into(),
        2 => "two".into(),
        3 => "three".into(),
        n => n.to_string(),
    }
}

/// A stretch in words: "22:19–end: 21 ms earlier than the rest of its
/// section (one AAC frame)".
pub fn stretch_words(s: &Stretch, frame_ms: f64, codec: &str) -> String {
    let range = format!(
        "{}–{}",
        short_tc(s.start_secs),
        if s.to_end {
            "end".to_string()
        } else {
            short_tc(s.end_secs)
        }
    );
    match s.kind {
        StretchKind::Jump => {
            let x = s.offset_ms;
            let dir = if x > 0.0 { "earlier" } else { "later" };
            let k = (x.abs() / frame_ms).round();
            let why = if k >= 1.0 && (x.abs() - k * frame_ms).abs() <= 1.5 {
                let k = k as i64;
                format!(
                    " ({} {codec} frame{})",
                    count_word(k),
                    if k == 1 { "" } else { "s" }
                )
            } else {
                // A video frame at 23.976 or 25 fps.
                let v = [1001.0 / 24.0, 40.0].iter().find_map(|f| {
                    let k = (x.abs() / f).round();
                    (k >= 1.0 && (x.abs() - k * f).abs() <= 1.5).then_some(k as i64)
                });
                match v {
                    Some(k) => format!(
                        " (about {} video frame{})",
                        count_word(k),
                        if k == 1 { "" } else { "s" }
                    ),
                    None => String::new(),
                }
            };
            format!(
                "{range}: {:.0} ms {dir} than the rest of its section{why}",
                x.abs()
            )
        }
        StretchKind::Wander => {
            let (a, b) = (
                s.levels_ms.first().copied().unwrap_or(0.0),
                s.levels_ms.last().copied().unwrap_or(0.0),
            );
            format!("{range}: drifts from {a:+.0} to {b:+.0} ms against the base")
        }
        StretchKind::Unsure => {
            let mut l: Vec<String> = s.levels_ms.iter().map(|x| format!("{x:+.0}")).collect();
            if l.len() > 1 {
                let last = l.pop().unwrap_or_default();
                l = vec![format!("{} and {last}", l.join(", "))];
            }
            format!(
                "{range}: flips between {} ms against the base — listen (often music or another mix)",
                l.join("")
            )
        }
    }
}

/// A fingerprint of an edit list's sync mapping (for "out of date"):
/// the order of its Dub items' offsets and speeds, neighbours with the same
/// one merged even across a fill or a mute between them. A mute, a fill or
/// a moved fill edge leave it as it is; a slip, a cut or a split with
/// another offset change it.
pub fn sync_fingerprint(edl: &Edl) -> String {
    use sha2::{Digest, Sha256};
    /// One Dub item's offset and speed.
    type Key = (Option<Samples>, Option<(i64, i64)>);
    let mut v: Vec<Key> = Vec::new();
    for it in edl
        .items
        .iter()
        .filter(|i| matches!(i, EdlItem::Dub { .. }))
    {
        let k = (it.dub_offset(), it.speed().map(|s| (s.num, s.den)));
        if v.last() != Some(&k) {
            v.push(k);
        }
    }
    let b = serde_json::to_vec(&v).unwrap_or_default();
    Sha256::digest(&b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// The re-encoded seconds the planner gives an edit list.
pub type CostFn<'a> = &'a dyn Fn(&Edl) -> Option<f64>;

fn snap(t: f64, er: f64, n: Samples) -> Samples {
    (((t * er) / n as f64).round() as Samples) * n
}

/// Measures the planned result of `edl` against the reference and groups
/// its anchors (no fixes yet).
pub fn measure(
    edl: &Edl,
    planned: &[f32],
    rate: u32,
    reference: &Signal<'_>,
    ref_info: &TrackInfo,
    params: &SyncParams,
) -> Result<SyncPrediction> {
    let er = edl.rate as f64;
    let info = TrackInfo {
        label: "planned".into(),
        stream_index: 0,
        rate: edl.rate,
        frame_samples: Some(edl.frame_samples),
        frame_count: None,
        lead_samples: 0,
        container_delay_secs: 0.0,
        duration_secs: edl.out_len() as f64 / er,
    };
    let input = SyncInput {
        reference: TrackInput {
            analysis: *reference,
            preview: None,
            info: ref_info.clone(),
        },
        dub: TrackInput {
            analysis: Signal::mono(planned, rate),
            preview: None,
            info,
        },
        speed_hint: None,
    };
    let map = sync::analyze(&input, params)?;
    let gp = GroupParams {
        chunk_secs: params.chunk_secs,
        ..GroupParams::default()
    };
    let pts = reliable_points(&map, &Signal::mono(planned, rate), reference, &gp);
    let (sections, stretches) = group(&pts, &sections_of(edl), &gp);
    Ok(SyncPrediction {
        edl_hash: sync_fingerprint(edl),
        tolerance_ms: 0.0,
        worst_ms: worst_ms(&sections, &stretches),
        frame_ms: edl.frame_samples as f64 / er * 1000.0,
        anchors: sections.iter().map(|s| s.anchors).sum(),
        sections,
        stretches,
        note: None,
        improvements: vec![],
    })
}

/// Refines each jump's edges and gives jumps and wanders their whole-frame
/// fix with its cost.
pub fn add_fixes(
    p: &mut SyncPrediction,
    edl: &Edl,
    planned: &Signal<'_>,
    reference: &Signal<'_>,
    cost: CostFn<'_>,
) {
    let er = edl.rate as f64;
    let n = edl.frame_samples.max(1) as Samples;
    let frame = n as f64 / er;
    let frame_ms = frame * 1000.0;
    let out_len = edl.out_len();
    let base = cost(edl);
    let sections = p.sections.clone();
    for s in &mut p.stretches {
        let Some(sec) = sections.get(s.section) else {
            continue;
        };
        let main = sec.level_ms;
        let (sa, sb) = (sec.start_secs, sec.end_secs);
        let clamp = |t: f64| t.clamp(sa, sb);
        let quiet = |t: f64| -> (f64, f64) {
            quietest(planned, clamp(t - 2.0), clamp(t + 2.0), frame).unwrap_or((t, 0.0))
        };
        let sec_end = snap(sb, er, n).min(out_len);
        match s.kind {
            StretchKind::Jump => {
                let level = s.levels_ms.first().copied().unwrap_or(main + s.offset_ms);
                if let Some(t) = refine_step(
                    planned,
                    reference,
                    clamp(s.start_secs - 6.0),
                    clamp(s.start_secs + 6.0),
                    main,
                    level,
                ) {
                    s.start_secs = t;
                }
                if !s.to_end
                    && let Some(t) = refine_step(
                        planned,
                        reference,
                        clamp(s.end_secs - 6.0),
                        clamp(s.end_secs + 6.0),
                        level,
                        main,
                    )
                {
                    s.end_secs = t;
                }
                let k = (s.offset_ms / frame_ms).round() as i64;
                if k == 0 {
                    continue;
                }
                let (qa, qa_secs) = quiet(s.start_secs);
                let a = snap(qa, er, n);
                let (b, qb_secs) = if s.to_end {
                    (sec_end, None)
                } else {
                    let (qb, x) = quiet(s.end_secs);
                    (snap(qb, er, n).min(out_len), Some(x))
                };
                if b <= a {
                    continue;
                }
                let pieces = vec![(a, -k * n)];
                s.fix = fix_of(
                    edl,
                    "shift",
                    pieces,
                    b,
                    k.abs(),
                    (level - k as f64 * frame_ms).abs(),
                    std::iter::once(qa_secs).chain(qb_secs).collect(),
                    cost,
                    base,
                );
            }
            StretchKind::Wander => {
                let l0 = s.levels_ms.first().copied().unwrap_or(main) - main;
                let l1 = s.levels_ms.last().copied().unwrap_or(main) - main;
                let (t0, t1) = (s.start_secs, s.end_secs);
                let x = |t: f64| l0 + (l1 - l0) * (t - t0) / (t1 - t0).max(1e-9);
                let k = |t: f64| (x(t) / frame_ms).round() as i64;
                if k(t0) == 0 && k(t1) == 0 {
                    continue;
                }
                // Each crossing of a half frame, snapped to a quiet point.
                let mut pieces: Vec<(Samples, Samples)> = Vec::new();
                let mut quiets = Vec::new();
                if k(t0) != 0 {
                    let (q, qs) = quiet(t0);
                    pieces.push((snap(q, er, n), -k(t0) * n));
                    quiets.push(qs);
                }
                let (ka, kb) = (k(t0), k(t1));
                let steps: Vec<i64> = if kb > ka {
                    (ka + 1..=kb).collect()
                } else {
                    (kb..ka).rev().collect()
                };
                for j in steps {
                    let edge = if kb > ka {
                        j as f64 - 0.5
                    } else {
                        j as f64 + 0.5
                    };
                    let tc = t0 + (edge * frame_ms - l0) / (l1 - l0) * (t1 - t0);
                    let (q, qs) = quiet(tc);
                    let at = snap(q, er, n);
                    if pieces.last().is_some_and(|p| at <= p.0) {
                        continue;
                    }
                    pieces.push((at, -j * n));
                    quiets.push(qs);
                }
                let b = if s.to_end {
                    sec_end
                } else {
                    snap(quiet(t1).0, er, n).min(out_len)
                };
                pieces.retain(|p| p.0 < b);
                if pieces.is_empty() {
                    continue;
                }
                let frames = ka.abs().max(kb.abs());
                s.fix = fix_of(
                    edl,
                    "joins",
                    pieces,
                    b,
                    frames,
                    (main.abs() + frame_ms / 2.0).min(s.total_ms),
                    quiets,
                    cost,
                    base,
                );
            }
            StretchKind::Unsure => {}
        }
    }
    // Free improvements: a section whose main level is a whole frame or
    // more off the base moves by whole frames when that costs 0 s
    // re-encoded, even under the tolerance.
    p.improvements.clear();
    for (k, sec) in sections.iter().enumerate() {
        if sec.anchors < 10 {
            continue;
        }
        let level = sec.level_ms;
        let kf = (level / frame_ms).round() as i64;
        let left = (level - kf as f64 * frame_ms).abs();
        if kf == 0 || left + 2.0 >= level.abs() {
            continue;
        }
        let (sa, sb) = (sec.start_secs, sec.end_secs);
        let (qa, qs) = quietest(planned, sa, (sa + 2.0).min(sb), frame).unwrap_or((sa, 0.0));
        let a = snap(qa, er, n).max(0);
        let b = snap(sb, er, n).min(out_len);
        if b <= a {
            continue;
        }
        let Some(f) = fix_of(
            edl,
            "shift",
            vec![(a, -kf * n)],
            b,
            kf.abs(),
            left,
            vec![qs],
            cost,
            base,
        ) else {
            continue;
        };
        if f.reencoded_secs.is_none_or(|x| x >= 0.0005) {
            continue;
        }
        p.improvements.push(Stretch {
            start_secs: sa,
            end_secs: sb,
            kind: StretchKind::Jump,
            offset_ms: level,
            total_ms: level.abs(),
            levels_ms: vec![level],
            anchors: sec.anchors,
            section: k,
            to_end: b >= out_len,
            fix: Some(f),
        });
    }
}

#[allow(clippy::too_many_arguments)] // reason: one fix's parts, built in one place
fn fix_of(
    edl: &Edl,
    option: &str,
    pieces: Vec<(Samples, Samples)>,
    b: Samples,
    frames: i64,
    residual_ms: f64,
    quiet_secs: Vec<f64>,
    cost: CostFn<'_>,
    base: Option<f64>,
) -> Option<StretchFix> {
    let items = shift_items(edl, &pieces, b).ok()?;
    let mut t = edl.clone();
    t.replace_range(pieces[0].0, Some(b), &items).ok()?;
    let reencoded_secs = match (cost(&t), base) {
        (Some(x), Some(y)) => Some((x - y).max(0.0)),
        _ => None,
    };
    Some(StretchFix {
        option: option.into(),
        pieces,
        end: b,
        frames,
        residual_ms,
        reencoded_secs,
        quiet_secs,
    })
}

fn cost_words(x: Option<f64>) -> String {
    match x {
        Some(x) if x < 0.0005 => "0 s re-encoded".into(),
        Some(x) => format!("{x:.2} s re-encoded (a bridge)"),
        None => "re-encoding not measured".into(),
    }
}

/// The `sync_step` review items of `p`'s stretches over `tolerance_ms` on
/// `edl`, numbered from `next_id`.
pub fn step_items(
    edl: &Edl,
    p: &SyncPrediction,
    tolerance_ms: f64,
    next_id: u32,
) -> Vec<ReviewItem> {
    let er = edl.rate as f64;
    let n = edl.frame_samples.max(1) as Samples;
    let codec = codec_word(edl.frame_samples);
    let out_len = edl.out_len();
    let mut id = next_id;
    let mut v = Vec::new();
    // Over-tolerance stretches, then the free improvements of sections that
    // hold no such stretch.
    let over: Vec<&Stretch> = p.over(tolerance_ms).collect();
    let improve: Vec<&Stretch> = p
        .improvements
        .iter()
        .filter(|i| !over.iter().any(|s| s.section == i.section))
        .collect();
    for (s, improving) in over
        .into_iter()
        .map(|s| (s, false))
        .chain(improve.into_iter().map(|s| (s, true)))
    {
        let fix = s.fix.as_ref();
        let a = fix.map_or_else(|| snap(s.start_secs, er, n).max(0), |f| f.pieces[0].0);
        let b = fix.map_or_else(|| snap(s.end_secs, er, n).min(out_len), |f| f.end);
        if b <= a {
            continue;
        }
        let words = if improving {
            format!(
                "{}–{}: {:.0} ms {} than the base; {} whole {codec} frame{} closer for free",
                short_tc(s.start_secs),
                if s.to_end {
                    "end".to_string()
                } else {
                    short_tc(s.end_secs)
                },
                s.offset_ms.abs(),
                if s.offset_ms > 0.0 {
                    "earlier"
                } else {
                    "later"
                },
                fix.map_or(0, |f| f.frames),
                if fix.is_some_and(|f| f.frames == 1) {
                    ""
                } else {
                    "s"
                },
            )
        } else {
            stretch_words(s, p.frame_ms, codec)
        };
        let mut options = Vec::new();
        if let Some(f) = fix
            && let Ok(items) = shift_items(edl, &f.pieces, f.end)
        {
            let ms = f.frames as f64 * p.frame_ms;
            let text = if f.option == "shift" {
                let d = f.pieces[0].1;
                format!(
                    "Shift {}–{} by {} {codec} frame{} ({ms:.0} ms {}): {} at {}{} · {} · {:.0} ms left",
                    short_tc(a as f64 / er),
                    if b >= out_len {
                        "end".to_string()
                    } else {
                        short_tc(b as f64 / er)
                    },
                    count_word(f.frames),
                    if f.frames == 1 { "" } else { "s" },
                    if d < 0 { "later" } else { "earlier" },
                    if d < 0 {
                        "silence frames"
                    } else {
                        "frames dropped"
                    },
                    short_tc(a as f64 / er),
                    f.quiet_secs
                        .first()
                        .filter(|q| **q > 0.0)
                        .map(|q| format!(" (quiet {q:.1} s)"))
                        .unwrap_or_default(),
                    cost_words(f.reencoded_secs),
                    f.residual_ms
                )
            } else {
                format!(
                    "{} whole-frame steps at quiet points · {} · about {:.0} ms left (a speed section instead would re-encode {:.0} s)",
                    f.pieces.len(),
                    cost_words(f.reencoded_secs),
                    f.residual_ms,
                    (b - a) as f64 / er
                )
            };
            options.push(ReviewOption {
                name: f.option.clone(),
                description: text,
                items,
            });
        }
        options.push(ReviewOption {
            name: "keep".into(),
            description: if s.kind == StretchKind::Unsure {
                "Keep as is after listening (give a reason)".into()
            } else {
                "Keep as is (give a reason)".into()
            },
            items: edl.items.iter().filter_map(|it| it.clipped(a, b)).collect(),
        });
        v.push(ReviewItem {
            id,
            kind: ReviewKind::SyncStep,
            message: format!(
                "sync {} {:.3}–{:.3} s: offset {:+.1} ms, total {:.1} ms, tolerance {:.0} ms, frames {}; {}",
                if improving { "improve" } else { s.kind.as_str() },
                a as f64 / er,
                b as f64 / er,
                s.offset_ms,
                s.total_ms,
                tolerance_ms,
                fix.map_or(0, |f| f.frames),
                words
            ),
            out_start: a,
            out_end: b,
            tail: false,
            options,
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        });
        id += 1;
    }
    v
}

/// The next free review id of a fit.
pub fn next_review_id(review: &im::Vector<ReviewItem>) -> u32 {
    review.iter().map(|r| r.id).max().unwrap_or(0) + 1
}

/// The whole prediction of `edl`: planned audio, measurement, fixes.
pub fn predict(
    edl: &Edl,
    dub: &Signal<'_>,
    reference: &Signal<'_>,
    ref_info: &TrackInfo,
    params: &SyncParams,
    tolerance_ms: f64,
    cost: CostFn<'_>,
) -> Result<SyncPrediction> {
    let Some(planned) = planned_audio(edl, dub, reference) else {
        return Ok(SyncPrediction {
            edl_hash: sync_fingerprint(edl),
            tolerance_ms,
            frame_ms: edl.frame_samples as f64 / edl.rate as f64 * 1000.0,
            note: Some("not predicted: a whole-track retime".into()),
            ..Default::default()
        });
    };
    if planned.len() < (dub.rate as usize) * 20 {
        return Err(anyhow!("the result is too short to predict its sync"));
    }
    let mut p = measure(edl, &planned, dub.rate, reference, ref_info, params)?;
    p.tolerance_ms = tolerance_ms;
    add_fixes(
        &mut p,
        edl,
        &Signal::mono(&planned, dub.rate),
        reference,
        cost,
    );
    Ok(p)
}

/// Adds the sections' main levels and the stretches of a render's final
/// sync to its summary, grouped on the edit list's sections.
pub fn add_stretches(
    s: &mut qc::SyncSummary,
    map: &sync::MatchMap,
    edl: &Edl,
    out: &Signal<'_>,
    reference: &Signal<'_>,
) {
    let gp = GroupParams::default();
    let pts = reliable_points(map, out, reference, &gp);
    let (levels, stretches) = group(&pts, &sections_of(edl), &gp);
    s.levels = levels;
    s.stretches = stretches;
}

/// Judges a render's final sync by the prediction's rule: it fails only
/// when a section's main level or a stretch is over the tolerance (beyond
/// the measurement margin); isolated anchors are information. Nothing to
/// listen to on a pass. Without measured sections the anchor-level verdict
/// stays.
pub fn judge_final_sync(c: &mut qc::Check, s: &qc::SyncSummary, tolerance_ms: f64) {
    if !s.levels.iter().any(|l| l.anchors > 0) {
        return;
    }
    let v = edl::predict::sync_verdict(&s.levels, &s.stretches, tolerance_ms);
    let isolated = c
        .at_secs
        .iter()
        .filter(|t| {
            !s.stretches
                .iter()
                .any(|x| **t >= x.start_secs - 8.0 && **t <= x.end_secs)
        })
        .count();
    c.status = if v.fail {
        qc::Status::Fail
    } else {
        qc::Status::Pass
    };
    c.at_secs = v.over_at.clone();
    c.value = Some(v.worst_ms);
    c.message = format!(
        "{} — judged by sections and stretches: worst {:.1} ms against {:.0} ms (+{:.0} ms margin){}",
        c.message,
        v.worst_ms,
        tolerance_ms,
        edl::predict::SYNC_MARGIN_MS,
        if isolated > 0 {
            format!("; {isolated} isolated anchor(s) off, information only")
        } else {
            String::new()
        }
    );
}

/// `analysis_summary`'s `predicted` of a fit judged with `tolerance_ms`,
/// and whether the edit list changed since it was measured.
pub fn summary_json(p: &SyncPrediction, edl: &Edl, tolerance_ms: f64) -> (serde_json::Value, bool) {
    let stale = p.edl_hash != sync_fingerprint(edl);
    let codec = codec_word(edl.frame_samples);
    let stretches: Vec<serde_json::Value> = p
        .stretches
        .iter()
        .map(|s| {
            serde_json::json!({
                "start_secs": s.start_secs, "end_secs": s.end_secs, "kind": s.kind,
                "offset_ms": s.offset_ms, "total_ms": s.total_ms, "levels_ms": s.levels_ms,
                "to_end": s.to_end, "over": edl::predict::over_tolerance(s.total_ms, tolerance_ms),
                "words": stretch_words(s, p.frame_ms, codec),
                "fix": s.fix,
            })
        })
        .collect();
    (
        serde_json::json!({
            "words": p.words(tolerance_ms),
            "worst_ms": p.worst_ms,
            "tolerance_ms": tolerance_ms,
            "over": p.over(tolerance_ms).count(),
            "frame_ms": p.frame_ms,
            "stale": stale,
            "note": p.note,
            "stretches": stretches,
        }),
        stale,
    )
}

/// The ops that make every fit's open `sync_step` items again from its
/// stored prediction with a new tolerance.
pub fn rejudge_ops(st: &project::ProjectState, tolerance_ms: f64) -> Vec<project::Op> {
    let mut ops = Vec::new();
    for (id, f) in st.fits.iter() {
        let (Some(p), Some(edl)) = (
            f.analysis.as_ref().and_then(|a| a.predicted.as_ref()),
            f.edl.as_ref(),
        ) else {
            continue;
        };
        let mut p = p.clone();
        p.tolerance_ms = tolerance_ms;
        let items = step_items(edl, &p, tolerance_ms, next_review_id(&f.review));
        ops.push(project::Op::SetSyncSteps {
            track: id.clone(),
            predicted: Some(p),
            items,
        });
    }
    ops
}

impl crate::pipeline::Session {
    /// The predicted final sync of `edl` with the tracks of the
    /// selected fit already loaded: QC's matcher parameters (a frame-copy
    /// drift fit at speed 1), the fixes' costs from the render planner.
    pub(crate) fn predict_edl(
        &self,
        edl: &Edl,
        r: &sync::Track,
        d: &sync::Track,
        tolerance_ms: f64,
        frame_copy: bool,
    ) -> Result<SyncPrediction> {
        let mut params = SyncParams::default();
        if frame_copy {
            params.max_snap_drift_secs = Some(0.25);
        }
        let dub = self.dub_stream().ok();
        let cost = |e: &Edl| -> Option<f64> {
            let ds = dub.as_ref()?;
            let st = self.render_settings(ds.index.codec, &[]);
            render::plan(e, ds.index.units.len() as i64, &st, 0.0)
                .ok()
                .map(|p| p.budget.reencoded_secs)
        };
        predict(
            edl,
            &d.analysis_signal()?,
            &r.analysis_signal()?,
            &r.info,
            &params,
            tolerance_ms,
            &cost,
        )
    }

    /// `sync_predict`: the predicted sync of the selected fit's current
    /// edit list, stored with its `sync_step` items as one node.
    pub fn sync_predict(&mut self) -> Result<serde_json::Value> {
        self.stage(0.0, "decoding reference and dub")?;
        let (r, d) = self.load_tracks()?;
        let edl = self.edl()?.clone();
        let tolerance = self.project.state().settings.sync_tolerance();
        self.stage(0.5, STAGE)?;
        let fc = crate::drift::frame_copy_plan(self.analysis()).is_some();
        let p = self.predict_edl(&edl, &r, &d, tolerance, fc)?;
        let f = self.fit()?;
        let items = step_items(&edl, &p, tolerance, next_review_id(&f.review));
        let track = self.fit_id()?;
        let words = p.words(tolerance);
        let n = items.len();
        let label = format!("Predicted sync of {track}: {words}");
        self.apply_labeled(
            project::Op::SetSyncSteps {
                track: track.clone(),
                predicted: Some(p.clone()),
                items,
            },
            project::Actor::Auto,
            &label,
        )?;
        Ok(serde_json::json!({
            "track": track,
            "words": words,
            "review_items": n,
            "predicted": p,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use edl::predict::SectionLevel;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect()
    }

    #[test]
    fn planned_audio_follows_the_edit_list() {
        // 8 kHz dub = reference shifted by 2 s; the edit list maps it back.
        let r = noise(8000 * 20, 3);
        let d: Vec<f32> = std::iter::repeat_n(0.0, 16000)
            .chain(r.iter().copied())
            .collect();
        let mut e = Edl::new(48_000, 1, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 96_000,
            len: 48_000 * 10,
            speed: None,
        });
        e.items.push_back(EdlItem::Silence {
            out_start: 48_000 * 10,
            len: 48_000 * 5,
        });
        let (ds, rs) = (Signal::mono(&d, 8000), Signal::mono(&r, 8000));
        let p = planned_audio(&e, &ds, &rs).unwrap();
        assert_eq!(p.len(), 8000 * 15);
        assert!((p[1234] - r[1234]).abs() < 1e-6);
        assert!(p[8000 * 12] == 0.0);
        assert_eq!(sections_of(&e), vec![(0.0, 10.0)]);
        // A mute inside leaves the sync mapping as it is; a slip changes it.
        let fp = sync_fingerprint(&e);
        let mut m = e.clone();
        m.replace_range(
            48_000 * 2,
            Some(48_000 * 3),
            &[EdlItem::Silence {
                out_start: 48_000 * 2,
                len: 48_000,
            }],
        )
        .unwrap();
        assert_eq!(sync_fingerprint(&m), fp);
        let mut sl = e.clone();
        sl.replace_range(
            48_000 * 4,
            Some(48_000 * 5),
            &[EdlItem::Dub {
                out_start: 48_000 * 4,
                dub_start: 48_000 * 4 + 96_000 + 1024,
                len: 48_000,
                speed: None,
            }],
        )
        .unwrap();
        assert_ne!(sync_fingerprint(&sl), fp);
    }

    fn jump_prediction() -> SyncPrediction {
        SyncPrediction {
            frame_ms: 1024.0 / 48.0,
            worst_ms: 31.0,
            sections: vec![SectionLevel {
                start_secs: 0.0,
                end_secs: 600.0,
                level_ms: 9.6,
                anchors: 140,
            }],
            stretches: vec![Stretch {
                start_secs: 400.0,
                end_secs: 600.0,
                kind: StretchKind::Jump,
                offset_ms: 21.4,
                total_ms: 31.0,
                levels_ms: vec![31.0],
                anchors: 50,
                section: 0,
                to_end: true,
                fix: None,
            }],
            ..Default::default()
        }
    }

    fn long_edl() -> Edl {
        let mut e = Edl::new(48_000, 1024, 2);
        e.items.push_back(EdlItem::Dub {
            out_start: 0,
            dub_start: 1024 * 100,
            len: 1024 * (600 * 48_000 / 1024),
            speed: None,
        });
        e
    }

    /// A whole-frame jump gets `shift` (a silence frame where the
    /// result plays early), costs what the planner says (0 s here) and
    /// leaves the rest of its error; `keep` is always there.
    #[test]
    fn a_jump_gets_a_whole_frame_shift_and_keep() {
        let e = long_edl();
        let mut p = jump_prediction();
        let planned = vec![0.01f32; 8000 * 600];
        let r = planned.clone();
        let zero = |_: &Edl| Some(0.0);
        add_fixes(
            &mut p,
            &e,
            &Signal::mono(&planned, 8000),
            &Signal::mono(&r, 8000),
            &zero,
        );
        let f = p.stretches[0].fix.as_ref().unwrap();
        assert_eq!(f.option, "shift");
        assert_eq!(f.frames, 1);
        assert_eq!(f.pieces[0].1, -1024);
        assert!((f.residual_ms - 9.67).abs() < 0.1, "{f:?}");
        assert_eq!(f.reencoded_secs, Some(0.0));
        assert_eq!(f.end, e.out_len());
        // Flagged at 20 ms, not at 40 ms.
        assert_eq!(step_items(&e, &p, 40.0, 7).len(), 0);
        let v = step_items(&e, &p, 20.0, 7);
        assert_eq!(v.len(), 1);
        let it = &v[0];
        assert_eq!((it.id, it.kind, it.tail), (7, ReviewKind::SyncStep, false));
        assert_eq!(it.option_names(), vec!["shift", "keep"]);
        assert_eq!(it.default_option, "keep");
        assert!(
            it.options[0].description.contains("0 s re-encoded"),
            "{}",
            it.options[0].description
        );
        assert!(
            it.message
                .contains("21 ms earlier than the rest of its section (one AAC frame)"),
            "{}",
            it.message
        );
        // Applying it inserts one silence frame and moves the rest.
        let mut t = e.clone();
        edl::ops::resolve_review(&mut t, it, "shift").unwrap();
        assert!(
            t.items
                .iter()
                .any(|x| matches!(x, EdlItem::Silence { len, .. } if *len == 1024))
        );
        assert_eq!(t.items.last().unwrap().dub_offset(), Some(1024 * 99));
        assert_eq!(t.out_len(), e.out_len());
        // Keep changes nothing.
        let mut k = e.clone();
        edl::ops::resolve_review(&mut k, it, "keep").unwrap();
        assert_eq!(k, e);
    }

    /// A step under half a frame has no whole-frame fix: only `keep`.
    #[test]
    fn a_step_under_half_a_frame_can_only_be_kept() {
        let e = long_edl();
        let mut p = jump_prediction();
        p.stretches[0].offset_ms = 8.0;
        p.stretches[0].levels_ms = vec![17.6];
        p.stretches[0].total_ms = 17.6;
        let planned = vec![0.01f32; 8000 * 600];
        let zero = |_: &Edl| Some(0.0);
        add_fixes(
            &mut p,
            &e,
            &Signal::mono(&planned, 8000),
            &Signal::mono(&planned, 8000),
            &zero,
        );
        assert!(p.stretches[0].fix.is_none());
        // 17.6 ms is over 14 ms by more than the 3 ms margin.
        let v = step_items(&e, &p, 14.0, 1);
        assert_eq!(v[0].option_names(), vec!["keep"]);
    }

    /// A wander over more than a frame gets whole-frame joins with their
    /// cost; an unsure stretch only `keep` with "listen".
    #[test]
    fn a_wander_gets_joins_and_unsure_only_listen() {
        let e = long_edl();
        let mut p = jump_prediction();
        p.stretches[0] = Stretch {
            start_secs: 100.0,
            end_secs: 300.0,
            kind: StretchKind::Wander,
            offset_ms: 40.0,
            total_ms: 49.6,
            levels_ms: vec![9.6, 49.6],
            anchors: 50,
            section: 0,
            to_end: false,
            fix: None,
        };
        p.stretches.push(Stretch {
            start_secs: 400.0,
            end_secs: 450.0,
            kind: StretchKind::Unsure,
            offset_ms: 78.0,
            total_ms: 87.8,
            levels_ms: vec![28.3, 41.8, 87.8],
            anchors: 12,
            section: 0,
            to_end: false,
            fix: None,
        });
        let planned = vec![0.01f32; 8000 * 600];
        let cost = |x: &Edl| Some(x.items.len() as f64 * 0.1);
        add_fixes(
            &mut p,
            &e,
            &Signal::mono(&planned, 8000),
            &Signal::mono(&planned, 8000),
            &cost,
        );
        let f = p.stretches[0].fix.as_ref().unwrap();
        assert_eq!(f.option, "joins");
        assert_eq!(f.pieces.len(), 2, "{f:?}");
        assert_eq!(
            f.pieces.iter().map(|x| x.1).collect::<Vec<_>>(),
            vec![-1024, -2048]
        );
        assert!(f.reencoded_secs.unwrap() > 0.0);
        let v = step_items(&e, &p, 40.0, 1);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].option_names(), vec!["joins", "keep"]);
        assert!(v[0].options[0].description.contains("speed section"));
        assert_eq!(v[1].option_names(), vec!["keep"]);
        assert!(v[1].message.contains("listen"), "{}", v[1].message);
    }
}
