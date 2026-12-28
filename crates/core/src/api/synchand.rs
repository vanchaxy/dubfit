//! Sync by hand on the [`Api`]: `sync_edit`, `sync_edits`, `sync_rematch`,
//! and the run options of `analyze_sync`.

use edl::{EdlOp, Mode, Samples};
use project::{Actor, Op, StreamKind, SyncEdit, SyncPoint};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller, JobStarted};
use crate::editor::{short_tc, tc};
use crate::pipeline::{Session, SyncRun};
use crate::synchand::{self as sh, HandOps, Target};
use crate::types::{AnalyzeReq, EpReq, SyncEditReq, SyncRematchReq};

/// The margin around a range found again, seconds.
const REMATCH_MARGIN: f64 = 10.0;

fn need(v: Option<f64>, what: &str) -> ApiResult<f64> {
    v.filter(|x| x.is_finite())
        .ok_or_else(|| ApiError::Invalid(format!("{what} is required")))
}

impl Api {
    /// The run options of `analyze_sync` checked up front.
    pub(super) fn sync_run_of(
        &self,
        s: &Session,
        r: &AnalyzeReq,
        reset: bool,
    ) -> ApiResult<SyncRun> {
        let wide = match r.search.as_deref() {
            None | Some("") | Some("normal") => false,
            Some("wide") => true,
            Some(x) => {
                return Err(ApiError::Invalid(format!(
                    "search '{x}': use \"wide\" (or leave it out)"
                )));
            }
        };
        let reference = match r.reference.as_deref().filter(|x| !x.is_empty()) {
            None => None,
            Some(t) => {
                let st = s.project.state();
                let (_, ps) = st
                    .pool_stream(t)
                    .ok_or_else(|| ApiError::Invalid(format!("no track {t} in the pool")))?;
                let ps =
                    ps.ok_or_else(|| ApiError::Invalid(format!("no track {t} in the pool")))?;
                if ps.kind != StreamKind::Audio {
                    return Err(ApiError::Invalid(format!("{t} is not an audio track")));
                }
                if t == s.fit_id()? {
                    return Err(ApiError::Invalid("a dub can't be its own reference".into()));
                }
                Some(t.to_string())
            }
        };
        Ok(SyncRun {
            reference,
            wide,
            reset,
            tolerance: crate::api::tolerance_of(r)?,
        })
    }

    /// `sync_edits`: the fit's sync points and hand sync changes in words,
    /// its sections, and its history nodes of those changes.
    pub fn sync_edits(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let f = s.fit()?;
        let sections = f.edl.as_ref().map(sh::sections).unwrap_or_default();
        Ok(json!({
            "track": s.fit_id()?,
            "points": f.sync_points.iter().map(|p| json!({
                "id": p.id,
                "base_t": p.base_t,
                "file_t": p.file_t,
                "words": format!("sync point {} ↔ file {}", short_tc(p.base_t), short_tc(p.file_t)),
            })).collect::<Vec<_>>(),
            "edits": f.sync_edits,
            "sections": sections,
            "hand_changes": f.sync_edits.len(),
        }))
    }

