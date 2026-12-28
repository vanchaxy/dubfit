//! The Analyze, Review, Render + QC and Mux screens on the [`Api`]: one
//! summary per fitted and synced track, one review list with each option's
//! cost, the render plan and checks per fit in words, the final-output
//! preview, and the per-join bridge request. Structured facts: the screens
//! and Claude compose their sentences from them.

use std::path::Path;

use edl::{Edl, Mode, ReviewKind};
use jobs::{JobRecord, JobState};
use project::{Op, ProjectState, StreamKind, Treatment};
use render::RenderSettings;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller, mux_plan_for, plan_of_session};
use crate::editor::{self as ed, Region};
use crate::pipeline::{Session, sidecar};
use crate::roles::track_name;
use crate::steps::{self as sp, QcLine};
use crate::types::{EpReq, MuxReq, NamingPreviewReq};

/// What the render planner needs for a cost (same-fps fits only).
struct Coster {
    units: i64,
    settings: RenderSettings,
}

impl Coster {
    fn of(s: &Session) -> Option<Coster> {
        if s.is_retime() {
            return None;
        }
        let d = s.dub_stream().ok()?;
        Some(Coster {
            units: d.index.units.len() as i64,
            settings: s.render_settings(d.index.codec, &s.saved_force_bridges()),
        })
    }
    fn plan(&self, edl: &Edl) -> Option<render::Plan> {
        render::plan(edl, self.units, &self.settings, 0.0).ok()
    }
    fn secs(&self, edl: &Edl) -> Option<f64> {
        self.plan(edl).map(|p| p.budget.reencoded_secs)
    }
}

/// Jobs of a kind still running for a track (labels name the track id).
fn running_for<'a>(jobs: &'a [JobRecord], kinds: &[&str], track: &str) -> Option<&'a JobRecord> {
    jobs.iter().find(|j| {
        matches!(j.state, JobState::Queued | JobState::Running)
            && kinds.contains(&j.kind.as_str())
            && (j.label.split_whitespace().any(|w| w == track) || !j.label.contains(':'))
    })
}

fn failed_for<'a>(jobs: &'a [JobRecord], kinds: &[&str], track: &str) -> Option<&'a JobRecord> {
    jobs.iter()
        .filter(|j| {
            kinds.contains(&j.kind.as_str()) && j.label.split_whitespace().any(|w| w == track)
        })
        .max_by_key(|j| j.id)
        .filter(|j| j.state == JobState::Failed)
}

/// A failed analysis in words (ScreenStates "4 Analyze · error").
fn analysis_error_words(err: &str, reference: &str) -> String {
    let e = err.to_lowercase();
    if e.contains("no match") || e.contains("no segment") || e.contains("no anchors") {
        format!(
            "Couldn't find matching content between this dub and the {reference}. Is it the same episode?"
        )
    } else if e.contains("ffmpeg") && (e.contains("not found") || e.contains("missing")) {
        "Analysis needs ffmpeg — set it up in Settings → Tools.".into()
    } else if e.contains("cancel") {
        "Analysis was cancelled.".into()
    } else {
        "The analysis stopped with an error. Details has the message.".into()
    }
}

/// A failed render in words: the sentence that says what is missing (a
/// tool's refusal, ending "(Settings → Tools)."), else a plain line.
pub(crate) fn render_error_words(err: &str) -> String {
    if let Some(l) = err.lines().find(|l| l.contains("Settings → Tools")) {
        return l[l.find("The ").unwrap_or(0)..].trim().to_string();
    }
    if let Some(h) = tools::deew::explain_failure(err) {
        return h;
    }
    if err.to_lowercase().contains("cancel") {
        return "The render was cancelled.".into();
    }
    "The render stopped with an error. Details has the message.".into()
}

/// The fitted tracks of the output without a render (`Session::rendered_for`
/// fails): the one test of "rendered" for the Render step, the workflow
/// status and Mux.
pub(crate) fn unrendered_fits(s: &Session) -> Vec<String> {
    s.project
        .state()
        .layout
        .iter()
        .filter(|t| t.treatment == Treatment::Fit)
        .map(|t| t.track.clone())
        .filter(|t| s.rendered_for(t).is_err())
        .collect()
}

/// The reference's name as the screens say it ("Japanese audio (base)").
fn ref_words(st: &ProjectState, t: &str) -> String {
    let n = track_name(st, t);
    match project::split_track_id(t) {
        Some((sid, _)) if st.base == Some(sid) => format!("{n} (base)"),
        _ => n,
    }
}

/// `25/23.976` → `25 → 23.976 fps`.
fn fps_words(ratio: &str) -> Option<String> {
    let (a, b) = ratio.split_once('/')?;
    let ok = |x: &str| x.trim().parse::<f64>().is_ok_and(|v| v > 10.0);
    (ok(a) && ok(b)).then(|| format!("{} → {} fps", a.trim(), b.trim()))
}

fn dedup_by_key(regions: Vec<Region>) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    for r in regions {
        match out.iter_mut().find(|x| x.key == r.key && x.fit == r.fit) {
            Some(x) => {
                x.start = x.start.min(r.start);
                x.end = x.end.max(r.end);
            }
            None => out.push(r),
        }
    }
    out
}

/// One `join_smooth` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct JoinSmoothReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Output second of the join (QC line or editor join), ±0.1 s.
    pub at: f64,
    /// Only report the cost; change nothing.
    #[serde(default)]
    pub preview: bool,
}

/// One `qc_keep` request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct QcKeepReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// The check: `bed_level` (Original bed level; the default).
    #[serde(default)]
    pub check: Option<String>,
    /// The fill's or mute's output range in seconds, as the QC row gives
    /// it (±2 ms).
    pub start: f64,
    pub end: f64,
    /// Why it is kept (required to keep).
    #[serde(default)]
    pub reason: Option<String>,
    /// Take a stored keep back.
    #[serde(default)]
    pub remove: bool,
}

impl Api {
    /// Keeps a bed-level finding on purpose with its reason, stored
    /// with its fill or mute (one history node), or takes it back.
    pub fn qc_keep(&self, c: &Caller, r: &QcKeepReq) -> ApiResult<Value> {
        let check = r.check.as_deref().unwrap_or("bed_level");
        if check != "bed_level" {
            return Err(ApiError::Invalid(format!(
                "check '{check}': only bed_level can be kept"
            )));
        }
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let edl = s.edl()?.clone();
        let rate = edl.rate.max(1) as f64;
        let near = |x: i64, t: f64| (x as f64 / rate - t).abs() <= 0.002;
        let st = s.project.state().clone();
        let (start, end, reason) = if r.remove {
            let k = st.fits[&fit]
                .qc_keeps
                .iter()
                .find(|k| k.check == check && near(k.start, r.start) && near(k.end, r.end))
                .ok_or_else(|| {
                    ApiError::Invalid(format!(
                        "nothing kept at {}–{}",
                        ed::short_tc(r.start),
                        ed::short_tc(r.end)
                    ))
                })?;
            (k.start, k.end, k.reason.clone())
        } else {
            let why = r
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .ok_or_else(|| ApiError::Invalid("a reason is needed to keep it".into()))?;
            let it = edl
                .items
                .iter()
                .find(|it| {
                    matches!(it, edl::EdlItem::Fill { .. } | edl::EdlItem::Mute { .. })
                        && near(it.out_start(), r.start)
                        && near(it.out_end(), r.end)
                })
                .ok_or_else(|| {
                    ApiError::Invalid(format!(
                        "no fill or mute at {}–{} in the edit list now (render again to see where it is)",
                        ed::short_tc(r.start),
                        ed::short_tc(r.end)
                    ))
                })?;
            (it.out_start(), it.out_end(), why.to_string())
        };
        let name = track_name(&st, &fit);
        let at = ed::short_tc(start as f64 / rate);
        let label = if r.remove {
            format!("Natural change at {at} taken back — {name}")
        } else {
            format!("Kept as a natural change at {at} — {name}")
        };
        let head = s.apply_labeled(
            Op::SetQcKeep {
                track: fit.clone(),
                keep: project::QcKeep {
                    check: check.into(),
                    start,
                    end,
                    reason: reason.clone(),
                },
                remove: r.remove,
            },
            project::Actor::User,
            &label,
        )?;
        self.emit_head(head);
        Ok(json!({
            "label": label, "track": fit, "check": check, "removed": r.remove,
            "start_secs": start as f64 / rate, "end_secs": end as f64 / rate, "reason": reason,
        }))
    }

