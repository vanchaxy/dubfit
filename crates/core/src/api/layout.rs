//! Layout on the [`Api`]: the track pool, the output layout, fitted tracks,
//! subtitle sync and speech timelines. Every layout change is one history
//! node (an `Op`).

use project::{
    Actor, ChapterChoice, OutputTrack, StreamKind, SubSyncMethod, TrackProps, Treatment,
    split_track_id,
};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller, parse_ratio};
use crate::pipeline::Session;
use crate::types::*;

/// A cue row in timeline time (container − the reference's delay).
fn timeline_row(mut r: crate::subedit::CueRow, delay: f64) -> crate::subedit::CueRow {
    r.start = r.start.map(|x| x - delay);
    r.end = r.end.map(|x| x - delay);
    r
}

fn props_of(r: &TrackPropsReq) -> TrackProps {
    let opt = |v: &Option<String>| v.as_ref().map(|x| (!x.is_empty()).then(|| x.clone()));
    TrackProps {
        lang: r.lang.clone(),
        title: opt(&r.title),
        default: r.default,
        forced: r.forced,
        commentary: r.commentary,
        vo_type: opt(&r.vo_type).map(|v| v.map(|x| x.to_uppercase())),
        source_label: opt(&r.source_label),
        studio: opt(&r.studio),
        sub_kind: opt(&r.sub_kind),
        translator: opt(&r.translator),
    }
}

fn treatment_of(name: &str, from: Option<&str>, codec: Option<&str>) -> ApiResult<Treatment> {
    Ok(match name {
        "pass_through" | "pass-through" | "copy" => Treatment::PassThrough,
        "fit" => Treatment::Fit,
        "sub_sync" | "sync" => Treatment::SubSync,
        "derived" => Treatment::Derived {
            from: from
                .ok_or_else(|| ApiError::Invalid("derived needs `from` (the fitted track)".into()))?
                .to_string(),
            codec: codec.unwrap_or("ac3").to_string(),
        },
        x => {
            return Err(ApiError::Invalid(format!(
                "treatment '{x}': pass_through, fit, sub_sync or derived"
            )));
        }
    })
}

/// A sub-sync method from its request.
pub(crate) fn method_of(r: &SubSyncReq) -> ApiResult<Option<SubSyncMethod>> {
    let Some(m) = r.method.as_deref() else {
        return Ok(None);
    };
    Ok(Some(match m {
        "auto" => SubSyncMethod::Auto,
        "pass_through" => SubSyncMethod::PassThrough,
        "follow" => SubSyncMethod::Follow {
            fit: r.reference.clone().ok_or_else(|| {
                ApiError::Invalid("follow needs `reference` (the fitted track)".into())
            })?,
        },
        "follow_speech" => SubSyncMethod::FollowSpeech {
            fit: r.reference.clone().ok_or_else(|| {
                ApiError::Invalid("follow_speech needs `reference` (the fitted track)".into())
            })?,
        },
        "base_subs" => SubSyncMethod::BaseSubs {
            reference: r.reference.clone(),
        },
        "speech" => SubSyncMethod::Speech {
            reference: r.reference.clone(),
        },
        "manual" => SubSyncMethod::Manual {
            offset_ms: r.offset_ms.unwrap_or(0.0),
            ratio: r.ratio.as_deref().map(parse_ratio).transpose()?,
        },
        x => {
            return Err(ApiError::Invalid(format!(
                "method '{x}': auto, pass_through, follow, follow_speech, base_subs, speech or manual"
            )));
        }
    }))
}