    /// `sync_edit`: one hand change as one history node; `reset` starts a
    /// job.
    pub fn sync_edit(&self, c: &Caller, r: &SyncEditReq) -> ApiResult<Value> {
        if r.op == "reset" {
            return self.sync_reset(c, r);
        }
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let f = s.fit()?.clone();
        let edl = s.edl()?.clone();
        let mut points = f.sync_points.clone();
        let next_id = |v: &[SyncEdit]| v.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        let mut edits = f.sync_edits.clone();
        let inv = |e: String| ApiError::Invalid(e);
        let (hand, kind, point): (HandOps, &str, Option<u32>) = match r.op.as_str() {
            "offset" => {
                let at = need(r.section_at.or(r.at), "section_at")?;
                let t = match (r.offset, r.delta) {
                    (Some(o), None) => Target::Set(o),
                    (None, Some(d)) => Target::Delta(d),
                    _ => {
                        return Err(inv(
                            "give the section's offset or a delta (one of them)".into()
                        ));
                    }
                };
                (sh::offset_ops(&edl, at, t).map_err(inv)?, "offset", None)
            }
            "boundary" => {
                let at = need(r.at, "at")?;
                let to = need(r.to, "to")?;
                (
                    sh::boundary_ops(&edl, at, to).map_err(inv)?,
                    "boundary",
                    None,
                )
            }
            "split" => {
                let at = need(r.at, "at")?;
                (sh::split_ops(&edl, at).map_err(inv)?, "split", None)
            }
            "point_add" => {
                let bt = need(r.base_t, "base_t")?;
                let ft = need(r.file_t, "file_t")?;
                let pcm = self.split_pcm(&fit, &edl);
                let quiet = |lo: Samples, hi: Samples, level: Samples| -> Option<Samples> {
                    let d = pcm.as_ref()?;
                    crate::drift::quiet_points(
                        d.as_ref(),
                        edl.frame_samples.max(1) as i64,
                        edl.rate,
                        lo,
                        hi,
                        level,
                    )
                    .first()
                    .map(|p| p.0)
                };
                let q: Option<sh::Quiet<'_>> = Some(&quiet);
                let po = sh::point_ops(&edl, &points, bt, ft, q).map_err(inv)?;
                let id = points.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                points.push(SyncPoint {
                    id,
                    base_t: bt,
                    file_t: ft,
                    delta: po.delta,
                    offset: po.offset,
                    moved: po.moved,
                });
                (po.hand, "point", Some(id))
            }
            "point_remove" => {
                let id =
                    r.id.ok_or_else(|| inv("id of the sync point is required".into()))?;
                let p = points
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                    .ok_or_else(|| ApiError::NotFound(format!("no sync point {id}")))?;
                let (h, _) = sh::point_remove_ops(&edl, &p);
                points.retain(|x| x.id != id);
                edits.retain(|e| e.point != Some(id));
                (h, "point_remove", None)
            }
            x => {
                return Err(inv(format!(
                    "op '{x}': use offset, boundary, split, point_add, point_remove or reset"
                )));
            }
        };
        let after = sh::apply_all(&edl, &hand.ops).map_err(inv)?;
        if r.preview {
            return Ok(json!({
                "preview": true,
                "words": hand.words,
                "sections": sh::sections(&after),
            }));
        }
        if kind != "point_remove" {
            edits.push(SyncEdit {
                id: next_id(&edits),
                kind: kind.into(),
                words: hand.words.clone(),
                point,
            });
        }
        let track = Some(fit.clone());
        let before_rows = s.follower_rows(&fit);
        let mut ops: Vec<Op> = hand
            .ops
            .iter()
            .cloned()
            .map(|edit| Op::Edit {
                edit,
                track: track.clone(),
            })
            .collect();
        ops.push(Op::SetSync {
            track: fit.clone(),
            points,
            edits,
        });
        let label = format!(
            "{}: {}",
            crate::roles::track_name(s.project.state(), &fit),
            hand.words
        );
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        let subtitles = crate::subedit::followed(&before_rows, &s.follower_rows(&fit));
        Ok(json!({
            "words": hand.words,
            "point": point,
            "sections": sh::sections(s.edl()?),
            "subtitles": subtitles,
        }))
    }

    /// The dub PCM for a split's quiet-point search, when the editor has
    /// it ready on the edit list's grid.
    fn split_pcm(&self, fit: &str, edl: &edl::Edl) -> Option<std::sync::Arc<patch::FilePcm>> {
        use patch::PcmSource;
        let d = self.cached_dub_pcm(fit)?;
        (d.rate() == edl.rate).then_some(d)
    }