    /// One summary per fitted audio track and per synced subtitle track:
    /// state, matched sections with offsets and confidence, speed, edits,
    /// ads, re-encoded amount, things to check (the facts of the result
    /// sentence).
    pub fn analysis_summary(&self, r: &EpReq) -> ApiResult<Value> {
        let path = self.ep_path(&r.ep)?;
        let s0 = Session::open(&path)?;
        let st = s0.project.state().clone();
        drop(s0);
        let jobs = self.jobs_list().unwrap_or_default();
        let mut tracks = Vec::new();
        for fit in st.active_fit_ids() {
            if r.track.as_ref().is_some_and(|t| t != &fit) {
                continue;
            }
            tracks.push(self.fit_summary(&path, &st, &fit, &jobs)?);
        }
        for t in st
            .layout
            .iter()
            .filter(|t| t.treatment == Treatment::SubSync)
        {
            if r.track.as_ref().is_some_and(|x| x != &t.track) {
                continue;
            }
            tracks.push(sub_summary(&st, &t.track, &jobs));
        }
        let ads_ran = st.fits.values().any(|f| f.ads.is_some());
        Ok(json!({
            "tracks": tracks,
            "ads_detection": { "ran": ads_ran },
            "analyzed": tracks.iter().filter(|t| t["state"] == "analyzed").count(),
            "total": tracks.len(),
        }))
    }

    fn fit_summary(
        &self,
        path: &Path,
        st: &ProjectState,
        fit: &str,
        jobs: &[JobRecord],
    ) -> ApiResult<Value> {
        let f = &st.fits[fit];
        let name = track_name(st, fit);
        let reference = ref_words(st, &f.reference);
        let file = st
            .pool_stream(fit)
            .map(|(s, _)| s.file_name())
            .unwrap_or_default();
        let mut v = json!({
            "track": fit, "kind": "audio", "name": name, "reference": reference,
            "reference_track": f.reference, "file": file,
        });
        if let Some(j) = running_for(jobs, &["analyze", "ads", "edl", "speech", "predict"], fit) {
            v["state"] = json!("running");
            v["job"] =
                json!({ "id": j.id, "kind": j.kind, "progress": j.progress, "stage": j.message });
        }
        let Some(edl) = f.edl.as_ref().filter(|_| f.analysis.is_some()) else {
            v["stages"] = json!(crate::syncstages::fit_stages(
                fit,
                jobs,
                &crate::syncstages::FitFacts::default()
            ));
            if v.get("state").is_none() {
                match failed_for(jobs, &["analyze"], fit) {
                    Some(j) => {
                        v["state"] = json!("failed");
                        v["error"] = json!(analysis_error_words(
                            j.error.as_deref().unwrap_or(""),
                            &reference
                        ));
                        v["error_detail"] = json!(j.error);
                    }
                    None => v["state"] = json!("not_analyzed"),
                }
            }
            return Ok(v);
        };
        if v.get("state").is_none() {
            v["state"] = json!("analyzed");
        }
        let mut s = Session::open(path)?;
        s.select_fit(Some(fit))?;
        let rate = edl.rate as f64;
        // Matched sections and confidence from the match map.
        let open_boundary = f
            .review
            .iter()
            .any(|x| x.kind == ReviewKind::Boundary && x.resolved.is_none());
        if let Ok(m) = s.matchmap() {
            let secs: Vec<Value> = m
                .segments
                .iter()
                .map(|g| {
                    let tempo = g
                        .pitch
                        .as_ref()
                        .is_some_and(|p| p.class.label() == "tempo_changed");
                    json!({
                        "start_secs": g.ref_start, "end_secs": g.ref_end,
                        "offset_secs": g.offset, "speed": g.speed,
                        "ratio": g.ratio.as_ref().map(|x| x.label()),
                        "tempo": tempo,
                        "pitch": g.pitch.as_ref().map(|p| p.class.label()),
                        "confidence": sp::confidence_word(g.median_psr, g.start.needs_review || g.end.needs_review),
                        "median_psr": g.median_psr,
                    })
                })
                .collect();
            let min_psr = m
                .segments
                .iter()
                .map(|g| g.median_psr)
                .fold(f64::INFINITY, f64::min);
            let min_psr = if min_psr.is_finite() { min_psr } else { 0.0 };
            v["sections"] = json!(secs);
            v["confidence"] = json!({
                "word": sp::confidence_word(min_psr, open_boundary),
                "min_psr": min_psr, "open_boundary": open_boundary,
            });
            let kind = match m.speed.kind {
                sync::SpeedKind::Same => "same",
                sync::SpeedKind::Variable => "variable",
                _ => "constant",
            };
            let fps = m.speed.ratio_name.as_deref().and_then(fps_words);
            let tempo_secs = m
                .segments
                .iter()
                .filter(|g| g.ratio.as_ref().is_some_and(|x| !x.is_one()))
                .count();
            v["speed"] = json!({
                "kind": kind,
                "ratio": m.speed.ratio_name, "fps": fps,
                "measured": kind == "constant" && m.speed.ratio_name.is_none(),
                "applied": m.speed.applied,
                "changed_sections": tempo_secs,
                "ratios": m.segments.iter().filter_map(|g| g.ratio.as_ref().filter(|x| !x.is_one()).map(|x| x.label())).fold(Vec::<String>::new(), |mut a, x| { if !a.contains(&x) { a.push(x) } a }),
                "tempo": m.segments.iter().any(|g| g.pitch.as_ref().is_some_and(|p| p.class.label() == "tempo_changed")),
                "rows": crate::pipeline::speed_segments(&m),
            });
        }
        // Edits from the decision regions (rejected ones are not in it).
        let regions = sp::fit_decisions(st, fit);
        let out_end = edl.secs(edl.out_len());
        let (mut cuts, mut fills, mut mutes, mut silences, mut speed) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for x in regions
            .iter()
            .filter(|x| x.state.as_deref() != Some(ed::REJECTED) && !x.id.ends_with(":ghost"))
        {
            let len = x.end - x.start;
            let cat = x.detail["ad"]["category"].as_str().map(str::to_string);
            match x.kind.as_str() {
                "cut" => cuts.push(json!({
                    "at_secs": x.detail["at_secs"].as_f64().unwrap_or(x.start),
                    "secs": x.detail["length_secs"].as_f64().unwrap_or(len),
                    "category": cat, "state": x.state,
                })),
                "fill" => {
                    let place = if x.start < 0.05 {
                        "intro"
                    } else if (out_end - x.end).abs() < 0.05 {
                        "tail"
                    } else {
                        "inside"
                    };
                    fills.push(json!({
                        "at_secs": x.start, "secs": len, "place": place, "state": x.state,
                        "gain_db": x.detail["gain_db"][0],
                    }));
                }
                "mute" => mutes.push(json!({
                    "at_secs": x.start, "secs": len, "category": cat, "state": x.state,
                })),
                "silence" => silences.push(json!({
                    "at_secs": x.start, "secs": len, "state": x.state,
                })),
                "speed" => speed.push(json!({
                    "start_secs": x.detail["out_start_secs"], "end_secs": x.detail["out_end_secs"],
                    "ratio": x.detail["ratio"], "tempo": x.detail["tempo"], "state": x.state,
                })),
                _ => {}
            }
        }
        let mut edits = json!({
            "cuts": cuts, "fills": fills, "mutes": mutes, "silences": silences, "speed": speed,
        });
        // The end: an outro review item, or the output simply ends.
        if let Some(o) = f.review.iter().find(|x| x.tail) {
            let (_, nums) = sp::review_template(o, rate, None);
            let end = match o.resolved.as_deref() {
                None => "open",
                Some("keep") => "kept",
                Some("keep_silence") => "kept_silence",
                Some("fill") => "filled",
                Some("silence") => "silence",
                Some(_) => "cut",
            };
            edits["end"] = json!({ "kind": end, "past_secs": nums["past_secs"], "dub_more_secs": nums["dub_more_secs"] });
        }
        v["edits"] = edits;
        // Ads and promos.
        if let Some(a) = &f.ads {
            v["ads"] =
                json!(a.candidates.iter().filter(|c| c.category != "none").map(|c| json!({
                "category": ed::category_words(&c.category), "at_secs": c.out_start,
                "secs": (c.out_end - c.out_start).max(c.dub_end - c.dub_start),
                "placement": c.placement, "action": c.action, "text": c.text, "by": c.by,
            })).collect::<Vec<_>>());
        }
        // Re-encoded so far.
        v["reencoded"] = if edl.mode != Mode::SameFps || s.is_retime() {
            json!({ "whole_track": true })
        } else {
            match Coster::of(&s).and_then(|c| c.plan(edl)) {
                Some(p) => {
                    let pieces = p
                        .units
                        .iter()
                        .filter(|u| matches!(u, render::Unit::Patch { .. }))
                        .count();
                    json!({ "whole_track": false, "secs": p.budget.reencoded_secs, "percent": p.budget.percent, "pieces": pieces })
                }
                None => json!({ "whole_track": false, "secs": null }),
            }
        };
        // The predicted final sync, judged with the project's tolerance
        // now.
        let tol = st.settings.sync_tolerance();
        let pred = f.analysis.as_ref().and_then(|a| a.predicted.as_ref());
        let mut pred_facts = None;
        if let Some(p) = pred {
            let (pv, stale) = crate::predict::summary_json(p, edl, tol);
            let over = p.over(tol).count();
            pred_facts = Some((p.words(tol).replacen(" in ", " · ", 1), over > 0, stale));
            v["predicted"] = pv;
        }
        // Per-dub stages for the Sync screen.
        let facts = crate::syncstages::FitFacts {
            predicted: pred_facts,
            analysed: true,
            sections: v["sections"].as_array().map_or(0, Vec::len),
            edits: Some(v["edits"].clone()),
            ads_found: f
                .ads
                .as_ref()
                .map(|a| a.candidates.iter().filter(|c| c.category != "none").count()),
            ends: f
                .analysis
                .as_ref()
                .and_then(|a| a.ends.as_ref())
                .map(Vec::len),
        };
        v["stages"] = json!(crate::syncstages::fit_stages(fit, jobs, &facts));
        v["ends"] = json!(f.analysis.as_ref().and_then(|a| a.ends.clone()));
        let (sug, needs) = sp::open_decisions(st, fit);
        v["to_check"] = json!(sug + needs);
        v["open"] = json!({ "suggestions": sug, "needs": needs });
        v["duration_secs"] = json!(out_end);
        Ok(v)
    }

