//! The facts behind the Analyze, Review and Render + QC steps of the
//! guided workflow: open decisions per fit, the confidence word, review
//! items with their template kind and numbers, and QC checks in releaser
//! words. Structured data; the screens (and Claude) compose their sentences
//! from it.

use project::ProjectState;
use qc::{QcReport, Status};
use serde::Serialize;
use serde_json::{Value, json};

use crate::editor::{self as ed, FitInput, Region};
use crate::roles::track_name;

/// The decision regions of one fit (cuts, fills, mutes, silences, speed
/// sections, review items) with their states, as the editor shows them.
pub fn fit_decisions(st: &ProjectState, fit: &str) -> Vec<Region> {
    let Some(f) = st.fits.get(fit) else {
        return vec![];
    };
    let Some(edl) = f.edl.as_ref() else {
        return vec![];
    };
    let name = track_name(st, fit);
    let review: Vec<_> = f.review.iter().cloned().collect();
    ed::fit_regions(&FitInput {
        track: fit,
        name: &name,
        edl,
        suggested: f.suggested.as_ref(),
        states: &f.decisions,
        review: &review,
        ads: f.ads.as_ref(),
        pauses: f.analysis.as_ref().map_or(&[][..], |a| &a.pauses),
    })
    .into_iter()
    .filter(|r| r.key.is_some())
    .collect()
}

/// Open decisions of a fit: (unconfirmed suggestions, decisions that need
/// a choice). A review item covering several regions counts once.
pub fn open_decisions(st: &ProjectState, fit: &str) -> (usize, usize) {
    let mut seen = Vec::new();
    let (mut sug, mut needs) = (0, 0);
    for r in fit_decisions(st, fit) {
        let k = r.key.clone().unwrap_or_default();
        if seen.contains(&k) {
            continue;
        }
        seen.push(k);
        match r.state.as_deref() {
            Some(ed::SUGGESTED) => sug += 1,
            Some(ed::NEEDS) => needs += 1,
            _ => {}
        }
    }
    (sug, needs)
}

/// Confidence in words: the lowest section median peak ratio ≥ 20 and no
/// open boundary → high; 8–20 → medium; below 8 or an open boundary → low.
pub fn confidence_word(min_psr: f64, open_boundary: bool) -> &'static str {
    if open_boundary || min_psr < 8.0 {
        "low"
    } else if min_psr < 20.0 {
        "medium"
    } else {
        "high"
    }
}

/// Seconds in words for releaser text: `0.28 s`, `30 s`, `1:04`.
pub fn secs(s: f64) -> String {
    let a = s.abs();
    if a < 10.0 {
        format!("{a:.2} s")
    } else {
        format!("{a:.1} s")
    }
}

/// The review template of a review item and its numbers.
pub fn review_template(
    r: &edl::ReviewItem,
    rate: f64,
    ad: Option<&project::AdCandidate>,
) -> (String, Value) {
    use edl::ReviewKind as K;
    let a = r.out_start as f64 / rate;
    let b = r.out_end as f64 / rate;
    let nums = |pairs: &[(&str, &str)]| -> Value {
        let mut v = json!({});
        for (k, name) in pairs {
            if let Some(x) = number_after(&r.message, name) {
                v[*k] = json!(x);
            }
        }
        v
    };
    match r.kind {
        K::Gap if r.tail => {
            // "outro: reference runs X s past the last match (dub has Y s more)"
            let mut v = nums(&[("past_secs", "runs "), ("dub_more_secs", "dub has ")]);
            v["at_secs"] = json!(a);
            // Per option: how much shorter "keep" ends, the silence
            // "keep_silence" adds, the original "fill" plays.
            let span = (r.out_end - r.out_start) as f64;
            let len = |o: &str, f: fn(&edl::EdlItem) -> bool| {
                r.option(o).map(|o| {
                    o.items
                        .iter()
                        .filter(|x| f(x))
                        .map(|x| x.len())
                        .sum::<i64>() as f64
                })
            };
            let round = |x: f64| (x / rate * 1000.0).round() / 1000.0;
            if let Some(k) = len("keep", |_| true) {
                v["short_secs"] = json!(round(span - k));
            }
            if let Some(x) = len("keep_silence", |x| {
                matches!(x, edl::EdlItem::Silence { .. })
            }) {
                v["silence_secs"] = json!(round(x));
            }
            if let Some(x) = len("fill", |x| matches!(x, edl::EdlItem::Fill { .. })) {
                v["fill_secs"] = json!(round(x));
            }
            ("end_original_longer".into(), v)
        }
        K::Gap if r.message.starts_with("intro") => {
            let mut v = nums(&[("ref_secs", "ref has "), ("dub_secs", "(dub ")]);
            v["at_secs"] = json!(0.0);
            v["secs"] = json!(b - a);
            ("start_original_longer".into(), v)
        }
        K::Gap if r.message.contains("cut ") => {
            let mut v = nums(&[("dub_secs", "cut "), ("repeat_secs", "(repeat ")]);
            v["at_secs"] = json!(a);
            let t = if v.get("repeat_secs").is_some() {
                "repeat_after_ad"
            } else {
                "cut"
            };
            (t.into(), v)
        }
        K::Gap => {
            let mut v = nums(&[("dub_secs", "dub "), ("ref_secs", "ref ")]);
            v["at_secs"] = json!(a);
            v["end_secs"] = json!(b);
            ("replacement".into(), v)
        }
        K::Boundary => {
            let mut v = nums(&[("contrast", "contrast (")]);
            v["at_secs"] = json!(a);
            ("unclear_boundary".into(), v)
        }
        K::Speed => {
            let tempo = r.message.contains("pitch preserved") || r.message.contains("mixed chain");
            let mut v = nums(&[("pitch_st", "dub bed "), ("resample_st", "would show ")]);
            v["at_secs"] = json!(a);
            v["end_secs"] = json!(b);
            if let Some(x) = r
                .option("resample")
                .and_then(|o| number_after(&o.description, "pitch moves "))
            {
                v["speed_shift_st"] = json!(x.abs());
            }
            // "speed 1/0.95" → the ratio in the message.
            if let Some(sp) = r.message.split("speed ").nth(1) {
                v["ratio_label"] = json!(sp.split_whitespace().next().unwrap_or(""));
            }
            (
                if tempo {
                    "tempo_section"
                } else {
                    "speed_unclear"
                }
                .into(),
                v,
            )
        }
        K::FrameFix => {
            // "frame correction in part 1: drop one frame (32 ms) at 461.300 s;
            // part drift 44 ms, worst 19 ms, without it 28 ms, quiet 0.9 s"
            let mut v = nums(&[
                ("part", "in part "),
                ("frame_ms", "frame ("),
                ("at_secs", ") at "),
                ("drift_ms", "part drift "),
                ("worst_ms", "worst "),
                ("without_ms", "without it "),
                ("quiet_secs", "quiet "),
            ]);
            v["drop"] = json!(r.message.contains(": drop "));
            v["end_secs"] = json!(b);
            if v.get("at_secs").is_none() {
                v["at_secs"] = json!(a);
            }
            ("frame_fix".into(), v)
        }
        K::Sting => {
            // "sting at the start: sound in the dub where the base is
            // silent 0.000–0.192 s, frames 9"
            let mut v = nums(&[("frames", "frames ")]);
            v["at_secs"] = json!(a);
            v["end_secs"] = json!(b);
            v["secs"] = json!(b - a);
            v["edge"] = json!(if r.message.starts_with("sting at the end") {
                "end"
            } else {
                "start"
            });
            ("sting".into(), v)
        }
        K::SyncStep => {
            // "sync jump 1339.200–1420.000 s: offset +21.4 ms, total 31.0
            // ms, tolerance 20 ms, frames 1; 22:19–end: …"
            let mut v = nums(&[
                ("offset_ms", "offset "),
                ("total_ms", "total "),
                ("tolerance_ms", "tolerance "),
                ("frames", "frames "),
            ]);
            v["at_secs"] = json!(a);
            v["end_secs"] = json!(b);
            let kind = r
                .message
                .strip_prefix("sync ")
                .and_then(|x| x.split_whitespace().next())
                .unwrap_or("unsure");
            v["kind"] = json!(kind);
            v["words"] = json!(r.message.split_once("; ").map_or("", |x| x.1));
            v["reason"] = json!(r.reason);
            ("sync_step".into(), v)
        }
        K::Ad => {
            let mut v = json!({ "at_secs": a, "end_secs": b, "secs": b - a });
            let t = match ad {
                Some(c) => {
                    v["category"] = json!(ed::category_words(&c.category));
                    v["text"] = json!(c.text);
                    v["by"] = json!(c.by);
                    if c.category == "military_donation" {
                        "fundraising"
                    } else if c.category == "voiceover_credit" {
                        "long_credits"
                    } else if c.placement == "over_dialogue" {
                        "promo_over_dialogue"
                    } else {
                        "promo_over_content"
                    }
                }
                None => "promo_over_content",
            };
            (t.into(), v)
        }
    }
}

