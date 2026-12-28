//! Season mode on the [`Api`] (season file, episode matching,
//! templates, batch apply, dashboard), ad detection, provenance.

use std::path::PathBuf;
use std::sync::Arc;

use jobs::{JobOutput, JobSpec};
use project::{Actor, Op};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiEvent, ApiResult, Caller, lock, merge_settings};
use crate::ads::AdsOptions;
use crate::pipeline::Session;
use crate::season::{
    ApplyOptions, GroupRole, Season, SourceGroup, Template, add_episode_sources, apply_template,
};
use crate::types::*;

fn group_of(r: &GroupReq) -> ApiResult<SourceGroup> {
    let role = match r.role.as_deref().unwrap_or("extra") {
        "base" => GroupRole::Base,
        "extra" | "dub" | "subs" => GroupRole::Extra,
        x => {
            return Err(ApiError::Invalid(format!(
                "group role '{x}': use base or extra"
            )));
        }
    };
    if r.dir.is_none() && r.files.is_empty() {
        return Err(ApiError::Invalid(format!(
            "group '{}' needs a dir or files",
            r.name
        )));
    }
    Ok(SourceGroup {
        name: r.name.clone(),
        role,
        dir: r.dir.clone(),
        files: r.files.clone(),
        pattern: r.pattern.clone(),
    })
}

fn season_summary(s: &Season) -> Value {
    json!({
        "path": s.path,
        "name": s.name,
        "episodes_dir": s.episodes_dir(),
        "groups": s.groups,
        "episodes": s.episodes.iter().map(|e| json!({
            "id": e.id,
            "files": e.files.iter().map(|(g, f)| (g.clone(), json!({"path": f.path, "matched_by": f.matched_by}))).collect::<serde_json::Map<_, _>>(),
            "project": e.project,
            "project_exists": e.project.exists(),
            "ambiguities": e.ambiguities,
        })).collect::<Vec<_>>(),
        "unmatched": s.unmatched,
        "templates": s.templates.iter().map(|t| json!({"version": t.version, "from": t.from_episode, "created_at": t.created_at})).collect::<Vec<_>>(),
        "active_template": s.active_template,
    })
}

/// A readable summary of a template.
pub fn template_summary(t: &Template) -> Value {
    json!({
        "version": t.version,
        "from_episode": t.from_episode,
        "layout": t.layout.iter().map(|p| json!({
            "group": p.group,
            "kind": p.selector.kind,
            "lang": p.selector.lang,
            "codec": p.selector.codec,
            "title": p.selector.title,
            "nth": p.selector.nth,
            "treatment": p.treatment,
            "reference": p.reference.as_ref().map(|(g, s)| format!("{g} {:?} {} #{}", s.kind, s.lang, s.nth + 1)),
            "lang_out": p.entry.lang,
            // Flags come from the utp rules per episode; only the template
            // episode's rule-abiding choices are carried.
            "flags": (!p.flags.is_empty()).then_some(&p.flags),
            "vo_type": p.entry.vo_type,
            "source_label": p.entry.source_label,
            "studio": p.entry.studio,
            "sub_kind": p.entry.sub_kind,
            "sub_method": p.sub_method.as_ref().map(|m| m.name()),
        })).collect::<Vec<_>>(),
        "chapters": t.chapters,
        "structure": t.structure,
        "signatures": t.signatures.iter().map(|s| json!({"label": s.label, "category": s.category, "secs": s.secs, "items": s.items.len()})).collect::<Vec<_>>(),
        "fill": t.fill,
        "encode": t.encode,
        "naming": t.naming,
        "decisions": t.decisions,
        "thresholds": t.thresholds,
        "ads": t.ads,
        "notes": t.notes,
    })
}

impl Api {
    fn season(&self) -> ApiResult<Season> {
        let p = self.season_path().ok_or_else(|| {
            ApiError::Invalid("no season is open: season_create or season_open".into())
        })?;
        Ok(Season::open(&p)?)
    }

    fn set_season(&self, p: Option<PathBuf>) {
        *lock(&self.inner.season) = p;
    }

    // ------------------------------------------------------------ season