    /// "Keep it in one dub…": the item decides apart from its moment, saved
    /// in the project (one history node); `apart: false` groups it again.
    pub fn moment_apart(&self, c: &Caller, r: &crate::types::MomentApartReq) -> ApiResult<Value> {
        let path = self.ep_path(&r.ep)?;
        let mut s = Session::open(&path)?;
        s.actor = c.actor;
        s.batch = c.batch.clone();
        if !s.project.state().fits.contains_key(&r.track) {
            return Err(ApiError::Invalid(format!(
                "{} is not a fitted track",
                r.track
            )));
        }
        let item = format!("{}|{}", r.track, r.key);
        if s.project.state().apart.contains(&item) == r.apart {
            return Ok(json!({ "apart": s.project.state().apart, "changed": false }));
        }
        let label = format!(
            "{} {}",
            track_name(s.project.state(), &r.track),
            if r.apart {
                "decides apart from its moment"
            } else {
                "back in its moment"
            }
        );
        let head = s.apply_labeled(
            Op::SetApart {
                item,
                apart: r.apart,
            },
            project::Actor::User,
            &label,
        )?;
        self.emit_head(head);
        Ok(json!({ "apart": s.project.state().apart, "changed": true, "label": label }))
    }

    /// The guided review list: every decision of every fit (review items,
    /// cuts, fills, mutes, silences, speed sections) with its template
    /// kind, numbers, state and options (recommended first, each with its
    /// re-encode cost), then subtitle regions and QC problems of the last
    /// render (listed, not counted as decisions).
    pub fn review_items(&self, r: &EpReq) -> ApiResult<Value> {
        let path = self.ep_path(&r.ep)?;
        let s0 = Session::open(&path)?;
        let st = s0.project.state().clone();
        drop(s0);
        let marks = self.corpus_marks(&path);
        let mut items: Vec<Value> = Vec::new();
        for fit in st.active_fit_ids() {
            if r.track.as_ref().is_some_and(|t| t != &fit) {
                continue;
            }
            let f = &st.fits[&fit];
            let Some(edl) = f.edl.as_ref() else { continue };
            let mut s = Session::open(&path)?;
            s.select_fit(Some(&fit))?;
            let coster = Coster::of(&s);
            let whole = coster.is_none();
            let rate = edl.rate as f64;
            let name = track_name(&st, &fit);
            let cur = coster.as_ref().and_then(|c| c.secs(edl));
            let cost_of = |next: &ProjectState| -> Option<f64> {
                let e = next.fits.get(&fit)?.edl.as_ref()?;
                coster.as_ref()?.secs(e)
            };
            for x in dedup_by_key(sp::fit_decisions(&st, &fit)) {
                let key = x.key.clone().unwrap_or_default();
                let mut it = json!({
                    "key": key, "track": fit, "track_name": name, "state": x.state,
                    "start_secs": x.start, "end_secs": x.end, "region": x.id, "kind": x.kind,
                    "whole_track": whole,
                });
                let ad = x.detail.get("ad").filter(|a| a.is_object()).cloned();
                if let Some(a) = &ad {
                    it["transcript"] = a["text"].clone();
                    it["claude"] = json!(a["by"] == "claude");
                    if let Some(m) = a["id"]
                        .as_u64()
                        .and_then(|id| marks.get(&format!("{fit}#{id}")))
                    {
                        it["corpus"] = json!(m);
                        it["corpus"]["key"] = json!(format!("{fit}#{}", a["id"]));
                    }
                }
                let mut options = Vec::new();
                if let Some(id) = x.review {
                    let Some(item) = f.review.iter().find(|i| i.id == id) else {
                        continue;
                    };
                    let cand = f
                        .ads
                        .as_ref()
                        .and_then(|a| a.candidates.iter().find(|c| c.review_item == Some(id)));
                    let (t, nums) = sp::review_template(item, rate, cand);
                    it["template"] = json!(t);
                    it["numbers"] = nums;
                    it["start_secs"] = json!(item.out_start as f64 / rate);
                    it["end_secs"] = json!(item.out_end as f64 / rate);
                    if let Some(c) = cand {
                        it["transcript"] = json!(c.text);
                        it["claude"] = json!(c.by == "claude");
                        // Where the verdict came from, and the keyword
                        // verdict next to an LLM's.
                        it["verdict"] = json!({
                            "by": c.by, "category": c.category, "confidence": c.confidence,
                            "reason": c.reason, "classifier": c.classifier, "alt": c.alt,
                        });
                        if let Some(m) = marks.get(&format!("{fit}#{}", c.id)) {
                            it["corpus"] = json!(m);
                            it["corpus"]["key"] = json!(format!("{fit}#{}", c.id));
                        }
                    }
                    // A sync step recommends its jump fix; the edit list
                    // keeps the stretch until it is chosen.
                    let rec = if item.kind == ReviewKind::SyncStep && item.option("shift").is_some()
                    {
                        "shift"
                    } else {
                        item.default_option.as_str()
                    };
                    let mut opts: Vec<&edl::ReviewOption> = item.options.iter().collect();
                    opts.sort_by_key(|o| o.name != rec);
                    for o in opts {
                        let next = Op::ResolveReview {
                            item: id,
                            option: o.name.clone(),
                            track: Some(fit.clone()),
                        }
                        .apply(&st)
                        .ok();
                        options.push(json!({
                            "name": o.name,
                            "recommended": o.name == rec,
                            "chosen": item.resolved.as_deref() == Some(o.name.as_str()),
                            "possible": next.is_some(),
                            "reencoded_secs": next.as_ref().and_then(cost_of),
                            "detail": o.description,
                        }));
                    }
                } else {
                    let t = match x.kind.as_str() {
                        "cut" if ad.is_some() => "ad_cut",
                        // A cut made by hand, not found.
                        "cut" if x.detail["origin"] == "yours" => "your_cut",
                        "cut" => "cut",
                        "fill" => "fill",
                        "mute" => "promo_replaced",
                        "silence" => "silence",
                        "speed" => "speed_section",
                        o => o,
                    };
                    it["template"] = json!(t);
                    let mut nums = json!({
                        "at_secs": x.detail["at_secs"].as_f64().unwrap_or(x.start),
                        "secs": x.detail["length_secs"].as_f64().unwrap_or(x.end - x.start),
                        "gain_db": x.detail["gain_db"][0],
                        "ratio": x.detail["ratio"], "tempo": x.detail["tempo"],
                    });
                    if let Some(a) = &ad {
                        nums["category"] = a["category"].clone();
                    }
                    if x.kind == "speed" {
                        nums["at_secs"] = x.detail["out_start_secs"].clone();
                        nums["end_secs"] = x.detail["out_end_secs"].clone();
                    }
                    // An act-break pause.
                    if x.detail["pause"] == json!(true) {
                        nums["pause"] = json!(true);
                        nums["black_secs"] = x.detail["black_secs"].clone();
                    }
                    it["numbers"] = nums;
                    let rejected = ed::reject_ops(edl, &key).ok().and_then(|ops| {
                        Op::Batch {
                            ops: ops
                                .into_iter()
                                .map(|edit| Op::Edit {
                                    edit,
                                    track: Some(fit.clone()),
                                })
                                .collect(),
                        }
                        .apply(&st)
                        .ok()
                    });
                    let state = x.state.as_deref().unwrap_or("");
                    options.push(json!({
                        "name": "confirm", "recommended": true,
                        "chosen": state == ed::CONFIRMED || state == ed::CHANGED,
                        "possible": true, "reencoded_secs": cur,
                    }));
                    options.push(json!({
                        "name": "reject", "recommended": false,
                        "chosen": state == ed::REJECTED,
                        "possible": rejected.is_some() || state == ed::REJECTED,
                        "reencoded_secs": rejected.as_ref().and_then(cost_of),
                    }));
                }
                // Costs relative to the cheapest option.
                let min = options
                    .iter()
                    .filter_map(|o| o["reencoded_secs"].as_f64())
                    .fold(f64::INFINITY, f64::min);
                for o in &mut options {
                    if let Some(c) = o["reencoded_secs"].as_f64() {
                        o["delta_secs"] = json!(c - min);
                    }
                }
                it["options"] = json!(options);
                it["counts"] = json!(true);
                items.push(it);
            }
            // QC problems of the last render (joins): listed with their
            // action; not decisions.
            if let Ok(out) = s.rendered()
                && let Ok(b) = std::fs::read(sidecar(&out.output, "qc.json"))
                && let Ok(q) = serde_json::from_slice::<qc::QcReport>(&b)
            {
                let review: Vec<edl::ReviewItem> = f.review.iter().cloned().collect();
                for l in sp::qc_lines_in(&q, &sp::QcContext::of(&review, Some(f)))
                    .into_iter()
                    .filter(|l| l.status == "warn" || l.status == "fail")
                {
                    for t in l.at_secs.iter().take(8) {
                        items.push(json!({
                            "key": format!("qc:{}:{t:.3}", l.check), "track": fit, "track_name": name,
                            "state": "check", "start_secs": t, "end_secs": t, "kind": "qc",
                            "template": "qc_problem", "counts": false,
                            "numbers": { "at_secs": t, "check": l.name, "text": l.text, "status": l.status },
                            "options": if l.actions.iter().any(|a| a == "smooth_join") {
                                json!([{ "name": "smooth_join", "recommended": true, "possible": true }, { "name": "ignore", "recommended": false, "possible": true }])
                            } else {
                                json!([{ "name": "ignore", "recommended": false, "possible": true }])
                            },
                        }));
                    }
                }
            }
        }
        // Unsure subtitle regions.
        for t in st.layout.iter().filter(|t| t.kind == StreamKind::Subtitles) {
            let Some(res) = st.sub_syncs.get(&t.track).and_then(|x| x.result.as_ref()) else {
                continue;
            };
            let decided = st.sub_syncs.get(&t.track).map(|x| &x.decisions);
            for (k, rv) in res.review.iter().enumerate() {
                let key = format!("subs:{}:{k}", t.track);
                let state = decided
                    .and_then(|d| d.get(&key).cloned())
                    .unwrap_or_else(|| ed::SUGGESTED.into());
                items.push(json!({
                    "key": key, "track": t.track,
                    "track_name": track_name(&st, &t.track), "state": state,
                    "start_secs": rv.start_secs, "end_secs": rv.end_secs, "kind": "subs_low",
                    "template": "subtitle_region", "counts": false,
                    "numbers": { "at_secs": rv.start_secs, "end_secs": rv.end_secs, "confidence": res.confidence_after },
                    "options": [
                        { "name": "keep", "recommended": true, "possible": true },
                        { "name": "adjust", "recommended": false, "possible": true },
                        { "name": "other_method", "recommended": false, "possible": true },
                    ],
                }));
            }
        }
        // Subtitle ad findings, image subtitle notes and tracks not scanned
        // yet.
        if r.track.is_none() {
            let ss = Session::open(&path)?;
            for t in ss.release_subtitle_tracks() {
                let name = track_name(&st, &t.track);
                if t.image {
                    items.push(json!({
                        "key": format!("subimg:{}", t.track), "track": t.track, "track_name": name,
                        "state": "check", "start_secs": 0.0, "end_secs": 0.0, "kind": "subs_image",
                        "template": "subtitle_image", "counts": false, "numbers": { "codec": t.codec },
                        "options": [],
                    }));
                    continue;
                }
                let sa = st.sub_ads.get(&t.track);
                let stale =
                    sa.is_none_or(|sa| ss.sub_events(&t.track).is_ok_and(|x| x.3 != sa.scan.hash));
                if stale {
                    items.push(json!({
                        "key": format!("subscan:{}", t.track), "track": t.track, "track_name": name,
                        "state": "check", "start_secs": 0.0, "end_secs": 0.0, "kind": "subs_unscanned",
                        "template": "subtitle_unscanned", "counts": false,
                        "numbers": { "scanned": sa.is_some() },
                        "options": [{ "name": "scan", "recommended": true, "possible": true }],
                    }));
                }
                let Some(sa) = sa else { continue };
                for f in &sa.scan.findings {
                    let mut it = super::subads::finding_json(&ss, &t.track, sa, f);
                    let d = sa.decisions.get(&f.key).map(|d| d.action.clone());
                    let opts: Vec<Value> = f
                        .options
                        .iter()
                        .map(|o| {
                            json!({
                                "name": o, "recommended": *o == f.suggested,
                                "chosen": d.as_deref() == Some(o.as_str()), "possible": true,
                            })
                        })
                        .collect();
                    let mut v = json!({
                        "key": format!("subads:{}", f.key), "track": t.track, "track_name": name,
                        "state": sa.state(f), "start_secs": it["start_secs"], "end_secs": it["end_secs"],
                        "kind": "sub_ad", "template": "subtitle_ad", "counts": true,
                        "region": format!("subads:{}:{}", t.track, f.key),
                        "transcript": f.text, "claude": d.is_some() && sa.decisions[&f.key].by == "claude",
                        "options": opts,
                    });
                    if let Some(m) = marks.get(&format!("sub:{}#{}", t.track, f.id)) {
                        v["corpus"] = json!(m);
                        v["corpus"]["key"] = json!(format!("sub:{}#{}", t.track, f.id));
                    }
                    if f.by.starts_with("llm:") || f.alt.is_some() {
                        v["verdict"] = json!({
                            "by": f.by, "category": f.category, "confidence": f.confidence,
                            "reason": f.reason, "classifier": f.by, "alt": f.alt,
                        });
                    }
                    it["at_secs"] = it["start_secs"].clone();
                    v["numbers"] = it;
                    items.push(v);
                }
            }
        }
        // Group by track, then by time; badges in time order over the
        // open decisions (as on the timeline).
        let order: Vec<String> = st.layout.iter().map(|t| t.track.clone()).collect();
        let pos = |v: &Value| {
            order
                .iter()
                .position(|t| v["track"].as_str() == Some(t))
                .unwrap_or(usize::MAX)
        };
        items.sort_by(|a, b| {
            pos(a).cmp(&pos(b)).then(
                a["start_secs"]
                    .as_f64()
                    .partial_cmp(&b["start_secs"].as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        });
        let open = |v: &Value| {
            v["counts"] == true && matches!(v["state"].as_str(), Some(ed::SUGGESTED | ed::NEEDS))
        };
        let mut idx: Vec<usize> = (0..items.len()).filter(|&i| open(&items[i])).collect();
        idx.sort_by(|&a, &b| {
            items[a]["start_secs"]
                .as_f64()
                .partial_cmp(&items[b]["start_secs"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (n, &i) in idx.iter().enumerate() {
            items[i]["badge"] = json!(n + 1);
        }
        let count = |f: &dyn Fn(&Value) -> bool| items.iter().filter(|v| f(v)).count();
        let counts = json!({
            "to_check": count(&|v| open(v)),
            "suggestions": count(&|v| v["counts"] == true && v["state"] == ed::SUGGESTED),
            "needs": count(&|v| v["counts"] == true && v["state"] == ed::NEEDS),
            "confirmed": count(&|v| v["counts"] == true && matches!(v["state"].as_str(), Some(ed::CONFIRMED | ed::CHANGED))),
            "rejected": count(&|v| v["counts"] == true && v["state"] == ed::REJECTED),
            "notes": count(&|v| v["counts"] == false),
            "all": items.len(),
        });
        // The in-app LLM classifier's last run per track.
        let classifier: Vec<Value> = st
            .active_fit_ids()
            .into_iter()
            .filter(|f| r.track.as_ref().is_none_or(|t| t == f))
            .filter_map(|f| {
                let run = st.fits.get(&f)?.ads.as_ref()?.classifier.clone()?;
                let mut v = json!(run);
                v["track"] = json!(f);
                v["track_name"] = json!(track_name(&st, &f));
                Some(v)
            })
            .collect();
        Ok(json!({
            "items": items,
            "counts": counts,
            "ad_classifier": classifier,
            "apart": st.apart,
        }))
    }

    /// Per fitted track: the render plan in words (what is copied, what is
    /// re-encoded and why, the encoder), what blocks it, its decisions, the
    /// last render with its checks in words and the description line.
    pub fn render_overview(&self, r: &EpReq) -> ApiResult<Value> {
        let path = self.ep_path(&r.ep)?;
        let s0 = Session::open(&path)?;
        let st = s0.project.state().clone();
        drop(s0);
        let jobs = self.jobs_list().unwrap_or_default();
        let mut fits = Vec::new();
        for fit in st.active_fit_ids() {
            if r.track.as_ref().is_some_and(|t| t != &fit) {
                continue;
            }
            fits.push(self.fit_render(&path, &st, &fit, &jobs, &r.ep));
        }
        let qc_fail: Vec<&Value> = fits
            .iter()
            .filter(|f| f["qc"]["overall"] == "fail")
            .collect();
        // The Subtitles section: what the mux writes per track.
        let subtitles = if r.track.is_none() {
            Session::open(&path)
                .map(|s| s.sub_render_rows())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(json!({
            "fits": fits,
            "qc_failed": qc_fail.iter().map(|f| f["name"].clone()).collect::<Vec<_>>(),
            "rendered": fits.iter().filter(|f| f["rendered"].is_object()).count(),
            "subtitles": subtitles,
        }))
    }

    fn fit_render(
        &self,
        path: &Path,
        st: &ProjectState,
        fit: &str,
        jobs: &[JobRecord],
        ep: &Option<String>,
    ) -> Value {
        let name = track_name(st, fit);
        let mut v = json!({ "track": fit, "name": name });
        let facts = st.pool_stream(fit).and_then(|(_, p)| p).map(|p| {
            sp::format_words(
                &p.codec
                    .to_uppercase()
                    .replace("EAC3", "E-AC-3")
                    .replace("AC3", "AC-3"),
                p.channels.unwrap_or(2),
                p.bitrate_kbps.unwrap_or(0),
            )
        });
        v["format"] = json!(facts);
        let (sug, needs) = sp::open_decisions(st, fit);
        let all = dedup_by_key(sp::fit_decisions(st, fit));
        v["decisions"] = json!({
            "suggestions": sug, "needs": needs,
            "confirmed": all.iter().filter(|x| matches!(x.state.as_deref(), Some(ed::CONFIRMED | ed::CHANGED))).count(),
        });
        if let Some(j) = running_for(jobs, &["render", "retime", "qc"], fit) {
            v["job"] =
                json!({ "id": j.id, "kind": j.kind, "progress": j.progress, "stage": j.message });
        } else if let Some(j) = failed_for(jobs, &["render", "retime"], fit) {
            let e = j.error.as_deref().unwrap_or("");
            v["error"] = json!(render_error_words(e));
            v["error_tools"] =
                json!(e.contains("Settings → Tools") || tools::deew::explain_failure(e).is_some());
            v["error_detail"] = json!(j.error);
        }
        let Some(edl) = st.fits.get(fit).and_then(|f| f.edl.as_ref()) else {
            v["state"] = json!("not_analyzed");
            return v;
        };
        let Ok(mut s) = Session::open(path) else {
            return v;
        };
        if s.select_fit(Some(fit)).is_err() {
            return v;
        }
        let kind = if !s.is_retime() {
            "same_fps"
        } else if s.is_variable() {
            "variable"
        } else {
            "retime"
        };
        v["kind"] = json!(kind);
        // A small drift: both plans with numbers; the act-break pauses.
        if let Some(a) = s.analysis() {
            if let Some(d) = &a.drift {
                v["drift"] = json!(d);
            }
            if !a.pauses.is_empty() {
                v["pauses"] = json!(a.pauses);
            }
        }
        let runtime = edl.secs(edl.out_len());
        v["runtime_secs"] = json!(runtime);
        // Encoder.
        let enc = match st.settings.encoder.as_deref() {
            Some(e) if e.starts_with("fake") => "fake".to_string(),
            Some(e) => e.to_string(),
            None => {
                let c = st
                    .pool_stream(fit)
                    .and_then(|(_, p)| p)
                    .map(|p| p.codec.to_lowercase())
                    .unwrap_or_default();
                if c.contains("ac3") || c.contains("ac-3") {
                    if s.tools.is_available(tools::ToolId::Deew) {
                        "deew".into()
                    } else {
                        "missing_dee".into()
                    }
                } else if c.contains("dts") {
                    "eac3to".into()
                } else if s.tools.is_available(tools::ToolId::Qaac) {
                    "qaac".into()
                } else {
                    "missing_qaac".into()
                }
            }
        };
        let (enc_words, stand_in) = sp::encoder_words(&enc);
        v["encoder"] = json!({ "name": enc, "words": enc_words, "stand_in": stand_in });
        // The plan.
        let mut blocked: Vec<Value> = Vec::new();
        match plan_of_session(&s, None) {
            Ok((plan, out)) => {
                v["output_name"] = json!(out.file_name().map(|x| x.to_string_lossy().into_owned()));
                v["overwrites"] = json!(out.exists());
                for b in &plan.blocked {
                    blocked.push(blocked_words(b, &name));
                }
                if kind == "same_fps" {
                    let p: Option<render::Plan> = serde_json::from_value(plan.plan.clone()).ok();
                    if let Some(p) = p {
                        let fsecs = p.frame_samples as f64 / p.rate as f64;
                        let regions = sp::fit_decisions(st, fit);
                        let pieces: Vec<Value> = p
                            .units
                            .iter()
                            .filter_map(|u| match u {
                                render::Unit::Patch { out, reasons } => Some((out, reasons)),
                                _ => None,
                            })
                            .map(|(out, reasons)| {
                                let (a, b) = (out.start as f64 * fsecs, out.end as f64 * fsecs);
                                let what = regions
                                    .iter()
                                    .filter(|x| matches!(x.kind.as_str(), "fill" | "mute"))
                                    .find(|x| x.start < b && x.end > a);
                                json!({
                                    "start_secs": a, "end_secs": b, "secs": b - a,
                                    "why": sp::reason_words(reasons),
                                    "edit": what.map(|x| json!({
                                        "kind": x.kind, "at_secs": x.start, "secs": x.end - x.start,
                                        "gain_db": x.detail["gain_db"][0],
                                        "category": x.detail["ad"]["category"],
                                        "intro": x.start < 0.05,
                                    })),
                                })
                            })
                            .collect();
                        let cuts: Vec<Value> = regions
                            .iter()
                            .filter(|x| x.kind == "cut" && x.state.as_deref() != Some(ed::REJECTED))
                            .map(|x| json!({ "at_secs": x.detail["at_secs"], "secs": x.detail["length_secs"], "category": x.detail["ad"]["category"] }))
                            .collect();
                        v["plan"] = json!({
                            "whole_track": false,
                            "copied_secs": p.budget.copied_frames as f64 * fsecs,
                            "reencoded_secs": p.budget.reencoded_secs,
                            "percent": p.budget.percent,
                            "pieces": pieces,
                            "cuts": cuts,
                        });
                    }
                } else {
                    let ratio = plan.plan["ratio"].as_str().unwrap_or("").to_string();
                    let segs = st
                        .fits
                        .get(fit)
                        .and_then(|f| f.edl.as_ref())
                        .map_or(0, |e| {
                            e.items
                                .iter()
                                .filter(|i| i.speed().is_some_and(|x| !x.is_one()))
                                .count()
                        });
                    v["plan"] = json!({
                        "whole_track": true,
                        "why": if kind == "variable" {
                            json!({ "kind": "variable", "sections": segs })
                        } else {
                            json!({ "kind": "speed", "fps": fps_words(ratio.split_whitespace().next().unwrap_or("")), "ratio": ratio })
                        },
                        "reencoded_secs": runtime, "percent": 100.0,
                        "output_format": plan.plan.pointer("/output/main/codec"),
                    });
                }
            }
            Err(e) => blocked.push(blocked_words(&e.to_string(), &name)),
        }
        if sug > 0 {
            blocked.push(json!({
                "text": format!("{name}: {} not confirmed.", plural(sug, "suggestion", "suggestions")),
                "action": { "label": "Review", "step": 5 }, "kind": "unconfirmed",
            }));
        }
        v["blocked"] = json!(blocked);
        // The last render.
        match s.rendered() {
            Ok(out) => {
                let meta = std::fs::metadata(&out.output).ok();
                let ts = meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                v["rendered"] = json!({
                    "file": out.output.file_name().map(|x| x.to_string_lossy().into_owned()),
                    "ts": ts,
                });
                v["state"] = json!("rendered");
                if let Some(c) = changed_since(&s, fit, edl, ts) {
                    v["changed_since"] = c;
                }
                if let Ok(b) = std::fs::read(sidecar(&out.output, "qc.json"))
                    && let Ok(q) = serde_json::from_slice::<qc::QcReport>(&b)
                {
                    let review: Vec<edl::ReviewItem> = st
                        .fits
                        .get(fit)
                        .map(|f| f.review.iter().cloned().collect())
                        .unwrap_or_default();
                    // The fit's accepted stretches and stored keeps.
                    let mut cx = sp::QcContext::of(&review, st.fits.get(fit).map(|f| &**f));
                    cx.rate = edl.rate as f64;
                    let lines: Vec<QcLine> = sp::qc_lines_in(&q, &cx);
                    v["qc"] = json!({ "overall": sp::worst(&lines), "lines": lines });
                    // The outro decision a "pad with silence" fix changes.
                    if let Some(t) = st
                        .fits
                        .get(fit)
                        .and_then(|f| f.review.iter().find(|r| r.tail))
                        .filter(|t| t.options.iter().any(|o| o.name == "keep_silence"))
                    {
                        v["tail_review"] = json!(t.id);
                    }
                }
                if let Ok(p) = self.provenance_get(&EpReq {
                    ep: ep.clone(),
                    track: Some(fit.to_string()),
                }) {
                    v["provenance"] = json!({ "line": p["line_uk"], "stand_in": stand_in });
                }
            }
            Err(_) => {
                v["state"] = json!(if v["blocked"].as_array().is_some_and(|b| !b.is_empty()) {
                    "blocked"
                } else {
                    "not_rendered"
                });
            }
        }
        if v.get("job").is_some() {
            v["state"] = json!("rendering");
        }
        v
    }

    /// The final output as mkvmerge will write it: naming fields,
    /// release and file name, MKV Title, every track in mux order with its
    /// title, flags, delay, origin and the findings that concern it, the
    /// other findings, chapters, fonts; after a mux, its re-checks.
    pub fn output_preview(&self, r: &NamingPreviewReq) -> ApiResult<Value> {
        let path = self.ep_path(&r.ep)?;
        let s = Session::open(&path)?;
        let st = s.project.state().clone();
        let req = MuxReq {
            ep: r.ep.clone(),
            naming: r.naming.clone(),
            ..Default::default()
        };
        // One source of truth for "rendered" (Render step, workflow, Mux).
        let unrendered = unrendered_fits(&s);
        if !unrendered.is_empty() {
            return Err(ApiError::NotAvailable {
                what: "the final-output preview".into(),
                until: format!(
                    "every fitted track is rendered (not yet: {})",
                    unrendered
                        .iter()
                        .map(|t| track_name(&st, t))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
        let plan = if st.layout.is_empty() {
            mux_plan_for(&s, &req)
        } else {
            s.layout_mux_plan(&crate::layout_mux::LayoutMuxOptions {
                out_dir: None,
                naming: crate::api::naming_args(&r.naming),
                naming_gaps: true,
            })
        }
        .map_err(|e| ApiError::Invalid(format!("the final-output preview: {e:#}")))?;
        // Inputs as mkvmerge reads them, then the planned file.
        let mut ids = Vec::new();
        for i in &plan.spec.inputs {
            ids.push(mux::identify(&s.tools, &i.path).ok());
        }
        let mut tracks = Vec::new();
        let mut file = mux::MkvFile {
            path: plan.spec.output.clone(),
            container: "Matroska".into(),
            title: Some(plan.mkv_title.clone()),
            duration_ns: None,
            tracks: vec![],
            attachments: vec![],
            chapters: 0,
            global_tags: usize::from(plan.global_tags_xml.is_some()),
        };
        let mut fonts = 0usize;
        for (k, i) in plan.spec.inputs.iter().enumerate() {
            let Some(Some(f)) = ids.get(k) else { continue };
            if i.chapters {
                file.chapters += f.chapters;
            }
            let keep = |a: &mux::MkvAttachment| match &i.attachments {
                mux::Attachments::All => true,
                mux::Attachments::Ids(v) => v.contains(&a.id),
                mux::Attachments::None => false,
            };
            for a in f.attachments.iter().filter(|a| keep(a)) {
                fonts += usize::from(a.is_font());
                file.attachments.push(a.clone());
            }
        }
        // Covers and font files the app attaches; an edited chapter list.
        for (k, a) in plan.spec.attach.iter().enumerate() {
            fonts += usize::from(a.mime.starts_with("font/"));
            file.attachments.push(mux::MkvAttachment {
                id: 1000 + k as u32,
                content_type: a.mime.clone(),
                file_name: a.name.clone(),
                size: std::fs::metadata(&a.path).map(|m| m.len()).unwrap_or(0),
            });
        }
        if plan.spec.chapters.is_some() {
            file.chapters = plan.extras.chapter_list.len();
        }
        let rendered_budget = |t: &str| -> Value {
            s.rendered_for(t)
                .ok()
                .and_then(|o| std::fs::read(sidecar(&o.output, "render.json")).ok())
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .map(|rj| {
                    if rj["kind"] == "retime" {
                        json!({ "whole_track": true })
                    } else {
                        json!({ "whole_track": false, "secs": rj.pointer("/plan/budget/reencoded_secs") })
                    }
                })
                .unwrap_or(Value::Null)
        };
        for (pos, (inp, tid)) in plan.spec.order.iter().enumerate() {
            let Some(mt) = plan.spec.inputs[*inp].tracks.iter().find(|t| t.id == *tid) else {
                continue;
            };
            let src = ids
                .get(*inp)
                .and_then(|x| x.as_ref())
                .and_then(|f| f.track(*tid))
                .cloned()
                .or_else(|| {
                    // A synced subtitle's shifted file is written at mux
                    // time: it still counts in the planned file, or the
                    // rules see a later track as the first Ukrainian Forced.
                    (mt.kind == mux::TrackKind::Subtitles).then(|| mux::MkvTrack {
                        id: *tid,
                        kind: mt.kind,
                        codec: "SubStationAlpha".into(),
                        codec_id: "S_TEXT/ASS".into(),
                        lang: mt.lang.clone(),
                        name: mt.name.clone(),
                        default: mt.default,
                        forced: mt.forced,
                        commentary: mt.commentary,
                        channels: None,
                        sample_rate: None,
                        delay_ns: 0,
                        bps: None,
                        has_statistics: true,
                        pixel_dimensions: None,
                        uid: None,
                    })
                });
            let lt = plan.layout_tracks.iter().find(|x| x.out_id as usize == pos);
            let track = lt.map(|x| x.track.clone());
            let origin = match lt.map(|x| x.treatment.as_str()) {
                Some("fit") => "fitted",
                Some("sub-sync") => "synced",
                Some("derived") => "compatibility copy",
                _ => "kept",
            };
            let kind = match mt.kind {
                mux::TrackKind::Video => "video",
                mux::TrackKind::Audio => "audio",
                mux::TrackKind::Subtitles => "subtitles",
            };
            if let Some(mut t) = src.clone() {
                t.id = pos as u32;
                t.lang = mt.lang.clone();
                t.name = mt.name.clone();
                t.default = mt.default;
                t.forced = mt.forced;
                t.commentary = mt.commentary;
                t.delay_ns += mt.sync_ms.unwrap_or(0) * 1_000_000;
                t.has_statistics = true;
                if t.bps.is_none()
                    && let Some(k) = mt.name.as_deref().and_then(|n| {
                        n.split(" | ")
                            .find_map(|p| p.strip_suffix(" kbps")?.parse::<u64>().ok())
                    })
                {
                    t.bps = Some(k * 1000);
                }
                file.tracks.push(t);
            }
            // Where it comes from.
            let pool = track.as_deref().and_then(|t| st.pool_stream(t));
            let source = pool.map(|(src, _)| src.file_name());
            let from_base = pool.is_some_and(|(src, _)| Some(src.id) == st.base);
            let (sync_method, follows) = match (origin, track.as_deref()) {
                ("synced", Some(t)) => {
                    let set = st
                        .sub_syncs
                        .get(t)
                        .map_or(project::SubSyncMethod::Auto, |x| x.method.clone());
                    let m = if set == project::SubSyncMethod::Auto {
                        crate::subsync::auto_method(&st, t).unwrap_or(set)
                    } else {
                        set
                    };
                    let f = s.sub_follows(t).map(|f| track_name(&st, &f));
                    (Some(m.name()), f)
                }
                _ => (None, None),
            };
            tracks.push(json!({
                "source": source, "from_base": from_base, "sync_method": sync_method, "follows": follows,
                "n": pos + 1, "out_id": pos, "kind": kind,
                "name": track.as_deref().map(|t| track_name(&st, t)),
                "title": mt.name, "lang": mt.lang, "lang_name": crate::pool::lang_name(&mt.lang),
                "default": mt.default, "forced": mt.forced, "commentary": mt.commentary,
                "delay_ms": mt.sync_ms.filter(|d| *d != 0),
                "origin": origin,
                "reencoded": if origin == "fitted" { track.as_deref().map(rendered_budget).unwrap_or(Value::Null) } else { Value::Null },
                "video": src.as_ref().and_then(|t| t.pixel_dimensions.clone()),
                "codec": src.as_ref().map(|t| t.codec.clone()),
                "findings": [],
                "track": track,
            }));
        }
        let ctx = mux::RulesContext {
            original_lang: plan.original_lang.clone(),
            release: Some(plan.release.clone()),
            fitted_audio: plan.fitted_ids.clone(),
            is_remux: plan.release.kind.contains("Remux"),
        };
        let mut rep = mux::validate(&file, &ctx);
        rep.findings.extend(plan.findings.iter().cloned());
        // The file name rule is checked on the written file only.
        rep.findings.retain(|f| !f.message.contains("file name"));
        let mut seen = std::collections::HashSet::new();
        rep.findings
            .retain(|f| seen.insert((f.track, f.rule.clone(), f.message.clone())));
        let mut general = Vec::new();
        for f in &rep.findings {
            let fv = json!({
                "severity": f.severity, "rule": f.rule, "text": sp::finding_plain(&f.message),
                "detail": f.message,
            });
            match f.track.and_then(|t| tracks.get_mut(t as usize)) {
                Some(t) => t["findings"]
                    .as_array_mut()
                    .expect("every track row is built with a findings array")
                    .push(fv),
                None => general.push(fv),
            }
        }
        let n = &plan.naming;
        let rl = &plan.release;
        // Fields filled in for the user, the naming form and the name as
        // labelled parts.
        let guessed: Vec<&str> = plan
            .naming_suggested
            .iter()
            .map(|x| x.field.as_str())
            .collect();
        let naming_form = naming_form_json(&plan, &r.naming);
        let mut name_parts: Vec<Value> = rl
            .labelled_fields()
            .into_iter()
            .map(|(k, v)| {
                json!({ "field": k, "text": v,
                    "suggested": guessed.contains(&k) || (k == "episode" && (guessed.contains(&"season") || guessed.contains(&"episode") || guessed.contains(&"daily") || guessed.contains(&"special"))),
                    "missing": plan.naming_missing.iter().any(|m| m == k || (m == "title" && k == "name")) })
            })
            .collect();
        if let Some(t) = rl.tag.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            name_parts.push(json!({ "field": "tag", "text": format!("-{t}"), "suggested": guessed.contains(&"tag"), "missing": false }));
        }
        let naming_findings: Vec<Value> = mux::name::check(&rl.release())
            .into_iter()
            .filter(|f| {
                // Placeholders for missing fields are not findings.
                f.field.as_deref().is_none_or(|x| {
                    !plan.naming_missing.iter().any(|m| m == x || (m == "title" && x == "title"))
                }) && plan.naming_missing.is_empty()
            })
            .map(|f| json!({ "field": f.field, "error": f.error, "text": sp::finding_plain(&f.message), "detail": f.message }))
            .collect();
        // After a mux: the re-checks of the written file.
        let after = s
            .project
            .meta("mux_output")
            .ok()
            .flatten()
            .and_then(|m| {
                let b = std::fs::read(sidecar(Path::new(&m), "mux.json")).ok()?;
                let rep: crate::release::MuxReport = serde_json::from_slice(&b).ok()?;
                Some(json!({
                    "file_name": Path::new(&m).file_name().map(|x| x.to_string_lossy().into_owned()),
                    "errors": rep.validation.errors(),
                    "notes": rep.validation.findings.len(),
                    "qc_override": s.project.meta("qc_override").ok().flatten().filter(|x| !x.is_empty()),
                    "tracks": rep.tracks.iter().map(|t| json!({
                        "name": track_name(&st, &t.track), "kind": t.kind, "pass": t.pass,
                        "median_ms": t.median_ms, "confidence": t.confidence,
                    })).collect::<Vec<_>>(),
                    "mediainfo": rep.after_mux.summary,
                    "mediainfo_error": rep.after_mux.error,
                    "mediainfo_checks": rep.after_mux.checks.iter().map(|f| json!({
                        "severity": f.severity, "rule": f.rule, "text": f.message, "track": f.track,
                    })).collect::<Vec<_>>(),
                    "retitled": rep.after_mux.retitled,
                    "retitled_words": mux::mediainfo::retitle_words(&rep.after_mux.retitled),
                }))
            });
        let errors = rep
            .findings
            .iter()
            .filter(|f| f.severity == mux::Severity::Error)
            .count();
        Ok(json!({
            "release": plan.release.release(),
            "file_name": plan.file_name,
            "mkv_title": plan.mkv_title,
            "naming": {
                "title": rl.name, "aka": rl.aka, "locale": rl.locale, "year": rl.year,
                "season": rl.season, "episode": rl.episode, "daily": rl.daily, "special": rl.special,
                "episode_form": rl.episode_form(),
                "kind": rl.type_choice(), "resolution": rl.resolution, "hdr": rl.hdr,
                "vcodec": rl.vcodec, "source": rl.source, "tag": rl.tag,
                "cut": rl.cut, "ratio": rl.ratio, "hybrid": rl.hybrid, "repack": rl.repack,
                "edition": rl.edition, "region": rl.region, "three_d": rl.three_d,
                "acodec": rl.audio.as_ref().map(|a| a.codec.clone()),
                "channels": rl.audio.as_ref().map(|a| a.channels.clone()),
                "object": rl.audio.as_ref().and_then(|a| a.object.clone()),
                "episode_name": n.episode_name.clone().or_else(|| plan.naming_suggested.iter().find(|x| x.field == "episode_name").and_then(|x| x.value.as_str().map(str::to_string))),
            },
            "guessed": guessed,
            "suggested": plan.naming_suggested,
            "conflicts": plan.naming_conflicts,
            "naming_form": naming_form,
            "name_parts": name_parts,
            "naming_findings": naming_findings,
            "naming_rules": mux::name::RULES_REF,
            "audio_field": {
                "needed": plan.audio_needed, "reason": plan.audio_reason,
                "value": plan.audio_value.as_ref().map(|a| json!({"codec": a.codec, "channels": a.channels, "object": a.object})),
            },
            // Fields the base file name doesn't give: to fill in before the mux.
            "naming_missing": plan.naming_missing,
            "naming_missing_words": (!plan.naming_missing.is_empty()).then(|| {
                crate::release::naming_missing_words(
                    &plan.naming_missing.iter().map(String::as_str).collect::<Vec<_>>(),
                )
            }),
            "tracks": tracks,
            "findings": general,
            "counts": {
                "errors": errors,
                "notes": rep.findings.iter().filter(|f| f.severity == mux::Severity::Warn).count(),
                "info": rep.findings.iter().filter(|f| f.severity == mux::Severity::Info).count(),
            },
            "chapters": file.chapters,
            "fonts": fonts,
            "attachments": file.attachments.len(),
            "cover": plan.extras.cover,
            "base_images": plan.extras.base_images,
            "chapters_from": plan.extras.chapters_from,
            "chapters_from_words": plan.extras.chapters_from_words,
            "chapter_sources": crate::api::mux_extras::chapter_sources(&st),
            "chapters_edited": plan.extras.chapters_edited,
            "chapter_list": plan.extras.chapter_list,
            "scene_threshold": plan.extras.scene_threshold,
            "tags": plan.extras.tags,
            "fonts_report": plan.extras.fonts_report,
            "attachments_list": plan.extras.attachments_list,
            "junk": plan.extras.junk,
            "statistics_tags": true,
            "ids": { "imdb": st.settings.imdb, "tmdb": st.settings.tmdb, "tvdb": st.settings.tvdb },
            "output_exists": plan.spec.output.exists(),
            "after_mux": after,
            "command": plan.describe(&s.tools),
        }))
    }

    /// Smooth one join on the next render: the join's output frame joins
    /// the fit's forced bridges; the cost before and after.
    pub fn join_smooth(&self, c: &Caller, r: &JoinSmoothReq) -> ApiResult<Value> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let edl = s.edl()?.clone();
        if edl.mode != Mode::SameFps {
            return Err(ApiError::Invalid(
                "this track is re-encoded whole: its joins are smoothed by the encoder".into(),
            ));
        }
        let dub = s.dub_stream()?;
        let force = s.saved_force_bridges();
        let before = s.plan(&dub, &force)?;
        let fsecs = before.frame_samples as f64 / before.rate as f64;
        let j = before
            .joins
            .iter()
            .min_by(|a, b| {
                let d = |x: &render::PlannedJoin| (x.out_frame as f64 * fsecs - r.at).abs();
                d(a).total_cmp(&d(b))
            })
            .filter(|x| (x.out_frame as f64 * fsecs - r.at).abs() <= 0.1)
            .ok_or_else(|| ApiError::Invalid(format!("no join at {}", ed::short_tc(r.at))))?;
        let mut next = force.clone();
        if !next.contains(&j.out_frame) {
            next.push(j.out_frame);
            next.sort_unstable();
        }
        let after = s.plan(&dub, &next)?;
        if !r.preview {
            s.set_fit_meta("force_bridges", &serde_json::to_string(&next)?)?;
        }
        Ok(json!({
            "at_secs": j.out_frame as f64 * fsecs,
            "reencoded_before_secs": before.budget.reencoded_secs,
            "reencoded_after_secs": after.budget.reencoded_secs,
            "delta_secs": after.budget.reencoded_secs - before.budget.reencoded_secs,
            "render_again": !r.preview,
            "preview": r.preview,
        }))
    }
}

/// "Changed since its render": the fit's edit list differs from the one its
/// last render recorded; the words are the labels of the history changes
/// made to that fit after the render (at most two).
fn changed_since(s: &Session, fit: &str, edl: &Edl, ts: Option<u64>) -> Option<Value> {
    let fp = s.fit_meta_for(fit, "render_edl").ok().flatten()?;
    if fp == crate::pipeline::edl_fingerprint(edl) {
        return None;
    }
    let node: i64 = s
        .fit_meta_for(fit, "render_node")
        .ok()
        .flatten()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let tag = format!("[{fit}]");
    let mut words: Vec<String> = Vec::new();
    for n in s.project.history().unwrap_or_default() {
        if n.id <= node || !n.on_head_path {
            continue;
        }
        if !(n.summary.contains(&tag) || n.summary.starts_with("batch")) {
            continue;
        }
        if let Some(l) = n.label.filter(|l| !l.trim().is_empty())
            && !words.contains(&l)
        {
            words.push(l);
        }
    }
    let text = match words.len() {
        0 => "edited since the render".to_string(),
        1 | 2 => words.join(", "),
        n => format!("{}, {} and {} more", words[n - 1], words[n - 2], n - 2),
    };
    Some(json!({ "words": text, "at": ts }))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// A render blocker in words with its action.
fn blocked_words(b: &str, name: &str) -> Value {
    let l = b.to_lowercase();
    if l.contains("deew") || l.contains("dee ") || l.contains("dee is") || l.contains("dolby") {
        json!({ "text": "Dolby encoder not set up — needed for AC-3/E-AC-3 output.", "action": { "label": "Settings → Tools", "route": "settings" }, "kind": "tool", "detail": b })
    } else if l.contains("unresolved review") {
        let n = b
            .split_whitespace()
            .next()
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(1);
        json!({ "text": format!("{name}: {} need your choice.", plural(n, "decision", "decisions")), "action": { "label": "Review", "step": 5 }, "kind": "needs", "detail": b })
    } else {
        json!({ "text": format!("{name} can't be rendered yet. Details has the reason."), "kind": "other", "detail": b })
    }
}

/// A subtitle track's ad scan for Sync's Ads column: scanned or not, an
/// image track, a scan running, the findings and how many are open, removed
/// (delete / trim in effect) and kept. Reads the state only (no file), so a
/// scan of another file still counts here; the Check list says when it is
/// stale.
fn sub_ads_summary(st: &ProjectState, track: &str, jobs: &[JobRecord]) -> Value {
    let codec = st
        .pool_stream(track)
        .and_then(|(_, p)| p.map(|p| p.codec.clone()))
        .unwrap_or_default();
    let image = crate::subads::is_image_codec(&codec);
    let running = running_for(jobs, &["subads"], track).is_some();
    let Some(sa) = st.sub_ads.get(track) else {
        return json!({ "scanned": false, "image": image, "running": running, "found": 0 });
    };
    let f = &sa.scan.findings;
    let open = f
        .iter()
        .filter(|x| matches!(sa.state(x), "suggested" | "needs"))
        .count();
    let removed = f.iter().filter(|x| sa.action(x) != "keep").count();
    json!({
        "scanned": true,
        "image": image || sa.scan.image,
        "running": running,
        "found": f.len(),
        "open": open,
        "removed": removed,
        "kept": f.len() - removed,
        "cues": sa.scan.cues,
    })
}

/// A synced subtitle track's summary.
fn sub_summary(st: &ProjectState, track: &str, jobs: &[JobRecord]) -> Value {
    let name = track_name(st, track);
    let sync = st.sub_syncs.get(track);
    let mut v = json!({ "track": track, "kind": "subtitles", "name": name });
    let follows = sync
        .and_then(|x| match &x.method {
            project::SubSyncMethod::Follow { fit } => Some(fit.clone()),
            _ => x
                .result
                .as_ref()
                .filter(|r| r.method == "follow")
                .and_then(|r| r.reference.clone()),
        })
        // The automatic method follows a fitted track of the same file.
        .or_else(|| {
            sync.is_none_or(|x| x.method == project::SubSyncMethod::Auto)
                .then(|| crate::subsync::auto_follow_fit(st, track))
                .flatten()
        });
    if let Some(f) = crate::subsync::waits_for_fit(st, track) {
        v["waits_for"] = json!(track_name(st, &f));
    }
    v["method"] = json!(sync.map(|x| x.method.name()));
    if let Some(f) = &follows {
        v["follows"] = json!(track_name(st, f));
        v["reference"] = json!(track_name(st, f));
    } else if let Some(r) = sync
        .and_then(|x| x.result.as_ref())
        .and_then(|r| r.reference.as_ref())
    {
        v["reference"] = json!(track_name(st, r));
    }
    v["sub_ads"] = sub_ads_summary(st, track, jobs);
    if let Some(j) = running_for(jobs, &["subsync", "speech"], track) {
        v["state"] = json!("running");
        v["job"] = json!({ "id": j.id, "progress": j.progress, "stage": j.message });
        return v;
    }
    match (sync.and_then(|x| x.result.as_ref()), follows) {
        (Some(res), _) => {
            v["state"] = json!("analyzed");
            let mut shifts: Vec<f64> = Vec::new();
            for p in &res.pieces {
                let d = ((p.out_start - p.src_start) * 1000.0).round() / 1000.0;
                if !shifts.iter().any(|x| (x - d).abs() < 0.0005) {
                    shifts.push(d);
                }
            }
            v["shifts_secs"] = json!(shifts);
            v["sync_method"] = json!(res.method);
            v["confidence_before"] = json!(res.confidence_before);
            v["confidence_after"] = json!(res.confidence_after);
            v["regions"] = json!(res.review.len());
            v["to_check"] = json!(res.review.len());
        }
        (None, Some(fit)) => {
            // Follow syncs are computed at mux time from the fit's edit list.
            let analyzed = st.fits.get(&fit).is_some_and(|f| f.edl.is_some());
            v["state"] = json!(if analyzed { "analyzed" } else { "not_analyzed" });
            v["sync_method"] = json!("follow");
            if let Some(e) = st.fits.get(&fit).and_then(|f| f.edl.as_ref()) {
                v["shifts_secs"] = json!([-ed::first_offset(e) / e.rate as f64]);
            }
            v["to_check"] = json!(0);
        }
        (None, None) => v["state"] = json!("not_analyzed"),
    }
    v
}

/// The naming form for the plan's release type: the field rules of
/// pages/33, plus the audio field, the tag and the MKV Title's episode
/// name.
fn naming_form_json(plan: &crate::release::MuxPlan, given: &crate::types::NamingReq) -> Value {
    use mux::name;
    let rl = &plan.release;
    let type_choice = if plan.naming_missing.iter().any(|m| m == "kind") {
        String::new()
    } else {
        rl.type_choice()
    };
    let mut fields: Vec<Value> = name::field_rules(&type_choice)
        .into_iter()
        .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
        .collect();
    let shown = plan.audio_needed || given.acodec.as_deref().is_some_and(|c| !c.is_empty());
    let why = if shown || plan.audio_value.is_none() {
        plan.audio_reason.clone()
    } else {
        format!("{} — shown only when needed", plan.audio_reason)
    };
    for (f, values) in [
        ("acodec", name::ACODECS),
        ("channels", name::CHANNELS),
        ("object", name::OBJECTS),
    ] {
        fields.push(json!({ "field": f, "shown": shown, "required": false, "reason": why, "values": values, "open": false }));
    }
    fields.push(json!({ "field": "tag", "shown": true, "required": false,
        "reason": "optional: your releaser or group name, joined with a hyphen", "values": [], "open": true }));
    fields.push(json!({ "field": "episode_name", "shown": rl.is_series(), "required": false,
        "reason": if rl.is_series() { "after the season label in the MKV Title (not in the file name)" } else { "films: the MKV Title is the release name" },
        "values": [], "open": true }));
    json!({ "type": type_choice, "rules": name::RULES_REF, "fields": fields })
}