    /// Reset: with `preview`, what starts over; else the edit list derived
    /// again from the analysis without the hand changes (a job, one history
    /// node).
    fn sync_reset(&self, c: &Caller, r: &SyncEditReq) -> ApiResult<Value> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let f = s.fit()?.clone();
        if f.analysis.is_none() {
            return Err(ApiError::Invalid("no analysis yet: run Sync first".into()));
        }
        let regions = self.all_regions(&r.ep)?;
        let mine: Vec<_> = regions
            .iter()
            .filter(|x| x.fit.as_deref() == Some(fit.as_str()))
            .collect();
        let changed = mine
            .iter()
            .filter(|x| x.state.as_deref() == Some("changed"))
            .count();
        let decided = mine
            .iter()
            .filter(|x| matches!(x.state.as_deref(), Some("confirmed" | "rejected")))
            .count();
        let reviewed = f.review.iter().filter(|x| x.resolved.is_some()).count();
        let hand = f.sync_edits.len();
        let points = f.sync_points.len();
        let words = format!(
            "{} decision(s) and {} hand edit(s) start over; {} sync change(s) and {} sync point(s) are dropped",
            decided + reviewed,
            changed,
            hand,
            points
        );
        let counts = json!({
            "decisions": decided + reviewed,
            "hand_edits": changed,
            "sync_changes": hand,
            "sync_points": points,
            "words": words,
        });
        if r.preview {
            return Ok(json!({ "preview": true, "starts_over": counts }));
        }
        drop(s);
        let mut req = AnalyzeReq {
            ep: r.ep.clone(),
            track: Some(fit.clone()),
            ads: Some(false),
            ..Default::default()
        };
        req.search = None;
        let job = self.analyze_sync_run(c, &req, true)?;
        Ok(json!({ "job_id": job.job_id, "starts_over": counts }))
    }

    /// `sync_rematch`: the matcher on a window around `[start, end]`,
    /// honouring the fit's sync points; the sections found replace the
    /// mapping inside the range only. A job.
    pub fn sync_rematch(&self, c: &Caller, r: &SyncRematchReq) -> ApiResult<JobStarted> {
        if r.end <= r.start || r.start.is_nan() || r.end.is_nan() || r.start < 0.0 {
            return Err(ApiError::Invalid("select a range to find again".into()));
        }
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let edl = s.edl()?.clone();
        if edl.mode != Mode::SameFps {
            return Err(ApiError::Invalid(
                "find again works on a dub at the base's speed; this one is retimed or has speed sections: run Sync again".into(),
            ));
        }
        if s.analysis().is_none() {
            return Err(ApiError::Invalid("no analysis yet: run Sync first".into()));
        }
        let path = s.project.path().to_owned();
        drop(s);
        let (start, end) = (r.start, r.end);
        self.submit_at(
            path,
            c,
            "rematch",
            format!("find again {}–{} {fit}", short_tc(start), short_tc(end)),
            Some(fit.clone()),
            move |s| s.rematch(start, end),
        )
    }

    /// [`Api::analyze_sync`] with a reset.
    fn analyze_sync_run(&self, c: &Caller, r: &AnalyzeReq, reset: bool) -> ApiResult<JobStarted> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let mut run = self.sync_run_of(&s, r, reset)?;
        run.reset = reset;
        let track = s.fit_id()?;
        let path = s.project.path().to_owned();
        drop(s);
        self.submit_at(
            path,
            c,
            "analyze",
            format!("reset the sync {track}"),
            Some(track.clone()),
            move |s| {
                s.sync_run = run;
                let text = s.analyze_full(None, edl::SpeedStrategy::Auto, None)?;
                let f = s.fit()?;
                Ok(json!({
                    "track": track,
                    "summary": text,
                    "review_open": f.unresolved_review().count(),
                    "edl_items": f.edl.as_ref().map_or(0, |e| e.items.len()),
                }))
            },
        )
    }
}