/// The first number after `key` in `s` (`"runs 7.100 s"` → 7.1). Accepts
/// a sign and a decimal point.
fn number_after(s: &str, key: &str) -> Option<f64> {
    let rest = &s[s.find(key)? + key.len()..];
    let n: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        .collect();
    n.parse().ok()
}

/// One QC check in releaser words.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct QcLine {
    /// The check's internal name (Details).
    pub check: String,
    /// Short name: Final sync, Integrity, Joins, …
    pub name: String,
    /// `pass`, `info`, `warn`, `fail`.
    pub status: String,
    pub text: String,
    /// The measurement and its limit, when the check has them.
    pub value: Option<f64>,
    pub limit: Option<String>,
    pub at_secs: Vec<f64>,
    /// `show`, `smooth_join`, `rerender`, `review`.
    pub actions: Vec<String>,
    /// The check's own message (Details panel).
    pub detail: String,
    /// Final sync: its parts in words ("~10 ms everywhere: rounding to
    /// whole AAC frames (expected)").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// Final sync: the stretches over ½ frame + 2 ms, each with
    /// `words`, `start_secs`, `end_secs`, `kind`, `total_ms`, `over` (the
    /// tolerance), `review` (its Check moment), `accepted` (the reason) and
    /// `actions` (`show`, `rematch`, `accept`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stretches: Vec<Value>,
    /// Original bed level: one row per fill or mute (see [`bed_rows`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub beds: Vec<Value>,
}

/// The codec of a frame length in ms (for the words).
fn codec_of_frame_ms(ms: f64) -> &'static str {
    let near = |x: f64| (ms - x).abs() < 0.1;
    if near(1024.0 / 48.0) || near(1024.0 / 44.1) {
        "AAC"
    } else if near(32.0) || near(1536.0 / 44.1) {
        "AC-3"
    } else if near(512.0 / 48.0) {
        "DTS"
    } else if near(20.0) {
        "Opus"
    } else {
        "audio"
    }
}

/// The parts and stretch rows of a final-sync line from the report's
/// summary and the fit's review items (a stretch's Check moment and whether
/// it was kept with a reason). Returns the parts, the rows and whether
/// every stretch over the limit was accepted with a reason.
pub fn final_sync_parts(
    sum: &qc::SyncSummary,
    review: &[edl::ReviewItem],
    rate: f64,
) -> (Vec<String>, Vec<Value>, bool) {
    let frame_ms = sum.frame_ms.unwrap_or(1024.0 / 48.0);
    let limit = sum.limit_ms.unwrap_or(20.0);
    let half = frame_ms / 2.0 + 2.0;
    let codec = codec_of_frame_ms(frame_ms);
    let mut parts = Vec::new();
    let lv: Vec<&edl::SectionLevel> = sum.levels.iter().filter(|l| l.anchors > 0).collect();
    if !lv.is_empty() {
        let worst = lv.iter().map(|l| l.level_ms.abs()).fold(0.0, f64::max);
        if worst <= half {
            parts.push(format!(
                "~{worst:.0} ms everywhere: rounding to whole {codec} frames (expected)"
            ));
        } else {
            for l in lv.iter().filter(|l| l.level_ms.abs() > half) {
                parts.push(format!(
                    "the section from {} is {:.0} ms {}",
                    ed::short_tc(l.start_secs),
                    l.level_ms.abs(),
                    if l.level_ms > 0.0 { "early" } else { "late" }
                ));
            }
        }
    }
    let mut rows = Vec::new();
    let mut all_accepted = true;
    let mut any_over = false;
    for st in sum.stretches.iter().filter(|x| x.total_ms > half) {
        let over = edl::predict::over_tolerance(st.total_ms, limit);
        let item = review.iter().find(|r| {
            r.kind == edl::ReviewKind::SyncStep
                && (r.out_start as f64 / rate) < st.end_secs
                && (r.out_end as f64 / rate) > st.start_secs
        });
        let accepted = item
            .filter(|r| r.resolved.as_deref() == Some("keep"))
            .and_then(|r| r.reason.clone());
        if over {
            any_over = true;
            all_accepted &= accepted.is_some();
        }
        rows.push(json!({
            "words": crate::predict::stretch_words(st, frame_ms, codec),
            "start_secs": st.start_secs, "end_secs": st.end_secs,
            "kind": st.kind, "total_ms": st.total_ms, "over": over,
            "review": item.map(|r| r.id), "accepted": accepted,
            "actions": ["show", "rematch", "accept"],
        }));
    }
    (parts, rows, any_over && all_accepted)
}