impl Api {
    fn layout_apply(&self, c: &Caller, op: project::Op) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let head = match crate::roles::op_label(s.project.state(), &op) {
            Some(l) => s.apply_labeled(op, Actor::User, &l)?,
            None => s.apply(op, Actor::User)?,
        };
        self.emit_head(head);
        drop(s);
        self.layout_get()
    }

    /// Every source and stream, with whether and how it is in the output.
    pub fn pool_list(&self) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let st = s.project.state();
        let sources: Vec<Value> = st
            .sources
            .iter()
            .map(|src| {
                let streams: Vec<Value> = src
                    .streams
                    .iter()
                    .flatten()
                    .map(|p| {
                        let id = project::track_id(src.id, p.index);
                        let out = st.layout_index(&id);
                        json!({
                            "track": id,
                            "kind": p.kind,
                            "codec": p.codec,
                            "lang": p.lang,
                            "lang_guess": p.lang_guess,
                            "title": p.title,
                            "default": p.default,
                            "forced": p.forced,
                            "channels": p.channels,
                            "bitrate_kbps": p.bitrate_kbps,
                            "delay_ms": p.delay_ms,
                            "included": out.is_some(),
                            "position": out,
                            "treatment": out.map(|i| st.layout[i].treatment.name()),
                        })
                    })
                    .collect();
                json!({
                    "id": src.id,
                    "path": src.path,
                    "kind": src.kind,
                    "base": st.base == Some(src.id),
                    "missing": !src.path.exists(),
                    "duration_secs": src.duration_secs,
                    "chapters": src.chapters,
                    "fonts": src.attachments.iter().filter(|a| a.font).count(),
                    "attachments": src.attachments.len(),
                    "streams": streams,
                })
            })
            .collect();
        Ok(json!({ "sources": sources, "base": st.base }))
    }

    /// The output layout with fits, sub-syncs, chapters and the layout's
    /// warnings.
    pub fn layout_get(&self) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let st = s.project.state();
        let tracks: Vec<Value> = st
            .layout
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut v = serde_json::to_value(t).unwrap_or(json!({}));
                v["position"] = json!(i);
                if let Some(f) = st.fits.get(&t.track) {
                    v["fit"] = json!({
                        "reference": f.reference,
                        "analysed": f.analysis.is_some(),
                        "edl_items": f.edl.as_ref().map_or(0, |e| e.items.len()),
                        "review_open": f.unresolved_review().count(),
                        "rendered": s.rendered_for(&t.track).ok().map(|r| r.output),
                    });
                }
                if let Some(x) = st.sub_syncs.get(&t.track) {
                    v["sub_sync"] = json!({
                        "method": x.method,
                        "result": x.result.as_ref().map(|r| json!({
                            "method": r.method,
                            "reference": r.reference,
                            "pieces": r.pieces.len(),
                            "confidence_before": r.confidence_before,
                            "confidence_after": r.confidence_after,
                            "review": r.review,
                        })),
                    });
                }
                if let Some((src, Some(p))) = st.pool_stream(&t.track) {
                    v["source"] = json!(src.file_name());
                    v["codec"] = json!(p.codec);
                    v["pool_title"] = json!(p.title);
                }
                v
            })
            .collect();
        let original = crate::pool::original_lang(st);
        Ok(json!({
            "tracks": tracks,
            "chapters": st.chapters,
            "default_reference": st.default_reference(original.as_deref()),
            "original_lang": original,
            "warnings": s.layout_check(),
        }))
    }

    pub fn source_add(&self, c: &Caller, r: &SourceAddReq) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let (id, head) = s.add_source(&r.path, r.auto_include)?;
        self.emit_head(head);
        Ok(json!({ "source": id, "layout": self.layout_get()? }))
    }

    /// A moved source found again: the file at `path` must have the same
    /// streams (kind and codec, in order) and the same duration (±0.5 s) as
    /// the one recorded; its tracks, fits and decisions stay.
    pub fn source_relink(&self, c: &Caller, r: &SourceRelinkReq) -> ApiResult<Value> {
        let path = crate::pipeline::absolute(std::path::Path::new(&r.path))?;
        if !path.is_file() {
            return Err(ApiError::NotFound(format!("no file {}", path.display())));
        }
        let s = self.session(c)?;
        let old = s
            .project
            .state()
            .source(r.id)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("no source {}", r.id)))?;
        let new = s.probe_source(r.id, &path)?;
        drop(s);
        if let Some(why) = crate::pool::relink_mismatch(&old, &new) {
            return Err(ApiError::Invalid(format!(
                "{} doesn't look like the moved file: {why}",
                path.display()
            )));
        }
        self.layout_apply(c, project::Op::RelinkSource { id: r.id, path })
    }

    pub fn source_remove(&self, c: &Caller, r: &SourceIdReq) -> ApiResult<Value> {
        self.layout_apply(c, project::Op::RemoveSource { id: r.id })
    }

    /// Makes a source the base and re-derives the defaults that depend on
    /// it (`Session::set_base`).
    pub fn base_set(&self, c: &Caller, r: &SourceIdReq) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let head = s.set_base(r.id)?;
        self.emit_head(head);
        drop(s);
        self.layout_get()
    }

    /// Ticks a pool track.
    pub fn layout_include(&self, c: &Caller, r: &LayoutIncludeReq) -> ApiResult<Value> {
        let s = self.session(c)?;
        let st = s.project.state();
        let (src, p) = st
            .pool_stream(&r.track)
            .ok_or_else(|| ApiError::NotFound(format!("no pool track {}", r.track)))?;
        let p = p.ok_or_else(|| ApiError::NotFound(format!("no stream {}", r.track)))?;
        let is_base = st.base == Some(src.id);
        let mut e: OutputTrack = crate::pool::default_entry(src, p, is_base);
        if let Some(t) = &r.treatment {
            e.treatment = treatment_of(t, None, None)?;
        }
        if e.treatment == Treatment::Fit && p.kind != StreamKind::Audio {
            return Err(ApiError::Invalid(format!(
                "{} is not audio: it cannot be fitted",
                r.track
            )));
        }
        props_of(&r.props).apply(&mut e);
        let reference = match (&e.treatment, &r.reference) {
            (Treatment::Fit, Some(x)) => Some(x.clone()),
            (Treatment::Fit, None) => {
                st.default_reference(crate::pool::original_lang(st).as_deref())
            }
            _ => None,
        };
        drop(s);
        self.layout_apply(
            c,
            project::Op::IncludeTrack {
                entry: e,
                at: r.at,
                reference,
            },
        )
    }

    /// Strips a track (its fit work is kept).
    pub fn layout_exclude(&self, c: &Caller, r: &TrackReq) -> ApiResult<Value> {
        self.layout_apply(
            c,
            project::Op::ExcludeTrack {
                track: r.track.clone(),
            },
        )
    }

    pub fn layout_move(&self, c: &Caller, r: &LayoutMoveReq) -> ApiResult<Value> {
        self.layout_apply(
            c,
            project::Op::MoveTrack {
                track: r.track.clone(),
                to: r.to,
            },
        )
    }

    /// Reorders the whole layout (drag & drop).
    pub fn layout_order(&self, c: &Caller, r: &LayoutOrderReq) -> ApiResult<Value> {
        let s = self.session(c)?;
        let cur = &s.project.state().layout;
        let mut a: Vec<&String> = cur.iter().map(|t| &t.track).collect();
        let mut b: Vec<&String> = r.tracks.iter().collect();
        a.sort();
        b.sort();
        if a != b {
            return Err(ApiError::Invalid(
                "`tracks` must list exactly the layout's tracks".into(),
            ));
        }
        let layout = r
            .tracks
            .iter()
            .map(|t| {
                cur.iter()
                    .find(|x| &x.track == t)
                    .cloned()
                    .expect("checked")
            })
            .collect();
        drop(s);
        self.layout_apply(c, project::Op::SetLayout { layout })
    }

    pub fn layout_props(&self, c: &Caller, r: &LayoutPropsReq) -> ApiResult<Value> {
        let props = props_of(&r.props);
        if props.is_empty() {
            return Err(ApiError::Invalid("no properties given".into()));
        }
        self.layout_apply(
            c,
            project::Op::SetTrackProps {
                track: r.track.clone(),
                props,
            },
        )
    }

    pub fn layout_treatment(&self, c: &Caller, r: &LayoutTreatmentReq) -> ApiResult<Value> {
        let t = treatment_of(&r.treatment, r.from.as_deref(), r.codec.as_deref())?;
        self.layout_apply(
            c,
            project::Op::SetTreatment {
                track: r.track.clone(),
                treatment: t,
            },
        )
    }

    pub fn layout_reference(&self, c: &Caller, r: &LayoutReferenceReq) -> ApiResult<Value> {
        self.layout_apply(
            c,
            project::Op::SetReference {
                track: r.track.clone(),
                reference: r.reference.clone(),
            },
        )
    }

    pub fn layout_chapters(&self, c: &Caller, r: &LayoutChaptersReq) -> ApiResult<Value> {
        let chapters = match r.from.as_str() {
            "base" => ChapterChoice::Base,
            "none" => ChapterChoice::None,
            x => ChapterChoice::Source {
                source: x
                    .trim_start_matches('#')
                    .parse()
                    .map_err(|_| ApiError::Invalid("chapters: base, none or a source id".into()))?,
            },
        };
        self.layout_apply(c, project::Op::SetChapters { chapters })
    }

    /// Auto-arrange per the utp rules (one node).
    pub fn layout_auto_arrange(&self, c: &Caller) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let head = s.auto_arrange()?;
        self.emit_head(head);
        drop(s);
        self.layout_get()
    }

    /// Every fitted track: reference, analysis, review, render.
    pub fn fits_list(&self) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let st = s.project.state();
        let active = st.active_fit_ids();
        let v: Vec<Value> = st
            .fit_ids()
            .into_iter()
            .map(|id| {
                let f = &st.fits[&id];
                json!({
                    "track": id,
                    "in_layout": active.contains(&id),
                    "default": st.default_fit_id().as_ref() == Some(&id),
                    "reference": f.reference,
                    "analysis": f.analysis.as_ref().map(|a| a.summary.clone()),
                    "residuals_ms": f.analysis.as_ref().map(|a| a.residuals.iter().map(|r| r.error_ms).collect::<Vec<_>>()),
                    "edl_items": f.edl.as_ref().map_or(0, |e| e.items.len()),
                    "review_open": f.unresolved_review().count(),
                    "rendered": s.rendered_for(&id).ok().map(|r| r.output),
                })
            })
            .collect();
        Ok(json!({ "fits": v }))
    }

    /// Sets a subtitle track's sync method (one node; drops the result).
    /// A speech method on a Forced (signs) track is refused.
    fn refuse_forced_speech(&self, track: &str, m: Option<&SubSyncMethod>) -> ApiResult<()> {
        if !matches!(
            m,
            Some(SubSyncMethod::Speech { .. }) | Some(SubSyncMethod::FollowSpeech { .. })
        ) {
            return Ok(());
        }
        let s = Session::open(&self.path()?)?;
        match crate::subsync::forced_speech_refusal(s.project.state(), track) {
            Some(w) => Err(ApiError::Invalid(w)),
            None => Ok(()),
        }
    }

    pub fn subsync_set(&self, c: &Caller, r: &SubSyncReq) -> ApiResult<Value> {
        let m = method_of(r)?.ok_or_else(|| ApiError::Invalid("`method` is required".into()))?;
        self.refuse_forced_speech(&r.track, Some(&m))?;
        if let Some(f) = m.linked_fit() {
            let s = Session::open(&self.path()?)?;
            if !s.project.state().fits.contains_key(f) {
                return Err(ApiError::Invalid(format!(
                    "{f} is not a fitted audio track: subtitles follow a track with the Fit role (a kept track has no edits to follow)"
                )));
            }
        }
        self.layout_apply(
            c,
            project::Op::SetSubSync {
                track: r.track.clone(),
                method: m,
            },
        )
    }

    /// Runs a subtitle sync (a job: whisper can take minutes); the result
    /// is accepted as one node.
    pub fn subsync_run(&self, c: &Caller, r: &SubSyncReq) -> ApiResult<JobStarted> {
        let m = method_of(r)?;
        self.refuse_forced_speech(&r.track, m.as_ref())?;
        let s = self.session(c)?;
        let (_, p) = s
            .project
            .state()
            .pool_stream(&r.track)
            .ok_or_else(|| ApiError::NotFound(format!("no pool track {}", r.track)))?;
        if p.is_none_or(|p| p.kind != StreamKind::Subtitles) {
            return Err(ApiError::Invalid(format!(
                "{} is not a subtitle track",
                r.track
            )));
        }
        // Following audio that isn't analysed yet: its analysis syncs these
        // subtitles when it finishes.
        let follow = match &m {
            Some(project::SubSyncMethod::Follow { fit })
            | Some(project::SubSyncMethod::FollowSpeech { fit }) => s
                .project
                .state()
                .fits
                .get(fit)
                .is_some_and(|f| f.edl.is_none())
                .then(|| fit.clone()),
            Some(_) => None,
            None => crate::subsync::waits_for_fit(s.project.state(), &r.track),
        };
        if let Some(fit) = follow {
            return Err(ApiError::Invalid(format!(
                "{} follows {}, which isn't analysed yet: its analysis syncs these subtitles when it finishes",
                crate::roles::track_name(s.project.state(), &r.track),
                crate::roles::track_name(s.project.state(), &fit)
            )));
        }
        drop(s);
        let track = r.track.clone();
        self.submit(
            c,
            "subsync",
            format!("subtitle sync {track}"),
            Some(format!("subs:{track}")),
            move |s| {
                s.stage(0.0, "subtitle sync")?;
                let (rep, _) = s.sub_sync_run(&track, m)?;
                Ok(serde_json::to_value(&rep)?)
            },
        )
        .map(|mut j| {
            j.message = format!("{}; the result is accepted as one history node", j.message);
            j
        })
    }

    /// Computes a sync without recording it (dry run, synchronous).
    pub fn subsync_preview(&self, r: &SubSyncReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let m = method_of(r)?.unwrap_or_else(|| {
            s.project
                .state()
                .sub_syncs
                .get(&r.track)
                .map(|x| x.method.clone())
                .unwrap_or(SubSyncMethod::Auto)
        });
        Ok(serde_json::to_value(s.sub_sync_compute(&r.track, &m)?)?)
    }

    pub fn subsync_get(&self, r: &TrackReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let st = s.project.state();
        let x = st.sub_syncs.get(&r.track);
        let m = x.map(|x| x.method.clone()).unwrap_or(SubSyncMethod::Auto);
        Ok(json!({
            "track": r.track,
            "method": m,
            "resolved_method": s.resolve_sub_method(&r.track, &m).ok().map(|m| m.name()),
            "result": x.and_then(|x| x.result.clone()),
        }))
    }

    /// Cue times of a subtitle pool track (the editor's cue lanes), mapped
    /// through its sync and hand edits; `rows`: every cue with its number,
    /// timeline times (container − `delay`), text and checks.
    pub fn subtitle_cues(&self, r: &TrackReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let cues = s.track_cues(&r.track)?;
        let map = s.sub_time_map(&r.track).ok().flatten();
        let mapped: Option<Vec<(f64, f64)>> = map.as_ref().map(|m| {
            cues.iter()
                .filter_map(|&(a, b)| m.map_span(a, b).map(|(x, y, _)| (x, y)))
                .collect()
        });
        let text = s.track_text_cues(&r.track)?;
        let delay = s.sub_view_delay();
        let mut rows = crate::subedit::cue_rows(&text, map.as_ref());
        s.overlay_cue_texts(&r.track, &mut rows);
        let rows: Vec<_> = rows.into_iter().map(|x| timeline_row(x, delay)).collect();
        Ok(json!({
            "track": r.track,
            "cues": cues,
            "mapped": mapped,
            "delay": delay,
            "follows": s.sub_follows(&r.track),
            "rows": rows,
        }))
    }

    /// A hand edit of a subtitle track: with `preview` only what it would
    /// do, else one history node (undo reverts it).
    pub fn subtitle_edit(&self, c: &Caller, r: &SubEditReq) -> ApiResult<Value> {
        use crate::subedit::EditSpec;
        let mut s = self.session(c)?;
        let need = |v: Option<f64>, n: &str| {
            v.ok_or_else(|| ApiError::Invalid(format!("{} needs `{n}`", r.action)))
        };
        let cue = |v: Option<usize>, n: &str| {
            v.ok_or_else(|| ApiError::Invalid(format!("{} needs `{n}`", r.action)))
        };
        if r.action == "clear" {
            let n = s
                .project
                .state()
                .sub_syncs
                .get(&r.track)
                .map_or(0, |x| x.edits.len());
            if r.preview || n == 0 {
                return Ok(
                    json!({ "track": r.track, "action": "clear", "edits": n, "preview": r.preview }),
                );
            }
            let label = format!("Removed {n} hand edit(s) of the subtitles");
            let head = s.apply_labeled(
                project::Op::ClearSubEdits {
                    track: r.track.clone(),
                },
                Actor::User,
                &label,
            )?;
            self.emit_head(head);
            return Ok(
                json!({ "track": r.track, "action": "clear", "edits": n, "label": label, "node": head }),
            );
        }
        if r.action == "text" || r.action == "original" {
            return self.cue_text_edit(&mut s, r);
        }
        if r.action == "delete" || r.action == "restore" {
            return self.cue_delete(&mut s, r);
        }
        let d = s.sub_view_delay();
        let spec = match r.action.as_str() {
            "shift" => EditSpec::Shift {
                delta: need(r.delta, "delta")?,
                from: r.from.map(|x| x + d),
                to: r.to.map(|x| x + d),
            },
            "section" => EditSpec::Section {
                delta: need(r.delta, "delta")?,
                from: need(r.from, "from")? + d,
                to: need(r.to, "to")? + d,
            },
            "move_cue" => EditSpec::MoveCue {
                n: cue(r.cue, "cue")?,
                delta: need(r.delta, "delta")?,
            },
            "drop_cue" => EditSpec::DropCue {
                n: cue(r.cue, "cue")?,
            },
            "two_point" => EditSpec::TwoPoint {
                a: cue(r.a_cue, "a_cue")?,
                a_at: need(r.a_at, "a_at")? + d,
                b: cue(r.b_cue, "b_cue")?,
                b_at: need(r.b_at, "b_at")? + d,
            },
            x => {
                return Err(ApiError::Invalid(format!(
                    "action '{x}': shift, section, move_cue, drop_cue, two_point, clear, text, original, delete or restore"
                )));
            }
        };
        let (edit, after, moved) = s
            .sub_edit_plan(&r.track, &spec)
            .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
        let count = |k: &str| {
            after
                .iter()
                .filter(|x| x.flags.iter().any(|f| f.kind == k))
                .count()
        };
        let flags = json!({
            "cut": count("cut"), "dropped": count("dropped"), "jump": count("jump"),
            "overlap": count("overlap"), "order": count("order"),
        });
        let mut out = json!({
            "track": r.track,
            "action": r.action,
            "edit": edit,
            "label": edit.label,
            "moved": moved,
            "flags": flags,
            "preview": r.preview,
            "note": "subtitle edits never re-encode audio",
        });
        if r.preview {
            // The suggested positions of the cues it moves (timeline time).
            let cur = s.sub_rows(&r.track).map(|x| x.0).unwrap_or_default();
            let rows: Vec<_> = after
                .into_iter()
                .zip(cur.iter())
                .filter(|(a, b)| match (a.start, b.start) {
                    (Some(x), Some(y)) => (x - y).abs() > 0.001,
                    (x, y) => x.is_some() != y.is_some(),
                })
                .map(|(a, _)| timeline_row(a, d))
                .take(2000)
                .collect();
            out["rows"] = json!(rows);
            return Ok(out);
        }
        let label = edit.label.clone();
        let head = s.apply_labeled(
            project::Op::SubEdit {
                track: r.track.clone(),
                edit,
            },
            Actor::User,
            &label,
        )?;
        self.emit_head(head);
        out["node"] = json!(head);
        Ok(out)
    }

    /// `subtitle_edit` `text` / `original`: one cue's text, its tags kept;
    /// one history node, or with `preview` only what it would read.
    fn cue_text_edit(&self, s: &mut Session, r: &SubEditReq) -> ApiResult<Value> {
        let n = r
            .cue
            .ok_or_else(|| ApiError::Invalid(format!("{} needs `cue`", r.action)))?;
        let text = match r.action.as_str() {
            "text" => Some(r.text.as_deref().ok_or_else(|| {
                ApiError::Invalid("text needs `text` (what the cue should read)".into())
            })?),
            _ => None,
        };
        let plan = s
            .cue_text_plan(&r.track, n, text)
            .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
        let short = |t: &str| {
            let one = t.replace('\n', " / ");
            if one.chars().count() > 40 {
                format!("{}…", one.chars().take(39).collect::<String>())
            } else {
                one
            }
        };
        let label = match &plan.edit {
            Some(_) => format!("Cue {n}: text \"{}\"", short(&plan.after)),
            None => format!("Cue {n}: back to its original text"),
        };
        let mut out = json!({
            "track": r.track,
            "action": r.action,
            "cue": n,
            "before": plan.before,
            "text": plan.after,
            "raw": plan.raw,
            "tags_kept": plan.tags,
            "edited": plan.edit.is_some(),
            "unchanged": plan.unchanged,
            "label": label,
            "preview": r.preview,
            "note": "only the text changes: its times, style and tags stay",
        });
        if r.preview || plan.unchanged {
            return Ok(out);
        }
        let head = s.apply_labeled(
            project::Op::SetCueText {
                track: r.track.clone(),
                cue: n,
                text: plan.edit,
            },
            Actor::User,
            &label,
        )?;
        self.emit_head(head);
        out["node"] = json!(head);
        Ok(out)
    }

    /// `subtitle_edit` `delete` / `restore`: cues deleted from the
    /// output (or back), kept by cue; one history node, or with `preview`
    /// only what it would do.
    fn cue_delete(&self, s: &mut Session, r: &SubEditReq) -> ApiResult<Value> {
        let mut ns: Vec<usize> = r.cue.into_iter().collect();
        ns.extend(r.cues.iter().flatten().copied());
        ns.sort_unstable();
        ns.dedup();
        if ns.is_empty() {
            return Err(ApiError::Invalid(format!(
                "{} needs `cue` or `cues`",
                r.action
            )));
        }
        let short = |t: &str| {
            let one = t.replace('\n', " / ");
            if one.chars().count() > 40 {
                format!("{}…", one.chars().take(39).collect::<String>())
            } else {
                one
            }
        };
        let (op, label, texts) = if r.action == "delete" {
            let plan = s
                .cue_delete_plan(&r.track, &ns)
                .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
            let label = match plan.cues.as_slice() {
                [(n, _, t)] => format!("Deleted cue {n} \"{}\"", short(t)),
                v => format!("Deleted {} cues", v.len()),
            };
            let texts: Vec<Value> = plan
                .cues
                .iter()
                .map(|(n, _, t)| json!({ "cue": n, "text": t }))
                .collect();
            let op = project::Op::DeleteCues {
                track: r.track.clone(),
                cues: plan.cues.into_iter().map(|(n, k, _)| (n, k)).collect(),
            };
            (op, label, texts)
        } else {
            let done = s.deleted_cues(&r.track);
            let mut texts = Vec::new();
            for n in &ns {
                let k = done.get(n).ok_or_else(|| {
                    ApiError::Invalid(format!("cue {n} of {} is not deleted", r.track))
                })?;
                texts.push(json!({ "cue": n, "text": k.original }));
            }
            let label = match ns.as_slice() {
                [n] => format!("Restored cue {n}"),
                v => format!("Restored {} cues", v.len()),
            };
            let op = project::Op::RestoreCues {
                track: r.track.clone(),
                cues: ns.clone(),
            };
            (op, label, texts)
        };
        let mut out = json!({
            "track": r.track,
            "action": r.action,
            "cues": texts,
            "label": label,
            "preview": r.preview,
            "note": "kept by cue: a new sync or a timing edit keeps it; the mux leaves the cue out",
        });
        if r.preview {
            return Ok(out);
        }
        let head = s.apply_labeled(op, Actor::User, &label)?;
        self.emit_head(head);
        out["node"] = json!(head);
        Ok(out)
    }

    /// The checks of a subtitle track: cues cut by removed audio,
    /// dropped, overlapping or out of order after sync and edits; per
    /// section offset and confidence; fonts; hand edits; the linked audio.
    pub fn subtitle_checks(&self, r: &TrackReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let mut c = s.sub_checks(&r.track)?;
        let d = s.sub_view_delay();
        for x in &mut c.sections {
            x.start -= d;
            x.end -= d;
        }
        c.flagged = c.flagged.into_iter().map(|x| timeline_row(x, d)).collect();
        Ok(serde_json::to_value(c)?)
    }

    /// Runs (or reads from the cache) the whisper speech timeline of an
    /// audio pool track (a job). Timings only.
    pub fn speech_timeline(&self, c: &Caller, r: &TrackReq) -> ApiResult<JobStarted> {
        let track = r.track.clone();
        split_track_id(&track).ok_or_else(|| ApiError::Invalid(format!("bad track id {track}")))?;
        self.submit(
            c,
            "speech",
            format!("speech timeline {track}"),
            Some(format!("speech:{track}")),
            move |s| {
                s.stage(0.0, "whisper (timings only)")?;
                let (tl, cached) = s.speech_timeline(&track)?;
                Ok(json!({
                    "track": track,
                    "cached": cached,
                    "model": tl.model,
                    "language": tl.language,
                    "segments": tl.segments.len(),
                    "words": tl.word_count(),
                    "speech_secs": tl.speech_secs(),
                    "whisper_secs": tl.run_secs,
                    "intervals": tl.intervals(0.15),
                }))
            },
        )
    }
}