impl Session {
    /// Find again in `[start, end]` (output seconds).
    pub fn rematch(&mut self, start: f64, end: f64) -> anyhow::Result<Value> {
        use anyhow::anyhow;
        let fit = self.fit_id()?;
        let f = self.fit()?.clone();
        let edl = self.edl()?.clone();
        let rate = edl.rate as f64;
        let n = sh::grid(&edl);
        let snap = |t: f64| ((t * rate / n as f64).round() as Samples) * n;
        let (a, b) = (snap(start), snap(end).min(edl.out_len()));
        if b <= a {
            anyhow::bail!("the range is outside the edit list");
        }
        // The dub file range the current list maps there, widened.
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for it in edl.items.iter() {
            if let edl::EdlItem::Dub { .. } = it
                && it.out_end() as f64 > (start - REMATCH_MARGIN) * rate
                && (it.out_start() as f64) < (end + REMATCH_MARGIN) * rate
            {
                let x0 = it
                    .out_start()
                    .max(((start - REMATCH_MARGIN) * rate) as Samples);
                let x1 = it.out_end().min(((end + REMATCH_MARGIN) * rate) as Samples);
                if let (Some(d0), Some(d1)) = (it.dub_pos(x0), it.dub_pos(x1)) {
                    lo = lo.min(d0 / rate);
                    hi = hi.max(d1 / rate);
                }
            }
        }
        if !lo.is_finite() {
            let o = sh::sections(&edl)
                .iter()
                .min_by(|x, y| {
                    let c = |s: &sh::Section| {
                        (s.base_start - start).abs().min((s.base_end - end).abs())
                    };
                    c(x).total_cmp(&c(y))
                })
                .map(|s| s.offset)
                .ok_or_else(|| anyhow!("no matched dub anywhere in the edit list"))?;
            lo = start - REMATCH_MARGIN + o;
            hi = end + REMATCH_MARGIN + o;
        }
        let ref_win = ((start - REMATCH_MARGIN).max(0.0), end + REMATCH_MARGIN);
        let dub_win = ((lo - REMATCH_MARGIN).max(0.0), hi + REMATCH_MARGIN);
        self.stage(0.05, "decoding reference and dub")?;
        let (rt, dt) = self.load_tracks()?;
        self.stage(0.4, "sync analysis · the range")?;
        let params = sync::SyncParams {
            fixed: f.sync_points.iter().map(|p| (p.file_t, p.base_t)).collect(),
            ..Default::default()
        };
        let before = sh::sections(&edl)
            .into_iter()
            .filter(|x| x.base_end > start && x.base_start < end)
            .collect::<Vec<_>>();
        let nothing = |why: &str| {
            Ok(json!({
                "track": fit,
                "changed": false,
                "words": format!("nothing matched in {}–{}{why}: nothing changed", short_tc(start), short_tc(end)),
                "before": before,
            }))
        };
        let map = match sync::analyze_window(&rt, &dt, ref_win, dub_win, &params) {
            Ok(m) if !m.segments.is_empty() => m,
            Ok(_) | Err(sync::SyncError::NoMatch) => return nothing(""),
            Err(sync::SyncError::TooShort { .. }) => return nothing(" (too little audio there)"),
            Err(e) => return Err(e.into()),
        };
        if (map.speed.applied - 1.0).abs() > 1e-6 {
            return nothing(" at the base's speed");
        }
        self.stage(0.8, "deriving the range")?;
        let channels = edl.channels;
        let opts = edl::DeriveOptions::for_map_with_ratio(&map, channels, None)?;
        let derived = edl::derive(&map, &opts)?;
        let d = derived.edl;
        if d.mode != Mode::SameFps || d.rate != edl.rate || d.frame_samples != edl.frame_samples {
            return nothing(" on this dub's grid");
        }
        let mut items = Vec::new();
        for it in d.items.iter() {
            if let Some(c) = it.clipped(a, b) {
                items.push(c);
            }
        }
        if items.first().map(|i| i.out_start()) != Some(a)
            || items.last().map(|i| i.out_end()) != Some(b)
        {
            return nothing(" over the whole range");
        }
        // Inside the range only matched dub is found: a stretch the window
        // didn't match keeps what was there.
        if !items.iter().any(|i| matches!(i, edl::EdlItem::Dub { .. })) {
            return nothing("");
        }
        let op = EdlOp::ReplaceRange {
            out_start: a,
            out_end: b,
            items,
        };
        let mut after = sh::apply_all(&edl, std::slice::from_ref(&op)).map_err(|e| anyhow!(e))?;
        let mut ops = vec![op];
        let inside: Vec<SyncPoint> = f
            .sync_points
            .iter()
            .filter(|p| p.base_t >= start && p.base_t < end)
            .cloned()
            .collect();
        if !inside.is_empty() {
            let (e2, _) = sh::honour_points(&after, &inside, None);
            // The points' slips as ops on top of the replaced range.
            if e2 != after {
                let op2 = EdlOp::ReplaceRange {
                    out_start: a,
                    out_end: b,
                    items: e2.items.iter().filter_map(|i| i.clipped(a, b)).collect(),
                };
                after =
                    sh::apply_all(&after, std::slice::from_ref(&op2)).map_err(|e| anyhow!(e))?;
                ops.push(op2);
            }
        }
        let after_secs: Vec<sh::Section> = sh::sections(&after)
            .into_iter()
            .filter(|x| x.base_end > start && x.base_start < end)
            .collect();
        if after == edl {
            return Ok(json!({
                "track": fit,
                "changed": false,
                "words": format!("found the same sync in {}–{}: nothing changed", short_tc(start), short_tc(end)),
                "before": before,
                "after": after_secs,
            }));
        }
        let words = format!(
            "found again {}–{}: {}",
            short_tc(start),
            short_tc(end),
            after_secs
                .iter()
                .map(|x| x.words.clone())
                .collect::<Vec<_>>()
                .join(", then ")
        );
        let mut edits = f.sync_edits.clone();
        edits.push(SyncEdit {
            id: edits.iter().map(|e| e.id).max().unwrap_or(0) + 1,
            kind: "rematch".into(),
            words: words.clone(),
            point: None,
        });
        let track = Some(fit.clone());
        let mut all: Vec<Op> = ops
            .into_iter()
            .map(|edit| Op::Edit {
                edit,
                track: track.clone(),
            })
            .collect();
        all.push(Op::SetSync {
            track: fit.clone(),
            points: f.sync_points.clone(),
            edits,
        });
        self.stage(0.95, "accepting the range")?;
        let label = format!(
            "{}: {words}",
            crate::roles::track_name(self.project.state(), &fit)
        );
        self.apply_labeled(Op::Batch { ops: all }, Actor::User, &label)?;
        Ok(json!({
            "track": fit,
            "changed": true,
            "words": words,
            "before": before,
            "after": after_secs,
            "range": [a as f64 / rate, b as f64 / rate],
            "describe": tc(start),
        }))
    }
}