    pub fn season_create(&self, r: &SeasonCreateReq) -> ApiResult<Value> {
        let path = crate::pipeline::absolute(&r.path)?;
        let name = r.name.clone().unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "season".into())
        });
        let settings = merge_settings(project::Settings::default(), &r.settings);
        let mut s = Season::create(&path, &name, settings)?;
        for g in &r.groups {
            s.groups.push(group_of(g)?);
        }
        s.save()?;
        self.set_season(Some(path));
        let mut out = json!({});
        if r.match_now && !s.groups.is_empty() {
            out["match"] = self.episode_match(&EpisodeMatchReq::default())?;
            s = self.season()?;
        }
        out["season"] = season_summary(&s);
        Ok(out)
    }

    pub fn season_open(&self, r: &SeasonOpenReq) -> ApiResult<Value> {
        let path = crate::pipeline::absolute(&r.path)?;
        let s = Season::open(&path)?;
        self.set_season(Some(path));
        Ok(json!({ "season": season_summary(&s) }))
    }

    pub fn season_close(&self) -> ApiResult<Value> {
        self.set_season(None);
        Ok(json!({ "message": "season closed" }))
    }

    pub fn season_info(&self) -> ApiResult<Value> {
        Ok(json!({ "season": season_summary(&self.season()?) }))
    }

    /// Adds (or replaces, by name) a source group.
    pub fn season_add_group(&self, r: &GroupReq) -> ApiResult<Value> {
        let mut s = self.season()?;
        let g = group_of(r)?;
        s.groups.retain(|x| x.name != g.name);
        s.groups.push(g);
        s.save()?;
        Ok(json!({ "season": season_summary(&s) }))
    }

    /// Matches every group's files to episodes (`SxxEyy` in
    /// the name, then duration, then a chromaprint similarity).
    pub fn episode_match(&self, r: &EpisodeMatchReq) -> ApiResult<Value> {
        let mut s = self.season()?;
        for g in &r.groups {
            let g = group_of(g)?;
            s.groups.retain(|x| x.name != g.name);
            s.groups.push(g);
        }
        let cache = pcm::CacheDir::new(s.path.with_extension("dubseason.cache"))?;
        let prober = probe::Prober::new(crate::pipeline::tools_for(&s.settings), cache);
        let rep = s.match_episodes(&prober)?;
        Ok(json!({ "report": rep, "season": season_summary(&s) }))
    }

    /// Puts a file into an episode's group by hand; replies with the season
    /// as `season_info` does.
    pub fn episode_assign(&self, r: &EpisodeAssignReq) -> ApiResult<Value> {
        let mut s = self.season()?;
        s.assign(&r.file, &r.ep, r.group.as_deref())
            .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
        Ok(json!({ "season": season_summary(&s) }))
    }

    /// Opens an episode's project as the current project (creating it with
    /// the season settings and the episode's matched files when missing).
    pub fn episode_select(&self, c: &Caller, r: &EpisodeSelectReq) -> ApiResult<ProjectInfo> {
        let s = self.season()?;
        let ep = s
            .episode(&r.ep)
            .ok_or_else(|| ApiError::NotFound(format!("no episode '{}' in the season", r.ep)))?;
        // A new project gets the episode's matched files, base first (as
        // the template apply adds them), with the default tracks ticked. A
        // project that has sources is only opened; an empty one (made by an
        // older version) is filled the same way.
        let fresh = !ep.project.exists();
        if fresh && let Some(d) = ep.project.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut sess = if fresh {
            Session::create_as(&ep.project, s.settings.clone(), c.actor, c.batch.clone())?
        } else {
            let mut o = Session::open(&ep.project)?;
            o.actor = c.actor;
            o.batch = c.batch.clone();
            o
        };
        if sess.project.state().sources.is_empty() && !ep.files.is_empty() {
            add_episode_sources(&s, ep, &mut sess, true)?;
        }
        drop(sess);
        self.project_open(&ProjectOpenReq {
            path: ep.project.clone(),
        })
    }

    pub fn template_create(&self, r: &TemplateCreateReq) -> ApiResult<Value> {
        let mut s = self.season()?;
        let v = s.template_from(&r.from_ep)?;
        if r.detect_ads.is_some() || r.anime_mal.is_some() {
            let t = s
                .templates
                .iter_mut()
                .find(|t| t.version == v)
                .expect("just made");
            if let Some(d) = r.detect_ads {
                t.ads.detect = d;
            }
            if let Some(a) = r.anime_mal {
                t.ads.anime_mal = a;
            }
            s.save()?;
        }
        let t = s.template(Some(v)).expect("just made");
        Ok(json!({ "template": template_summary(t) }))
    }

    pub fn template_get(&self, r: &TemplateGetReq) -> ApiResult<Value> {
        let s = self.season()?;
        let t = s
            .template(r.version)
            .ok_or_else(|| ApiError::NotFound("no template yet: template_create".into()))?;
        Ok(
            json!({ "template": template_summary(t), "versions": s.templates.iter().map(|t| t.version).collect::<Vec<_>>(), "active": s.active_template }),
        )
    }

    /// One job per episode: sources → layout pattern → analysis →
    /// signatures / ads → template decisions → subtitle syncs → render
    /// plan; exceptions go to the dashboard.
    pub fn template_apply(&self, c: &Caller, r: &TemplateApplyReq) -> ApiResult<Vec<Value>> {
        let s = self.season()?;
        let t = s
            .template(r.version)
            .cloned()
            .ok_or_else(|| ApiError::NotFound("no template yet: template_create".into()))?;
        let eps: Vec<String> = if r.eps.is_empty() {
            s.episodes
                .iter()
                .filter(|e| e.id != t.from_episode)
                .map(|e| e.id.clone())
                .collect()
        } else {
            r.eps
                .iter()
                .map(|e| {
                    s.episode(e)
                        .map(|x| x.id.clone())
                        .ok_or_else(|| ApiError::NotFound(format!("no episode '{e}'")))
                })
                .collect::<ApiResult<_>>()?
        };
        let opts = ApplyOptions {
            force: r.force,
            detect_ads: r.detect_ads,
            layout_only: r.layout_only,
        };
        let season_path = s.path.clone();
        let mut out = Vec::new();
        for id in eps {
            let ep = s.episode(&id).cloned().expect("resolved");
            let mut spec = JobSpec::new("season_apply", format!("template v{} → {id}", t.version));
            spec.actor = c.actor.as_str().into();
            spec.exclusive = Some(ep.project.to_string_lossy().into_owned());
            let (t2, o2, sp, events) = (
                t.clone(),
                opts.clone(),
                season_path.clone(),
                self.inner.events.clone(),
            );
            let ep_project = ep.project.clone();
            let job = self.inner.jobs.submit(
                spec,
                Box::new(move |ctx| {
                    let pctx = ctx.clone();
                    let progress: crate::pipeline::ProgressFn =
                        Arc::new(move |f: f32, m: &str| pctx.progress(f, m));
                    let token = ctx.cancel_token().clone();
                    let run = || -> anyhow::Result<JobOutput> {
                        let season = Season::open(&sp)?;
                        let ep = season
                            .episode(&id)
                            .cloned()
                            .ok_or_else(|| anyhow::anyhow!("episode {id} vanished"))?;
                        let hook = |s: Session| {
                            s.with_cancel(token.clone()).with_progress(progress.clone())
                        };
                        let res = apply_template(&season, &ep, &t2, &o2, &hook)?;
                        let head = project::Project::open(&ep_project)?.head();
                        let _ = events.send(ApiEvent::Head {
                            project: ep_project.clone(),
                            head,
                        });
                        Ok(JobOutput {
                            result: serde_json::to_value(&res)?,
                            history_node_id: Some(head),
                        })
                    };
                    run().map_err(|e| format!("{e:#}"))
                }),
            );
            out.push(json!({ "episode": ep.id, "job_id": job, "project": ep.project }));
        }
        Ok(out)
    }

    /// The dashboard: one row per episode (status, exceptions, review,
    /// encode budget, QC, final sync).
    pub fn season_status(&self) -> ApiResult<Value> {
        let s = self.season()?;
        let rows = s.status();
        Ok(json!({
            "season": s.name,
            "path": s.path,
            "template": s.template(None).map(|t| t.version),
            "episodes": rows,
            "totals": {
                "episodes": rows.len(),
                "exceptions": rows.iter().map(|r| r.exceptions).sum::<usize>(),
                "ready": rows.iter().filter(|r| r.status == "ready").count(),
                "rendered": rows.iter().filter(|r| r.status == "rendered" || r.status == "muxed").count(),
            }
        }))
    }

    // ------------------------------------------------------------ ads

    pub(crate) fn ads_options(&self, s: &Session, r: &AdsDetectReq) -> AdsOptions {
        let mut o = AdsOptions {
            transcribe: r.transcribe.unwrap_or(true),
            residual: r.residual.unwrap_or(true),
            reference_vad: r.reference_vad.unwrap_or(true),
            whole_track: r.whole_track.unwrap_or(true),
            anime_mal: r.anime_mal,
            ..Default::default()
        };
        if let Some(m) = &r.model {
            o.model = m.clone();
        }
        if r.llm != Some(false) {
            o.llm = crate::classifier::setup();
        }
        if r.design_flags {
            o.extra_args.extend(
                [
                    "--ff_vocal_extract",
                    "mdx_kim2",
                    "--vad_method",
                    "pyannote_v3",
                    "--sentence",
                ]
                .map(String::from),
            );
        }
        // Season signatures when this project is an episode of the season.
        if r.signatures.unwrap_or(true)
            && let Ok(season) = self.season()
            && let Some(t) = season.template(None)
            && season
                .episodes
                .iter()
                .any(|e| e.project == s.project.path())
        {
            o.signatures = t.signatures.clone();
        }
        o
    }

    /// Ad detection (a job): alignment, transcripts, signatures and the
    /// residual detector; the result is one `SetAds` node.
    pub fn ads_detect(&self, c: &Caller, r: &AdsDetectReq) -> ApiResult<JobStarted> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        s.matchmap()?;
        let track = s.fit_id()?;
        let opts = self.ads_options(&s, r);
        let path = s.project.path().to_owned();
        drop(s);
        self.submit_at(
            path,
            c,
            "ads",
            format!("ad detection {track}"),
            Some(track),
            move |s| {
                // The dub only: subtitles are scanned by their own job.
                let rep = s.ads_detect(&opts)?;
                Ok(serde_json::to_value(&rep)?)
            },
        )
    }

    /// Whisper transcription of dub ranges (a job; text for classification
    /// only, cached; never subtitles).
    pub fn ads_transcribe(&self, c: &Caller, r: &AdsTranscribeReq) -> ApiResult<JobStarted> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let track = s.fit_id()?;
        let path = s.project.path().to_owned();
        let mut o = AdsOptions::default();
        if let Some(m) = &r.model {
            o.model = m.clone();
        }
        let ranges = r.ranges.clone();
        drop(s);
        self.submit_at(
            path,
            c,
            "transcribe",
            format!("transcribe {track}"),
            Some(format!("whisper:{track}")),
            move |s| {
                let (_r, d) = s.load_tracks()?;
                let sig = d.analysis_signal()?;
                let secs = (sig.data.len() as f64 + sig.lead_samples) / sig.rate as f64;
                let ranges = if ranges.is_empty() {
                    vec![(0.0, 90.0f64.min(secs)), ((secs - 150.0).max(0.0), secs)]
                } else {
                    ranges
                };
                let p = d
                    .preview_signal()
                    .ok_or_else(|| anyhow::anyhow!("no 48 kHz preview of the dub"))?;
                let pieces: Vec<(String, (f64, f64), Vec<f32>)> = ranges
                    .iter()
                    .map(|&(a, b)| ("dub".to_string(), (a, b), crate::ads::whisper_audio(&p, a, b)))
                    .collect();
                let (t, _, cached) = s.transcribe_packed(&pieces, crate::ads::WHISPER_RATE, &o)?;
                Ok(json!({
                    "cached": cached,
                    "run_secs": t.run_secs,
                    "pieces": t.pieces().into_iter().map(|(tag, span, tr)| json!({
                        "tag": tag, "span": span, "lines": tr.to_prompt_lines(),
                        "segments": tr.segments.iter().map(|g| {
                            let c = ads::classify(&g.text);
                            json!({"start": g.start, "end": g.end, "text": g.text, "category": c.category, "confidence": c.confidence})
                        }).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                    "prompt_resource": "dubfit://prompts/ad",
                }))
            },
        )
    }

    pub fn ads_candidates(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let f = s.fit()?;
        let items: Vec<Value> = f
            .review
            .iter()
            .filter(|i| i.kind == edl::ReviewKind::Ad)
            .map(|i| {
                json!({
                    "id": i.id, "message": i.message, "default": i.default_option,
                    "resolved": i.resolved, "options": i.option_names(),
                })
            })
            .collect();
        let fit = s.fit_id()?;
        let marks = self.corpus_marks(&self.ep_path(&r.ep)?);
        let corpus: serde_json::Map<String, Value> = marks
            .into_iter()
            .filter_map(|(k, m)| {
                let (f, id) = k.rsplit_once('#')?;
                (f == fit).then(|| (id.to_string(), json!(m)))
            })
            .collect();
        Ok(json!({
            "track": fit,
            "ads": f.ads,
            "review_items": items,
            "corpus": corpus,
        }))
    }

    /// Relabels a candidate (Claude after reading the `ad.txt` resource, or
    /// the user) and applies the action: a mute item is created when
    /// needed, an existing one resolved. One history node.
    pub fn ads_label(&self, c: &Caller, r: &AdsLabelReq) -> ApiResult<Value> {
        self.with_corpus(c, &r.ep, || self.ads_label_inner(c, r))
    }

    fn ads_label_inner(&self, c: &Caller, r: &AdsLabelReq) -> ApiResult<Value> {
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit()?.clone();
        let ads = fit
            .ads
            .clone()
            .ok_or_else(|| ApiError::Invalid("no ad detection yet: ads_detect".into()))?;
        self.label_candidate(c, &mut s, ads, r)
    }

    /// Relabels candidate `r.item` of `ads` and applies its action (a mute
    /// item when muted) as one history node — `ads_label`, and `ads_mark`
    /// with the candidate it adds.
    fn label_candidate(
        &self,
        c: &Caller,
        s: &mut Session,
        mut ads: project::AdsState,
        r: &AdsLabelReq,
    ) -> ApiResult<Value> {
        let fit = s.fit()?.clone();
        let cand = ads
            .candidates
            .iter()
            .find(|x| x.id == r.item)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("no ad candidate {}", r.item)))?;
        let category = r.category.clone().unwrap_or(cand.category.clone());
        let cat = ads::Category::parse(&category).ok_or_else(|| {
            ApiError::Invalid(format!(
                "category '{category}': use one of {}",
                ads::Category::ALL.map(|c| c.name()).join(", ")
            ))
        })?;
        let placement = match cand.placement.as_str() {
            "inserted" => ads::Placement::Inserted,
            "over_dialogue" => ads::Placement::OverDialogue,
            _ => ads::Placement::OverMatched,
        };
        let action = match &r.action {
            Some(a) => a.clone(),
            // "Not an ad" on an inserted span: kept, the span is a sync
            // question.
            None if placement == ads::Placement::Inserted && cat == ads::Category::None => {
                "keep".to_string()
            }
            None => {
                let d = ads::decide(
                    cat,
                    ads::Confidence::High,
                    placement,
                    cand.out_end - cand.out_start,
                    &ads::PolicyContext::default(),
                );
                match d.action {
                    ads::Action::Cut => "cut",
                    ads::Action::Mute => "mute",
                    ads::Action::Keep => "keep",
                }
                .to_string()
            }
        };
        let inserted_keep =
            placement == ads::Placement::Inserted && cat == ads::Category::None && action == "keep";
        if placement == ads::Placement::Inserted && action != "cut" && !inserted_keep {
            return Err(ApiError::Invalid(format!(
                "candidate {} has no counterpart in the base: it is always cut (the output follows the base)",
                r.item
            )));
        }
        if placement != ads::Placement::Inserted && action == "cut" {
            return Err(ApiError::Invalid(
                "a promo over matched content is muted or kept (cutting would desync the video)"
                    .into(),
            ));
        }
        let by = match c.actor {
            Actor::Mcp => "claude",
            _ => "user",
        };
        // Review items of the ads: existing ones plus a new mute item.
        let mut review: Vec<edl::ReviewItem> = fit
            .review
            .iter()
            .filter(|i| i.kind == edl::ReviewKind::Ad)
            .cloned()
            .collect();
        if let Some(id) = cand.review_item {
            if let Some(i) = review.iter_mut().find(|i| i.id == id) {
                i.resolved = Some(if action == "mute" { "mute" } else { "keep" }.into());
            }
        } else if action == "mute" {
            let (mut rt, mut dt) = s.load_tracks()?;
            let edl = s.edl()?.clone();
            // At the EDL's rate (a 44.1 kHz dub keeps its native rate).
            let pcms = s.pcms_for(&edl, &mut rt, &mut dt)?;
            let mut item = crate::ads::mute_item(&edl, &pcms, &cand)?;
            item.id = review.iter().map(|i| i.id).max().unwrap_or(0) + 1000;
            item.default_option = "mute".into();
            item.resolved = Some("mute".into());
            if let Some(x) = ads.candidates.iter_mut().find(|x| x.id == r.item) {
                x.review_item = Some(item.id);
            }
            review.push(item);
        }
        if let Some(x) = ads.candidates.iter_mut().find(|x| x.id == r.item) {
            if x.detected.is_none() && (x.category != category || x.by != by) {
                x.detected = Some((x.category.clone(), x.confidence.clone()));
            }
            x.category = category.clone();
            x.action = action.clone();
            x.by = by.into();
            x.review = false;
            if inserted_keep {
                x.rule = crate::ads::INSERTED_NOT_AD_RULE.into();
            }
            if let Some(re) = &r.reason {
                x.reason = re.clone();
            }
        }
        let track = Some(s.fit_id()?);
        let head = s.apply(Op::SetAds { ads, review, track }, Actor::User)?;
        self.emit_head(head);
        Ok(json!({
            "candidate": r.item, "category": category, "action": action, "by": by,
        }))
    }

    /// The fit's recognised speech for the editor's Text tab.
    pub fn speech_text(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        match s.speech_text()? {
            Some(t) => Ok(serde_json::to_value(t)?),
            None => Ok(json!({
                "track": s.fit_id()?,
                "lines": [],
                "missing": "No recognised speech yet: run ad detection on this track (it transcribes the whole track).",
            })),
        }
    }

    /// Marks an output range as an ad by hand: a `manual` candidate with
    /// the user's category, then labelled like `ads_label` (a mute item
    /// when muted; into the ad corpus). One history node.
    pub fn ads_mark(&self, c: &Caller, r: &AdsMarkReq) -> ApiResult<Value> {
        self.with_corpus(c, &r.ep, || {
            if r.category == "none" {
                return Err(ApiError::Invalid(
                    "category 'none' isn't an ad: pick the kind of ad".into(),
                ));
            }
            let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
            let fit = s.fit()?.clone();
            let mut ads = fit.ads.clone().unwrap_or(project::AdsState {
                candidates: vec![],
                transcript_key: None,
                notes: vec![],
                summary: String::new(),
                classifier: None,
                noise: vec![],
            });
            let id = ads.candidates.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            let mut cand = s
                .manual_ad_candidate(r.start, r.end, id)
                .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
            if c.actor == Actor::Mcp {
                cand.by = "claude".into();
            }
            ads.candidates.push(cand);
            self.label_candidate(
                c,
                &mut s,
                ads,
                &AdsLabelReq {
                    ep: r.ep.clone(),
                    track: r.track.clone(),
                    item: id,
                    category: Some(r.category.clone()),
                    action: r.action.clone(),
                    reason: Some("Marked as an ad by hand".into()),
                },
            )
        })
    }

    /// Marks a transcript stretch as recognition noise by hand: stored with
    /// the ads state; an ad candidate over it is cleared ("not an ad", its
    /// mute removed) in the same history node and nothing goes to the
    /// corpus. `noise: false` takes a hand mark back (a line with no
    /// Cyrillic letter stays noise by rule).
    pub fn ads_noise(&self, c: &Caller, r: &AdsNoiseReq) -> ApiResult<Value> {
        if r.dub_end <= r.dub_start || r.dub_end.is_nan() || r.dub_start.is_nan() {
            return Err(ApiError::Invalid("the line has no length".into()));
        }
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let fit = s.fit()?.clone();
        let mut ads = fit.ads.clone().ok_or_else(|| {
            ApiError::Invalid("no recognised speech yet: run ad detection on this track".into())
        })?;
        let (a, b) = (r.dub_start, r.dub_end);
        let mut review: Vec<edl::ReviewItem> = fit
            .review
            .iter()
            .filter(|i| i.kind == edl::ReviewKind::Ad)
            .cloned()
            .collect();
        let mut cleared = None;
        if r.noise {
            if crate::ads::in_noise(&ads.noise, a, b) {
                return Err(ApiError::Invalid(
                    "this line is recognition noise already".into(),
                ));
            }
            ads.noise.push((a, b));
            ads.noise.sort_by(|x, y| x.0.total_cmp(&y.0));
            if let Some(id) = crate::ads::candidate_over(&ads.candidates, a, b)
                && let Some(x) = ads.candidates.iter_mut().find(|x| x.id == id)
            {
                if x.detected.is_none() {
                    x.detected = Some((x.category.clone(), x.confidence.clone()));
                }
                x.category = "none".into();
                x.action = "keep".into();
                x.by = if c.actor == Actor::Mcp {
                    "claude"
                } else {
                    "user"
                }
                .into();
                x.review = false;
                x.reason = "recognition noise (marked by hand)".into();
                if let Some(ri) = x.review_item
                    && let Some(i) = review.iter_mut().find(|i| i.id == ri)
                    && i.option("keep").is_some()
                {
                    i.resolved = Some("keep".into());
                }
                cleared = Some(id);
            }
        } else {
            let left = crate::ads::without_noise(&ads.noise, a, b);
            if left.len() == ads.noise.len() {
                return Err(ApiError::Invalid(
                    "this line isn't marked as noise by hand (a line with no Cyrillic letter is noise by rule)".into(),
                ));
            }
            ads.noise = left;
        }
        let track = Some(s.fit_id()?);
        let label = format!(
            "{} {}–{}: {}",
            crate::roles::track_name(s.project.state(), &s.fit_id()?),
            crate::editor::short_tc(a),
            crate::editor::short_tc(b),
            if r.noise {
                "recognition noise"
            } else {
                "speech again (not noise)"
            }
        );
        let head = s.apply_labeled(Op::SetAds { ads, review, track }, Actor::User, &label)?;
        self.emit_head(head);
        Ok(json!({ "noise": r.noise, "cleared": cleared, "label": label }))
    }

    // ------------------------------------------------------------ provenance

    /// The provenance log of the fit's last render (written with every
    /// render; rebuilt when missing).
    pub fn provenance_get(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let p = s.provenance_get()?;
        Ok(serde_json::to_value(&p)?)
    }

    /// `dubfit://episode/{id}/transcript`: the ad-detection transcript
    /// (candidate spans only; text for classification, never subtitles).
    pub fn episode_transcript(&self, ep: &str) -> ApiResult<Value> {
        let e = Some(ep.to_string());
        let s = self.fit_session(None, &e, &None)?;
        match s.ads_transcript()? {
            Some(t) => Ok(json!({
                "model": t.model,
                "pieces": t.pieces().into_iter().map(|(tag, span, tr)| json!({
                    "tag": tag, "span": span, "lines": tr.to_prompt_lines(),
                })).collect::<Vec<_>>(),
                "prompt_resource": "dubfit://prompts/ad",
            })),
            None => Err(ApiError::NotFound(
                "no transcript yet: run ads_detect (or ads_transcribe)".into(),
            )),
        }
    }
}