/// Every check of a report as a line in words, with a final sync's parts
/// judged against the fit's review items.
pub fn qc_lines_for(report: &QcReport, review: &[edl::ReviewItem], rate: f64) -> Vec<QcLine> {
    qc_lines_in(
        report,
        &QcContext {
            review,
            keeps: &[],
            edl: None,
            rate,
        },
    )
}

/// What a fit's QC lines are judged with besides the report: its review
/// items (a final sync's accepted stretches), its stored QC keeps and its
/// edit list now.
pub struct QcContext<'a> {
    pub review: &'a [edl::ReviewItem],
    pub keeps: &'a [project::QcKeep],
    pub edl: Option<&'a edl::Edl>,
    pub rate: f64,
}

impl<'a> QcContext<'a> {
    /// The context of `fit` (its review, keeps and edit list).
    pub fn of(review: &'a [edl::ReviewItem], fit: Option<&'a project::Fit>) -> Self {
        let edl = fit.and_then(|f| f.edl.as_ref());
        Self {
            review,
            keeps: fit.map_or(&[], |f| f.qc_keeps.as_slice()),
            edl,
            rate: edl.map_or(48_000.0, |e| e.rate as f64),
        }
    }
}

/// The bed rows of an "Original bed level" line against the stored
/// keeps. A row whose piece is kept (a keep of the same range, ±2 ms, whose
/// fill or mute the edit list still has) gets `kept` (the reason) and is no
/// finding; a row a keep covers whose piece has moved since gets
/// `kept_stale` and its words. The line's status is then the rows' not
/// kept, at least a warning while a kept row is over 2 dB, and its text
/// names the reasons.
fn apply_bed_keeps(l: &mut QcLine, cx: &QcContext<'_>) {
    let keeps: Vec<&project::QcKeep> = cx.keeps.iter().filter(|k| k.check == "bed_level").collect();
    if keeps.is_empty() || l.beds.is_empty() {
        return;
    }
    let rate = cx.rate.max(1.0);
    let secs = |x: i64| x as f64 / rate;
    let still = |k: &project::QcKeep| {
        cx.edl.is_none_or(|e| {
            e.items.iter().any(|it| {
                matches!(it, edl::EdlItem::Fill { .. } | edl::EdlItem::Mute { .. })
                    && it.out_start() == k.start
                    && it.out_end() == k.end
            })
        })
    };
    let mut reasons: Vec<String> = Vec::new();
    let mut worst = 0.0f64;
    let mut kept_over = false;
    let mut at = Vec::new();
    for row in &mut l.beds {
        let a = row["start_secs"].as_f64().unwrap_or(0.0);
        let b = row["end_secs"].as_f64().unwrap_or(0.0);
        let d = row["delta_db"].as_f64().unwrap_or(0.0);
        let over = row["over"].as_bool().unwrap_or(false);
        let same = keeps
            .iter()
            .find(|k| (secs(k.start) - a).abs() <= 0.002 && (secs(k.end) - b).abs() <= 0.002);
        match same {
            Some(k) if still(k) => {
                row["kept"] = json!(k.reason);
                kept_over |= over;
                if over && !reasons.contains(&k.reason) {
                    reasons.push(k.reason.clone());
                }
                continue;
            }
            _ => {
                // The keep of this row, or one over it, whose piece moved.
                let gone = same.copied().or_else(|| {
                    keeps
                        .iter()
                        .find(|k| secs(k.start) < b && secs(k.end) > a && !still(k))
                        .copied()
                });
                if let Some(k) = gone {
                    row["kept_stale"] = json!(k.reason);
                    row["stale_words"] = json!(format!(
                        "kept before as a natural change ({}), but the piece has moved since — decide again",
                        k.reason
                    ));
                }
            }
        }
        worst = worst.max(d.abs());
        if over {
            at.push(a);
        }
    }
    if l.beds.iter().all(|r| r.get("kept").is_none()) {
        return;
    }
    l.status = if worst > 4.0 {
        "fail"
    } else if worst > 2.0 || kept_over {
        "warn"
    } else {
        "pass"
    }
    .into();
    l.at_secs = at;
    if !reasons.is_empty() {
        l.text = format!("{} — kept: {}", l.text, reasons.join("; "));
    }
}

/// Every check of a report as a line in words, judged in a fit's context:
/// a final sync's accepted stretches and the stored QC keeps of its beds.
pub fn qc_lines_in(report: &QcReport, cx: &QcContext<'_>) -> Vec<QcLine> {
    let (review, rate) = (cx.review, cx.rate);
    report
        .checks
        .iter()
        .map(|c| {
            let mut l = qc_line(c);
            if c.name == "final sync"
                && let Some(sum) = &report.sync
            {
                let (parts, rows, accepted) = final_sync_parts(sum, review, rate);
                l.parts = parts;
                l.stretches = rows;
                if accepted && l.status == "fail" {
                    l.status = "warn".into();
                    let why: Vec<String> = l
                        .stretches
                        .iter()
                        .filter_map(|r| r["accepted"].as_str().map(str::to_string))
                        .collect();
                    l.text = format!("{} — accepted: {}", l.text, why.join("; "));
                }
            }
            if c.name == "join loudness" && c.message.contains(" bed ") {
                l.beds = bed_rows(&c.message);
                apply_bed_keeps(&mut l, cx);
            }
            l
        })
        .collect()
}

/// The first of "largest: fill 61.16 s at 0.000 s, …".
fn largest_piece(msg: &str) -> Option<(String, f64, f64)> {
    let rest = &msg[msg.find("largest: ")? + 9..];
    let mut w = rest.split_whitespace();
    let kind = w.next()?.to_string();
    let len = w.next()?.parse().ok()?;
    w.next()?; // "s"
    w.next()?; // "at"
    let at = w.next()?.parse().ok()?;
    Some((kind, len, at))
}

/// The bed rows of a `bed_level` check: `{start_secs, end_secs, bed_db,
/// dub_db, delta_db, over, actions}` (`match_level`: set the bed's gain to
/// the dub's level; `longer_fades`; `show`).
pub fn bed_rows(msg: &str) -> Vec<Value> {
    msg.split("; ")
        .filter_map(|r| {
            let r = r.strip_prefix('@')?;
            let (a, rest) = r.split_once('–')?;
            let a: f64 = a.parse().ok()?;
            let b: f64 = rest.split_whitespace().next()?.parse().ok()?;
            let bed = number_after(rest, "bed ")?;
            let dub = number_after(rest, "dub ")?;
            let d = number_after(rest, "(Δ ")?;
            Some(json!({
                "start_secs": a, "end_secs": b, "bed_db": bed, "dub_db": dub, "delta_db": d,
                "over": d.abs() > 2.0,
                "words": format!(
                    "{}–{}: the bed is {:.1} dB {} than the dub",
                    ed::short_tc(a), ed::short_tc(b), d.abs(), if d > 0.0 { "louder" } else { "quieter" }
                ),
                "match_words": format!("Match level ({}{:.1} dB)", if d > 0.0 { "−" } else { "+" }, d.abs()),
                "actions": ["match_level", "longer_fades", "show"],
            }))
        })
        .collect()
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Pass => "pass",
        Status::Info => "info",
        Status::Warn => "warn",
        Status::Fail => "fail",
    }
}

fn first_int(s: &str) -> Option<usize> {
    let n: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    n.parse().ok()
}

fn at_words(at: &[f64]) -> String {
    let mut v: Vec<String> = at.iter().take(3).map(|t| ed::short_tc(*t)).collect();
    if at.len() > 3 {
        v.push(format!("{} more", at.len() - 3));
    }
    v.join(", ")
}

/// Every check of a report as a line in words.
/// The outro decision in a duration check's message (`ending: <option>
/// <chosen|default> <secs> s`): option, chosen by the user, seconds.
fn ending(msg: &str) -> Option<(&str, bool, f64)> {
    let rest = &msg[msg.find("ending: ")? + 8..];
    let mut w = rest.split_whitespace();
    let name = w.next()?;
    let chosen = w.next()? == "chosen";
    let x = w.next()?.parse().ok()?;
    Some((name, chosen, x))
}

pub fn qc_lines(report: &QcReport) -> Vec<QcLine> {
    qc_lines_for(report, &[], 48_000.0)
}

fn qc_line(c: &qc::Check) -> QcLine {
    let st = status_word(c.status);
    let problem = matches!(c.status, Status::Warn | Status::Fail);
    let at = at_words(&c.at_secs);
    let v = c.value;
    let mut actions = Vec::new();
    if !c.at_secs.is_empty() {
        actions.push("show".to_string());
    }
    let (name, text, limit) = match c.name.as_str() {
        n if n.starts_with("final sync") => {
            let ms = v.unwrap_or(0.0).abs();
            // The limit is the sync tolerance, in the message.
            let lim = c
                .message
                .match_indices(" > ")
                .find_map(|(i, _)| {
                    let rest = &c.message[i + 3..];
                    let n: String = rest
                        .chars()
                        .take_while(|x| x.is_ascii_digit() || *x == '.')
                        .collect();
                    rest[n.len()..]
                        .starts_with(" ms")
                        .then(|| n.parse::<f64>().ok())
                        .flatten()
                })
                .unwrap_or(20.0);
            (
                "Final sync",
                if problem && ms > lim {
                    if at.is_empty() {
                        format!("Out of sync by up to {ms:.0} ms")
                    } else {
                        format!("Out of sync by up to {ms:.0} ms at {at}")
                    }
                } else if problem {
                    // Within the limit, warned for another reason (a stretch
                    // drifting past ½ frame, or matches that disagree).
                    if at.is_empty() {
                        format!(
                            "Within {ms:.1} ms, but some matches disagree with the original — listen through"
                        )
                    } else {
                        format!("Within {ms:.1} ms, but drifting at {at} — listen there")
                    }
                } else {
                    format!("In sync: within {ms:.1} ms everywhere")
                },
                Some(format!("{lim:.0} ms")),
            )
        }
        "integrity" => (
            "Integrity",
            if problem {
                let n = c.at_secs.len().max(first_int(&c.message).unwrap_or(1));
                actions.push("rerender".into());
                if at.is_empty() {
                    "The file has damaged frames or the wrong length".to_string()
                } else {
                    format!("{n} damaged frames at {at}")
                }
            } else {
                "No damaged frames".into()
            },
            None,
        ),
        "continuity" => (
            "Audio settings",
            match c.status {
                Status::Fail => {
                    actions.push("rerender".into());
                    format!(
                        "Channel layout or format changes at {} places",
                        c.at_secs.len().max(1)
                    )
                }
                Status::Warn => format!(
                    "Audio settings change at {} places — some players jump in volume",
                    c.at_secs.len().max(1)
                ),
                _ => "Same audio settings in every frame".into(),
            },
            None,
        ),
        "splice transients" => {
            let n = first_int(&c.message).unwrap_or(0);
            // The track's own start / end is no join; its fix is the start
            // / end moment in Check, never smoothing.
            let edges = c.message.matches("sting at the").count();
            let only_edges = problem && edges > 0 && c.at_secs.len() <= edges;
            if problem {
                actions.push(if only_edges { "show" } else { "smooth_join" }.into());
            }
            (
                "Joins",
                if only_edges {
                    format!(
                        "Sound at the {} where the base is silent (a sting or click of the dub) — decide in Check: silence it (0 s), the base's sound, or keep",
                        if c.message.contains("sting at the start")
                            && c.message.contains("sting at the end")
                        {
                            "start and the end"
                        } else if c.message.contains("sting at the start") {
                            "start"
                        } else {
                            "end"
                        }
                    )
                } else if problem {
                    let w = if c.at_secs.len() == 1 {
                        "Click at"
                    } else {
                        "Clicks at"
                    };
                    format!("{w} {at} — audible on some players")
                } else if n == 0 {
                    "No joins".into()
                } else {
                    format!("All {n} joins clean")
                },
                None,
            )
        }
        "transients" => (
            "Joins",
            "Joins copied whole audio frames; not checked against a model".into(),
            None,
        ),
        "join loudness" if c.message.contains(" bed ") || c.message.starts_with("no fill") => (
            // Each bed against the dub over the same span.
            "Original bed level",
            if problem {
                format!(
                    "The original bed differs from the dub's level by up to {:.1} dB at {at}",
                    v.unwrap_or(0.0)
                )
            } else {
                "Every original bed sits at the dub's level".into()
            },
            Some("2 dB".into()),
        ),
        "join loudness" => (
            "Loudness at joins",
            if problem {
                format!("Level jumps {:.1} LU at {at}", v.unwrap_or(0.0))
            } else {
                "Level matches at every join".into()
            },
            Some("2 LU".into()),
        ),
        "peak" | "true peak" => (
            "Peak",
            if c.status == Status::Fail {
                actions.push("rerender".into());
                format!("Peaks reach {:+.1} dB — clipping", v.unwrap_or(0.0))
            } else if v.is_some_and(|x| x > -0.3) {
                format!(
                    "Peaks reach {:+.1} dB (the source's own level, copied)",
                    v.unwrap_or(0.0)
                )
            } else {
                "No clipping".into()
            },
            Some("−0.3 dB".into()),
        ),
        "clip guard" => (
            "Peak",
            match number_after(&c.message, "gain ") {
                Some(g) if g < -0.05 => format!("Lowered by {:.1} dB to prevent clipping", -g),
                _ => "No clipping".into(),
            },
            None,
        ),
        "pitch" => {
            if problem {
                actions.push("review".into());
            }
            (
                "Pitch",
                if problem {
                    "Pitch differs from the original — the source may already be pitch-corrected. Listen and decide.".into()
                } else {
                    "Pitch matches the original".into()
                },
                Some("0.3 semitone".into()),
            )
        }
        "tempo" => (
            "Tempo",
            "Tempo changed in a section (pitch kept by the source) — see Review".into(),
            None,
        ),
        "duration" => {
            let ms = v.unwrap_or(0.0);
            let d = secs(ms.abs() / 1000.0);
            let word = if ms < 0.0 { "shorter" } else { "longer" };
            // The outro decision the render used.
            let end = ending(&c.message);
            let who = match end {
                Some((_, true, _)) | None => "your choice at review",
                Some((_, false, _)) => "the review's default",
            };
            if c.status == Status::Info {
                actions.push("review".into());
            }
            // Shorter than the video and not already padded: offer the
            // dub's end + silence.
            let padded = matches!(end, Some(("keep_silence" | "silence" | "fill", ..)));
            if ms < 0.0 && c.status != Status::Pass && !padded {
                actions.push("pad_silence".into());
            }
            (
                "Duration",
                match (c.status, end) {
                    (Status::Pass, Some(("keep_silence", _, x))) if x > 0.0 => format!(
                        "Ends with the dub, then {} of silence — matches the video ({who})",
                        secs(x)
                    ),
                    (Status::Pass, Some(("silence", _, x))) if x > 0.0 => format!(
                        "Ends at the last match, then {} of silence — matches the video ({who})",
                        secs(x)
                    ),
                    (Status::Pass, Some(("fill", _, x))) if x > 0.0 => format!(
                        "Ends with the original's last {}, level-matched — matches the video ({who})",
                        secs(x)
                    ),
                    (Status::Pass, _) => "Length matches the video".into(),
                    (Status::Info, Some(("cut", ..))) => {
                        format!("{d} {word}: ends at the last match ({who})")
                    }
                    (Status::Info, _) => format!("{d} {word}: ends with the dub ({who})"),
                    _ => format!("{d} {word} than the video"),
                },
                Some("1 audio frame".into()),
            )
        }
        "encode budget" => {
            let pct = number_after(&c.message, "(").unwrap_or(0.0);
            (
                "Re-encoded",
                if c.message.starts_with("retime") {
                    "Re-encoded once (the whole track)".into()
                } else if v.unwrap_or(0.0) <= 0.0 {
                    "Nothing re-encoded".into()
                } else if c.status == Status::Warn {
                    // Which piece, to open its moment.
                    match largest_piece(&c.message) {
                        Some((k, l, a)) => format!(
                            "{pct:.2} % re-encoded — mostly the {} of {} at {} (open it to decide)",
                            if k == "mute" {
                                "original bed"
                            } else {
                                k.as_str()
                            },
                            secs(l),
                            ed::short_tc(a)
                        ),
                        None => {
                            format!("{pct:.2} % re-encoded — more than usual for a same-speed fit")
                        }
                    }
                } else {
                    format!("{} ({pct:.2} %) re-encoded", secs(v.unwrap_or(0.0)))
                },
                Some("1 %".into()),
            )
        }
        other => (other, c.message.clone(), None),
    };
    QcLine {
        check: c.name.clone(),
        name: name.to_string(),
        status: st.into(),
        text,
        value: v,
        limit,
        at_secs: c.at_secs.clone(),
        actions,
        detail: c.message.clone(),
        parts: vec![],
        stretches: vec![],
        beds: vec![],
    }
}

/// The worst status of a report's lines (`pass` when empty).
pub fn worst(lines: &[QcLine]) -> &'static str {
    let rank = |s: &str| match s {
        "fail" => 3,
        "warn" => 2,
        "info" => 1,
        _ => 0,
    };
    match lines.iter().map(|l| rank(&l.status)).max().unwrap_or(0) {
        3 => "fail",
        2 => "warn",
        1 => "info",
        _ => "pass",
    }
}

/// A utp rule check finding in plain words that say what to change: the
/// validator's own message stays as the detail.
pub fn finding_plain(message: &str) -> String {
    let m = message.trim();
    let quoted = |m: &str| -> Vec<String> {
        m.split('\'')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    };
    let table: &[(&str, &str)] = &[
        (
            "no audio track",
            "The file has no audio track. Give at least one audio track a role in Track roles.",
        ),
        (
            "no Ukrainian audio track",
            "There is no Ukrainian audio track. Mark a Ukrainian dub as fitted or kept in Track roles.",
        ),
        (
            "the first audio track must be Default",
            "The first audio track must be the default one. Turn on Default for it in Track roles.",
        ),
        (
            "a DUB recorded as LINE",
            "A dub taken from a line recording, or a DTS Express track, can't come first. Move another Ukrainian track to the top.",
        ),
        (
            "Default is allowed on the first audio track only",
            "Only the first audio track may be the default. Turn off Default on the others.",
        ),
        (
            "Forced is never set on audio",
            "Audio tracks are never forced. Turn off Forced on the audio track.",
        ),
        (
            "Ukrainian tracks go DUB",
            "Ukrainian tracks go in the order dub, multi-voice, two-voice, single-voice, then commentaries. Use Auto-arrange in Track roles.",
        ),
        (
            "multichannel FLAC is forbidden",
            "Multichannel FLAC isn't allowed. Keep TrueHD or DTS-HD MA for multichannel lossless audio.",
        ),
        (
            "PCM is not allowed",
            "PCM audio isn't allowed. Use FLAC (up to 2.0) or TrueHD / DTS-HD MA.",
        ),
        (
            "TrueHD needs an AC3/E-AC3 compatibility track",
            "A TrueHD track needs an AC-3 or E-AC-3 copy of the same mix. Add a compatibility copy in Track roles.",
        ),
        (
            "at most one compatibility track per mix",
            "Each mix may have only one compatibility copy. Drop the extra copy.",
        ),
        (
            "audio track has no title",
            "An audio track has no title. The title is built from its language, type and studio in Track roles.",
        ),
        (
            "title has no bitrate",
            "The track title has no bitrate. It is filled in from the file when the track is known.",
        ),
        (
            "Ukrainian translated track without a voice-over type",
            "A Ukrainian translated track has no type. Choose dub, multi-voice, two-voice or single-voice in Track roles.",
        ),
        (
            "original tracks carry technical fields only",
            "The original-language track's title should hold only the format, channels and bitrate.",
        ),
        (
            "subtitle order:",
            "Subtitles go Ukrainian Forced, Full, SDH, commentary, then English, the original language, others. Use Auto-arrange in Track roles.",
        ),
        (
            "subtitle track has no title",
            "A subtitle track has no title. Set its kind (Forced, Full, SDH) in Track roles.",
        ),
        (
            "Default is set only on the first Ukrainian Forced subtitle track",
            "Only the first Ukrainian Forced subtitle track may be the default. Turn off Default on the others.",
        ),
        (
            "the first Ukrainian Forced subtitle track must be Default + Forced",
            "The first Ukrainian Forced subtitles must be both Default and Forced. Turn both on in Track roles.",
        ),
        (
            "Forced together with Default only",
            "Default and Forced together belong only on the first Ukrainian Forced subtitles.",
        ),
        (
            "no track statistics tags",
            "Track statistics tags are missing. They are added when the file is muxed.",
        ),
        (
            "remuxes need named chapters",
            "A remux needs named chapters. Choose chapters with names in Track roles.",
        ),
        (
            "the name has an audio field but",
            "The name names an audio format, but the best Ukrainian track is neither lossless nor Atmos. Remove the audio part of the name.",
        ),
        (
            "the best Ukrainian track is lossless/Atmos",
            "The best Ukrainian track is lossless or Atmos, so the name must carry its format and channels.",
        ),
        (
            "the MKV Title repeats across episodes",
            "The MKV title is the same on every episode. Each episode needs its own title.",
        ),
        (
            "a season is one flat folder",
            "A season goes in one folder. Put every episode file in the same folder.",
        ),
        (
            "episodes use different naming schemes",
            "Episodes are named in different ways. Use one naming scheme for the whole season.",
        ),
    ];
    for (k, v) in table {
        if m.starts_with(k) {
            return (*v).to_string();
        }
    }
    let q = quoted(m);
    if m.starts_with("the first audio track is") {
        return "The first audio track must be Ukrainian. Move a Ukrainian track to the top in Track roles.".into();
    }
    if m.ends_with("is not an allowed codec") {
        let fmt = m.trim_end_matches(" is not an allowed codec");
        return format!(
            "{fmt} isn't an allowed audio format on utp. Re-encode it or drop the track."
        );
    }
    if m.starts_with("junk attachment") {
        return format!(
            "The attachment {} isn't a font or cover. It is left out of the file.",
            q.first().cloned().unwrap_or_default()
        );
    }
    if m.starts_with("title language") && q.len() >= 2 {
        return "The title's language doesn't match the track's language. Check the language in Track roles.".into();
    }
    // The names may hold apostrophes ("Anna's…"): split on the phrase.
    if m.starts_with("file name '")
        && let Some(i) = m.rfind("' should be '")
        && m.ends_with('\'')
    {
        return format!("The file should be named {}.", &m[i + 13..m.len() - 1]);
    }
    let mut s = m.to_string();
    if let Some(c) = s.chars().next() {
        s = c.to_uppercase().collect::<String>() + &s[c.len_utf8()..];
    }
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

/// A render plan piece's reasons in words.
pub fn reason_words(reasons: &[String]) -> String {
    let mut v: Vec<&str> = reasons
        .iter()
        .map(|w| match w.as_str() {
            "fill" => "fill from original",
            "mute" => "original bed",
            "speed" => "speed change",
            "bridge" | "forced-bridge" => "smoothed join",
            "silence-edge" => "silence edge",
            "off-grid" => "edit off the frame grid",
            _ => "edit",
        })
        .collect();
    v.dedup();
    v.join(", ")
}

/// The dub's format in words: `AAC 2.0, 212 kbps`.
pub fn format_words(codec: &str, channels: u16, kbps: u32) -> String {
    let ch = match channels {
        1 => "1.0".to_string(),
        2 => "2.0".to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => format!("{n} ch"),
    };
    format!("{codec} {ch}, {kbps} kbps")
}

/// The encoder's name for people; the stand-ins carry their label.
pub fn encoder_words(name: &str) -> (String, bool) {
    match name {
        "qaac" => ("qaac".into(), false),
        "deew" => ("Dolby encoder (DEE)".into(), false),
        "eac3to" => ("eac3to".into(), false),
        "fake" | "standin" => ("Test encoder — not for release".into(), true),
        "missing_dee" => ("Dolby encoder (DEE) — not set up".into(), false),
        "missing_qaac" => ("qaac — not set up".into(), false),
        o => (o.to_string(), false),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn validator_findings_in_plain_words() {
        let p = finding_plain("the first audio track is 'jpn', not Ukrainian");
        assert!(p.contains("must be Ukrainian") && !p.contains("jpn"), "{p}");
        let p =
            finding_plain("no track statistics tags: run mkvpropedit --add-track-statistics-tags");
        assert!(!p.contains("mkvpropedit"), "{p}");
        assert_eq!(
            finding_plain("Ukrainian tracks go DUB → MVO → DVO → SVO, then commentaries"),
            "Ukrainian tracks go in the order dub, multi-voice, two-voice, single-voice, then commentaries. Use Auto-arrange in Track roles."
        );
        assert!(finding_plain("Opus is not an allowed codec").starts_with("Opus isn't"));
        assert_eq!(finding_plain("something new"), "Something new.");
        assert_eq!(
            finding_plain("file name 'Anna's.Show.mkv' should be 'Anna's.Show.S01E01.mkv'"),
            "The file should be named Anna's.Show.S01E01.mkv."
        );
    }

    use super::*;
    use qc::Check;

    #[test]
    fn confidence_words_follow_the_mapping() {
        assert_eq!(confidence_word(27.4, false), "high");
        assert_eq!(confidence_word(12.0, false), "medium");
        assert_eq!(confidence_word(7.9, false), "low");
        assert_eq!(confidence_word(40.0, true), "low");
    }

    #[test]
    fn final_sync_line_has_its_limit_parts_and_stretches() {
        use edl::{SectionLevel, Stretch, StretchKind};
        let mut sum = qc::SyncSummary {
            segments: 1,
            segment_offsets_ms: vec![9.6],
            strong_anchors: 330,
            outlier_anchors: 0,
            median_ms: 9.6,
            max_abs_ms: 34.0,
            outside_tolerance: 20,
            tolerance_ms: 12.67,
            expected_ms: None,
            regions: vec![],
            onset_regions: vec![],
            limit_ms: Some(20.0),
            frame_ms: Some(1024.0 / 48.0),
            levels: vec![],
            stretches: vec![],
        };
        sum.levels = vec![
            SectionLevel {
                start_secs: 0.0,
                end_secs: 609.0,
                level_ms: -4.8,
                anchors: 140,
            },
            SectionLevel {
                start_secs: 609.0,
                end_secs: 1420.0,
                level_ms: 9.6,
                anchors: 190,
            },
        ];
        sum.stretches = vec![Stretch {
            start_secs: 1339.0,
            end_secs: 1420.0,
            kind: StretchKind::Jump,
            offset_ms: 21.4,
            total_ms: 31.0,
            levels_ms: vec![31.0],
            anchors: 20,
            section: 1,
            to_end: true,
            fix: None,
        }];
        let mut r = QcReport::default();
        r.push(
            Check::new(
                "final sync",
                Status::Fail,
                "330 strong inlier anchors: median +9.600 ms, max |34.000| ms (tolerance 12.67 ms, 20 outside, 20 > 20 ms); 1 segment(s) at +9.6 ms; 0 outlier anchor(s)",
            )
            .value(34.0)
            .at(vec![1340.0]),
        );
        r.sync = Some(sum);
        let l = &qc_lines(&r)[0];
        assert_eq!(l.limit.as_deref(), Some("20 ms"));
        assert!(
            l.text.starts_with("Out of sync by up to 34 ms"),
            "{}",
            l.text
        );
        assert_eq!(
            l.parts,
            vec!["~10 ms everywhere: rounding to whole AAC frames (expected)"]
        );
        assert_eq!(l.stretches.len(), 1);
        assert_eq!(
            l.stretches[0]["words"],
            "22:19.0–end: 21 ms earlier than the rest of its section (one AAC frame)"
        );
        assert_eq!(
            l.stretches[0]["actions"],
            json!(["show", "rematch", "accept"])
        );
        // Kept with a reason in Check: a warning naming the reason.
        let item = edl::ReviewItem {
            id: 9,
            kind: edl::ReviewKind::SyncStep,
            message: "sync jump".into(),
            out_start: 1339 * 48_000,
            out_end: 1420 * 48_000,
            tail: false,
            options: vec![],
            default_option: "keep".into(),
            resolved: Some("keep".into()),
            reason: Some("the song is late on the disc too".into()),
        };
        let l = &qc_lines_for(&r, &[item], 48_000.0)[0];
        assert_eq!(l.status, "warn");
        assert!(
            l.text
                .ends_with("accepted: the song is late on the disc too"),
            "{}",
            l.text
        );
        assert_eq!(l.stretches[0]["review"], 9);
        // At a 40 ms limit the line names it.
        r.checks[0].message = r.checks[0].message.replace("20 > 20 ms", "0 > 40 ms");
        r.checks[0].status = Status::Warn;
        let l = &qc_lines(&r)[0];
        assert_eq!(l.limit.as_deref(), Some("40 ms"));
    }

    #[test]
    fn qc_lines_in_words_without_internals() {
        let mut r = QcReport::default();
        r.push(
            Check::new(
                "final sync",
                Status::Pass,
                "312 strong inlier anchors: median +1.655 ms, max |1.702| ms",
            )
            .value(1.702),
        );
        r.push(Check::new(
            "integrity",
            Status::Pass,
            "66720 units, 0 errors",
        ));
        r.push(
            Check::new(
                "splice transients",
                Status::Warn,
                "6 joins: 0 fail, 1 warn; worst flux excess +3.4 dB",
            )
            .at(vec![601.2]),
        );
        r.push(
            Check::new("join loudness", Status::Fail, "@1421.000 s")
                .value(4.6)
                .at(vec![1421.0]),
        );
        r.push(
            Check::new("duration", Status::Info, "output 1413.2 s; explained: keep").value(-5781.0),
        );
        r.push(
            Check::new(
                "encode budget",
                Status::Info,
                "0.277 s re-encoded of 1420.000 s (0.0195 %): 1 patch(es)",
            )
            .value(0.277),
        );
        let l = qc_lines(&r);
        assert_eq!(l[0].text, "In sync: within 1.7 ms everywhere");
        assert_eq!(l[1].text, "No damaged frames");
        assert_eq!(l[2].name, "Joins");
        assert_eq!(l[2].text, "Click at 10:01.2 — audible on some players");
        assert_eq!(l[2].actions, vec!["show", "smooth_join"]);
        assert_eq!(l[3].text, "Level jumps 4.6 LU at 23:41.0");
        assert_eq!(
            l[4].text,
            "5.78 s shorter: ends with the dub (your choice at review)"
        );
        assert_eq!(l[5].text, "0.28 s (0.02 %) re-encoded");
        assert_eq!(worst(&l), "fail");
        for x in &l {
            for bad in ["anchor", "PSR", "units", "flux"] {
                assert!(!x.text.contains(bad), "{}", x.text);
            }
        }
    }

    /// A sting at the track's start is no join to smooth; each bed is
    /// judged against the dub over the same span with a one-click level;
    /// the re-encoded warning names its piece.
    #[test]
    fn edges_beds_and_pieces_in_words() {
        let mut r = QcReport::default();
        r.push(
            Check::new(
                "splice transients",
                Status::Fail,
                "3 joins: 1 fail, 0 warn; worst flux excess +0.0 dB, lowest join SNR n/a (non-quiet joins); sting at the start (sound where the base is silent)",
            )
            .at(vec![0.0]),
        );
        r.push(
            Check::new(
                "join loudness",
                Status::Fail,
                "@1340.500–1357.900 s bed +2.9 dB, dub -3.4 dB (Δ +6.3 dB); @0.000–61.160 s bed +2.9 dB, dub +2.5 dB (Δ +0.4 dB)",
            )
            .value(6.3)
            .at(vec![1340.5]),
        );
        r.push(
            Check::new(
                "encode budget",
                Status::Warn,
                "67.700 s re-encoded of 1430.000 s (4.7300 %): 2 patch(es); largest: fill 61.16 s at 0.000 s, mute 17.40 s at 1340.500 s",
            )
            .value(67.7)
            .at(vec![0.0, 1340.5]),
        );
        let l = qc_lines(&r);
        assert!(
            l[0].text
                .starts_with("Sound at the start where the base is silent"),
            "{}",
            l[0].text
        );
        assert_eq!(l[0].actions, vec!["show", "show"]);
        assert!(!l[0].actions.contains(&"smooth_join".to_string()));
        assert_eq!(l[1].name, "Original bed level");
        assert_eq!(l[1].beds.len(), 2);
        assert_eq!(l[1].beds[0]["over"], true);
        assert_eq!(l[1].beds[0]["match_words"], "Match level (−6.3 dB)");
        assert_eq!(l[1].beds[0]["dub_db"], -3.4);
        assert_eq!(l[1].beds[1]["over"], false);
        assert_eq!(
            l[2].text,
            "4.73 % re-encoded — mostly the fill of 61.2 s at 0:00.0 (open it to decide)"
        );
        assert_eq!(l[2].actions, vec!["show"]);
    }

    /// A bed kept as a natural change is no finding (a 6.3 dB fail
    /// becomes a warning naming the reason) while its fill or mute is where
    /// it was kept; once an edit moved it the row is a finding again with
    /// the stale words.
    #[test]
    fn kept_beds_are_no_findings_until_the_piece_moves() {
        let mut r = QcReport::default();
        r.push(
            Check::new(
                "join loudness",
                Status::Fail,
                "@1340.500–1357.900 s bed +2.9 dB, dub -3.4 dB (Δ +6.3 dB); @0.000–61.160 s bed +2.9 dB, dub +2.5 dB (Δ +0.4 dB)",
            )
            .value(6.3)
            .at(vec![1340.5]),
        );
        let rate = 48_000i64;
        let (a, b) = (1340.5 * rate as f64, 1357.9 * rate as f64);
        let (a, b) = (a.round() as i64, b.round() as i64);
        let edl_with = |start: i64| {
            let mut e = edl::Edl::new(rate as u32, 1024, 2);
            e.items.push_back(edl::EdlItem::Dub {
                out_start: 0,
                dub_start: 0,
                len: start,
                speed: None,
            });
            e.items.push_back(edl::EdlItem::Fill {
                out_start: start,
                ref_start: start,
                len: b - a,
                gain: edl::Gains::unity(2),
                xfade_in_ms: 0.0,
                xfade_out_ms: 0.0,
            });
            e
        };
        let keeps = vec![project::QcKeep {
            check: "bed_level".into(),
            start: a,
            end: b,
            reason: "the ending song starts".into(),
        }];
        let here = edl_with(a);
        let cx = QcContext {
            review: &[],
            keeps: &keeps,
            edl: Some(&here),
            rate: rate as f64,
        };
        let l = &qc_lines_in(&r, &cx)[0];
        assert_eq!(l.status, "warn", "{l:?}");
        assert!(
            l.text.ends_with("— kept: the ending song starts"),
            "{}",
            l.text
        );
        assert_eq!(l.beds[0]["kept"], "the ending song starts");
        assert!(l.at_secs.is_empty(), "no moment to open");
        // An edit moved the piece by one frame: the keep no longer applies.
        let moved = edl_with(a + 1024);
        let cx = QcContext {
            edl: Some(&moved),
            ..cx
        };
        let l = &qc_lines_in(&r, &cx)[0];
        assert_eq!(l.status, "fail");
        assert!(l.beds[0].get("kept").is_none());
        assert_eq!(l.beds[0]["kept_stale"], "the ending song starts");
        assert!(
            l.beds[0]["stale_words"]
                .as_str()
                .unwrap()
                .ends_with("but the piece has moved since — decide again")
        );
        // Without keeps nothing changes.
        assert_eq!(qc_lines(&r)[0].status, "fail");
    }

    /// The Duration line names the ending the render used: kept → info with
    /// "Pad with silence"; dub + silence, fill and silence → matches the
    /// video, with their seconds.
    #[test]
    fn qc_duration_names_the_ending() {
        let line = |st, ms: f64, msg: &str| {
            let mut r = QcReport::default();
            r.push(Check::new("duration", st, msg).value(ms));
            qc_lines(&r).remove(0)
        };
        let l = line(
            Status::Info,
            -3110.0,
            "output 1; explained: review #5 resolved as 'keep'; ending: keep chosen 3.110 s",
        );
        assert_eq!(l.status, "info");
        assert_eq!(
            l.text,
            "3.11 s shorter: ends with the dub (your choice at review)"
        );
        assert!(
            l.actions.contains(&"pad_silence".to_string()),
            "{:?}",
            l.actions
        );
        let l = line(
            Status::Info,
            -3110.0,
            "output 1; explained: review #5 left at its default 'keep'; ending: keep default 3.110 s",
        );
        assert_eq!(
            l.text,
            "3.11 s shorter: ends with the dub (the review's default)"
        );
        let l = line(Status::Info, -32_500.0, "x; ending: cut chosen 32.500 s");
        assert_eq!(
            l.text,
            "32.5 s shorter: ends at the last match (your choice at review)"
        );
        let l = line(
            Status::Pass,
            0.0,
            "output 1; ending: keep_silence chosen 3.110 s",
        );
        assert_eq!(l.status, "pass");
        assert_eq!(
            l.text,
            "Ends with the dub, then 3.11 s of silence — matches the video (your choice at review)"
        );
        assert!(l.actions.is_empty());
        let l = line(Status::Pass, 0.0, "x; ending: fill chosen 32.500 s");
        assert_eq!(
            l.text,
            "Ends with the original's last 32.5 s, level-matched — matches the video (your choice at review)"
        );
        let l = line(Status::Pass, 0.0, "x; ending: silence chosen 32.500 s");
        assert!(
            l.text
                .starts_with("Ends at the last match, then 32.5 s of silence"),
            "{}",
            l.text
        );
        // Padded but still short (a warning): no pad offer.
        let l = line(
            Status::Warn,
            -900.0,
            "x; ending: keep_silence chosen 3.110 s",
        );
        assert_eq!(l.text, "0.90 s shorter than the video");
        assert!(!l.actions.contains(&"pad_silence".to_string()));
        assert_eq!(
            line(Status::Pass, 0.0, "output 1").text,
            "Length matches the video"
        );
    }

    #[test]
    fn review_templates_carry_their_numbers() {
        let item = |kind, msg: &str, tail| edl::ReviewItem {
            id: 1,
            kind,
            message: msg.into(),
            out_start: 48_000 * 600,
            out_end: 48_000 * 640,
            tail,
            options: vec![],
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        };
        let (t, v) = review_template(
            &item(
                edl::ReviewKind::Gap,
                "outro: reference runs 7.100 s past the last match (dub has 1.300 s more) [Ask]",
                true,
            ),
            48_000.0,
            None,
        );
        assert_eq!(t, "end_original_longer");
        assert_eq!(v["past_secs"], 7.1);
        assert_eq!(v["dub_more_secs"], 1.3);
        let (t, v) = review_template(
            &item(
                edl::ReviewKind::Gap,
                "Replacement between segments 0 and 1: dub 40.000 s, ref 25.000 s",
                false,
            ),
            48_000.0,
            None,
        );
        assert_eq!(t, "replacement");
        assert_eq!(
            (v["dub_secs"].as_f64(), v["ref_secs"].as_f64()),
            (Some(40.0), Some(25.0))
        );
        let (t, v) = review_template(
            &item(
                edl::ReviewKind::Gap,
                "Overlap between segments 1 and 2: cut 30.000 s of dub (repeat 5.100 s)",
                false,
            ),
            48_000.0,
            None,
        );
        assert_eq!(t, "repeat_after_ad");
        assert_eq!(v["repeat_secs"], 5.1);
        let (t, _) = review_template(
            &item(
                edl::ReviewKind::Speed,
                "segment 2 at 622.600–1180.000 s: speed 1/0.95 — pitch preserved (dub bed +0.01 st vs reference; a resample would show -0.89 st)",
                false,
            ),
            48_000.0,
            None,
        );
        assert_eq!(t, "tempo_section");
        let (t, v) = review_template(
            &item(
                edl::ReviewKind::FrameFix,
                "frame correction in part 1: drop one frame (32 ms) at 461.300 s; part drift 44 ms, worst 19 ms, without it 28 ms, quiet 0.9 s",
                false,
            ),
            48_000.0,
            None,
        );
        assert_eq!(t, "frame_fix");
        assert_eq!(v["at_secs"], 461.3);
        assert_eq!(v["worst_ms"], 19.0);
        assert_eq!(v["without_ms"], 28.0);
        assert_eq!(v["drop"], true);
        assert_eq!(v["quiet_secs"], 0.9);
    }
}
