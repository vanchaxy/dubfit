//! The pipeline session behind [`crate::Api`] (import → analyze → review →
//! plan → render → QC). One `Session` = one open project file + tools +
//! cache. The `Api` opens one per call or per job (each with its own SQLite
//! connection; `Project::apply_in` always lands on the file's HEAD).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use edl::{DeriveOptions, Edl, EdlOp, derive};
use encode::{
    Calibration, DeewEncoder, Eac3toDtsEncoder, EncodeParams, Encoder, FakeEncoder,
    FfmpegEsDecoder, QaacEncoder, TargetCodec,
};
use patch::{
    FilePcm, GainParams, OutputModel, PcmSource, PlaceParams, estimate_gain, place_fill_boundaries,
};
use pcm::CacheDir;
use probe::Prober;
use project::{Actor, Analysis, NodeId, Op, Project, Settings, Sources};
use qc::{QcReport, Status};
use render::{Plan, RenderSettings, Unit};
use serde::{Deserialize, Serialize};
use sync::{MatchMap, StreamSel, SyncParams, Track, analyze_cached_with, load_track};
use tools::{CancelToken, ToolId, ToolSettings, Tools};

/// Stage progress callback: (fraction 0..1, message).
pub type ProgressFn = std::sync::Arc<dyn Fn(f32, &str) + Send + Sync>;

pub struct Session {
    pub project: Project,
    pub tools: Tools,
    pub cache: CacheDir,
    /// Who the ops of this session are recorded as. `Mcp` overrides the
    /// per-op default (`User`/`Auto`); `User` keeps it.
    pub actor: Actor,
    /// History batch the ops of this session belong to.
    pub batch: Option<String>,
    /// The fitted track this session works on; `None` = the
    /// project's default fit.
    pub fit: Option<String>,
    pub(crate) progress: Option<ProgressFn>,
    /// How the next `analyze_full` runs.
    pub sync_run: SyncRun,
}

/// Options of one sync run beyond the analysis' own.
#[derive(Debug, Clone, Default)]
pub struct SyncRun {
    /// Match against this base track; its `SetReference` is recorded in the
    /// same history node as the analysis.
    pub reference: Option<String>,
    /// The wider search (13 bits, 6 s).
    pub wide: bool,
    /// Reset: the fit's sync points and hand sync changes are dropped in
    /// the same node and not honoured.
    pub reset: bool,
    /// A new sync tolerance for the project, recorded in the same node as
    /// the analysis.
    pub tolerance: Option<f64>,
}

/// Facts saved next to a rendered output (`<out>.render.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderRecord {
    pub output: PathBuf,
    pub history_node: i64,
    pub encoder: String,
    pub encoder_notes: Vec<String>,
    pub calibration: Calibration,
    pub params: EncodeParams,
    pub plan: Plan,
    pub patches: Vec<render::PatchRecord>,
    pub joins_with_diffs: usize,
    pub auto_bridges: Vec<i64>,
    /// Per render round: the joins QC failed (before auto-bridging).
    pub rounds: Vec<String>,
    pub render_secs: f64,
    pub ref_container_delay_secs: f64,
}

pub fn tools_for(settings: &Settings) -> Tools {
    let mut s = match &settings.video_tools {
        Some(v) => ToolSettings::video_tools_layout(v),
        None => ToolSettings::default(),
    };
    if let Some(d) = &settings.tools_dir {
        s.tools_dir = Some(d.clone());
    }
    // Per-tool overrides from Settings → Tools win over the
    // `video_tools` layout; unknown names are ignored.
    for (name, p) in &settings.tool_overrides {
        if let Some(t) = ToolId::from_name(name) {
            s.overrides.insert(t, p.clone());
        }
    }
    for (env, t) in [
        ("DUBFIT_FFMPEG", ToolId::Ffmpeg),
        ("DUBFIT_FFPROBE", ToolId::Ffprobe),
        ("DUBFIT_QAAC", ToolId::Qaac),
        ("DUBFIT_DEEW", ToolId::Deew),
    ] {
        if let Some(p) = std::env::var_os(env) {
            s.overrides.insert(t, p.into());
        }
    }
    Tools::new(s)
}

/// A loaded dub elementary stream.
pub struct DubStream {
    pub path: PathBuf,
    pub data: Vec<u8>,
    pub index: bitstream::FrameIndex,
    pub params: EncodeParams,
}

/// The intended-output inputs (preview PCM with leads).
pub struct Pcms {
    pub dub: FilePcm,
    pub reference: FilePcm,
}

pub(crate) fn take_pcm(t: &mut Track) -> Result<FilePcm> {
    let p = t
        .preview
        .take()
        .ok_or_else(|| anyhow!("{}: no 48 kHz preview PCM", t.info.label))?;
    // A non-48 kHz track's preview is still addressed on its 48 kHz grid
    // (stream time × 48000, lead in preview samples): fine for references
    // and for variable-speed EDLs, which run at 48 kHz. Same-fps
    // dubs need the native grid; `model_dub_pcm` and `OutputModel` check.
    Ok(FilePcm::new(p, t.preview_lead.round() as i64))
}

/// [`Session::tail_explanation`] over a fit's review items.
pub fn tail_explanation_of<'a>(
    review: impl IntoIterator<Item = &'a edl::ReviewItem>,
) -> Option<String> {
    review.into_iter().find_map(|r| {
        if !r.tail {
            return None;
        }
        let (o, how) = match r.resolved.as_deref() {
            Some(o) => (o, "resolved as"),
            None => (r.default_option.as_str(), "left at its default"),
        };
        (!matches!(o, "fill" | "silence" | "keep_silence"))
            .then(|| format!("review #{} {how} '{o}'", r.id))
    })
}

/// The outro decision a render used, for the QC duration line: `ending:
/// <option> <chosen|default> <secs>`, where the seconds are what the ending
/// adds (silence or the original's fill) or, for `keep` and `cut`, how much
/// shorter than the video the track ends. None without an outro decision.
pub fn tail_ending_of<'a>(
    review: impl IntoIterator<Item = &'a edl::ReviewItem>,
    rate: u32,
) -> Option<String> {
    let r = review.into_iter().find(|r| r.tail)?;
    let (name, who) = match r.resolved.as_deref() {
        Some(o) => (o, "chosen"),
        None => (r.default_option.as_str(), "default"),
    };
    let o = r.option(name)?;
    let sum = |f: fn(&edl::EdlItem) -> bool| -> i64 {
        o.items.iter().filter(|x| f(x)).map(|x| x.len()).sum()
    };
    let n = match name {
        "keep_silence" | "silence" => sum(|x| matches!(x, edl::EdlItem::Silence { .. })),
        "fill" => sum(|x| matches!(x, edl::EdlItem::Fill { .. })),
        _ => r.out_end - r.out_start - sum(|_| true),
    };
    Some(format!(
        "ending: {name} {who} {:.3} s",
        n.max(0) as f64 / rate.max(1) as f64
    ))
}

/// The duration check with the outro decision named.
pub fn with_ending(mut c: qc::Check, ending: Option<String>) -> qc::Check {
    if let Some(e) = ending {
        c.message.push_str("; ");
        c.message.push_str(&e);
    }
    c
}

/// The render refusal when AAC output needs qaac and it is not set up.
pub const QAAC_MISSING: &str = "The AAC encoder (qaac) is not set up, so this track can't be encoded (qaac also needs Apple's CoreAudio files next to it). Set it up in Settings → Tools.";

impl Session {
    /// Why the output may end before the reference: the outro decision
    /// that keeps the dub's end or ends at the last match (resolved, or its
    /// default when the render took the defaults). Fill and silence choices
    /// reach the reference end, so they explain nothing. Every render path's
    /// duration check uses this.
    pub fn tail_explanation(&self) -> Result<Option<String>> {
        Ok(tail_explanation_of(self.fit()?.review.iter()))
    }

    /// [`tail_ending_of`] for the selected fit (review items count samples
    /// at its edit list's rate).
    pub fn tail_ending(&self) -> Result<Option<String>> {
        let f = self.fit()?;
        let rate = f.edl.as_ref().map_or(48_000, |e| e.rate);
        Ok(tail_ending_of(f.review.iter(), rate))
    }

    pub fn create(path: &Path, settings: Settings) -> Result<Self> {
        Self::create_as(path, settings, Actor::User, None)
    }

    /// Creates the project; the settings node is recorded as `actor` in
    /// `batch`.
    pub fn create_as(
        path: &Path,
        settings: Settings,
        actor: Actor,
        batch: Option<String>,
    ) -> Result<Self> {
        let path = &absolute(path)?;
        // A new project has the default sync tolerance unless given one;
        // older projects read 20 ms.
        let mut settings = settings;
        settings
            .sync_tolerance_ms
            .get_or_insert(edl::predict::DEFAULT_SYNC_TOLERANCE_MS);
        let project = Project::create(path)?;
        let mut s = Self::with_project(project)?;
        s.actor = actor;
        s.batch = batch;
        s.apply(Op::SetSettings { settings }, Actor::User)?;
        s.tools = tools_for(&s.project.state().settings);
        Ok(s)
    }

    /// Records `op` (actor: `Mcp` when the session is an MCP one, else
    /// `default`), in the session's batch.
    pub fn apply(&mut self, op: Op, default: Actor) -> Result<NodeId> {
        let actor = if self.actor == Actor::Mcp {
            Actor::Mcp
        } else {
            default
        };
        let what = op_name(&op);
        let n = self
            .project
            .apply_in(op, actor, None, self.batch.as_deref())?;
        tracing::debug!(target: "project", "saved history node {n} ({what}, {})", actor.as_str());
        Ok(n)
    }

    /// [`Session::apply`] with a plain-language label on the history node.
    pub fn apply_labeled(&mut self, op: Op, default: Actor, label: &str) -> Result<NodeId> {
        let actor = if self.actor == Actor::Mcp {
            Actor::Mcp
        } else {
            default
        };
        let what = op_name(&op);
        let n = self
            .project
            .apply_in(op, actor, Some(label), self.batch.as_deref())?;
        tracing::debug!(target: "project", "saved history node {n} ({what}: {label}, {})", actor.as_str());
        Ok(n)
    }

    /// Cancellation for every subprocess this session starts.
    pub fn with_cancel(mut self, token: CancelToken) -> Self {
        self.tools = self.tools.clone().with_cancel(token);
        self
    }

    pub fn with_progress(mut self, f: ProgressFn) -> Self {
        self.progress = Some(f);
        self
    }

    /// Reports stage progress; fails when the job was cancelled, so long
    /// in-process stages (sync analysis) stop at the next stage boundary.
    pub fn stage(&self, fraction: f32, message: &str) -> Result<()> {
        if self.tools.cancel_token().is_some_and(|t| t.is_cancelled()) {
            bail!("cancelled");
        }
        if let Some(p) = &self.progress {
            p(fraction, message);
        }
        Ok(())
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::with_project(Project::open(&absolute(path)?)?)
    }

    /// Opens a project only to look at it: read only, nothing migrated or
    /// written, no cache folder made. Every op on it fails.
    pub fn read_only(path: &Path) -> std::result::Result<Self, project::ProjectError> {
        let project = Project::open_read_only(path)?;
        let tools = tools_for(&project.state().settings);
        let cache = CacheDir::existing(project.cache_dir());
        Ok(Self {
            project,
            tools,
            cache,
            actor: Actor::User,
            batch: None,
            fit: None,
            progress: None,
            sync_run: SyncRun::default(),
        })
    }

    fn with_project(project: Project) -> Result<Self> {
        let tools = tools_for(&project.state().settings);
        let cache = CacheDir::new(project.cache_dir())?;
        Ok(Self {
            project,
            tools,
            cache,
            actor: Actor::User,
            batch: None,
            fit: None,
            progress: None,
            sync_run: SyncRun::default(),
        })
    }

    /// Selects the fitted track (`None`/empty = the default fit). Fails when
    /// the track is not fitted.
    pub fn select_fit(&mut self, track: Option<&str>) -> Result<String> {
        let id = self.project.state().fit_id(track)?;
        self.fit = Some(id.clone());
        Ok(id)
    }

    /// The selected fit's track id.
    pub fn fit_id(&self) -> Result<String> {
        Ok(self.project.state().fit_id(self.fit.as_deref())?)
    }

    /// The selected fit.
    pub fn fit(&self) -> Result<&project::Fit> {
        let id = self.fit_id()?;
        Ok(&self.project.state().fits[&id])
    }

    /// The selected fit's accepted analysis.
    pub fn analysis(&self) -> Option<&Analysis> {
        self.fit().ok().and_then(|f| f.analysis.as_ref())
    }

    /// A project meta key of the selected fit (`output`, `force_bridges`).
    /// The default fit of a migrated project still finds its old key.
    pub(crate) fn fit_meta(&self, key: &str) -> Result<Option<String>> {
        self.fit_meta_for(&self.fit_id()?, key)
    }

    pub(crate) fn fit_meta_for(&self, id: &str, key: &str) -> Result<Option<String>> {
        if let Some(v) = self.project.meta(&format!("{key}:{id}"))? {
            return Ok(Some(v));
        }
        // A migrated project's single fit keeps its schema-2 meta key.
        if self.project.state().fits.len() == 1 && self.project.state().fits.contains_key(id) {
            return Ok(self.project.meta(key)?);
        }
        Ok(None)
    }

    /// Records what the fit's render was made from: the edit list's
    /// fingerprint and the history head, so a later change to the edit list
    /// makes the render "changed since".
    pub(crate) fn record_render_inputs(&self, edl: &Edl) -> Result<()> {
        self.set_fit_meta("render_edl", &edl_fingerprint(edl))?;
        self.set_fit_meta("render_node", &self.project.head().to_string())?;
        Ok(())
    }

    pub(crate) fn set_fit_meta(&self, key: &str, value: &str) -> Result<()> {
        let id = self.fit_id()?;
        self.project.set_meta(&format!("{key}:{id}"), value)?;
        Ok(())
    }

    /// The fit-op track to record: always explicit.
    pub(crate) fn fit_track(&self) -> Result<Option<String>> {
        Ok(Some(self.fit_id()?))
    }

    pub fn prober(&self) -> Prober {
        Prober::new(self.tools.clone(), self.cache.clone())
    }

    /// Base / reference / dub of the selected fit.
    pub(crate) fn sources(&self) -> Result<Sources> {
        let id = self
            .project
            .state()
            .fit_id(self.fit.as_deref())
            .map_err(|_| anyhow!("no fitted track yet: run `dubfit import` or add sources"))?;
        let mut src = self
            .project
            .state()
            .fit_sources(&id)
            .ok_or_else(|| anyhow!("fitted track {id}: its source or reference is missing"))?;
        if let Some(r) = &self.sync_run.reference {
            src.reference = self
                .project
                .state()
                .stream_ref(r)
                .ok_or_else(|| anyhow!("no base track {r}"))?;
        }
        Ok(src)
    }

    pub(crate) fn edl(&self) -> Result<&Edl> {
        self.fit()?
            .edl
            .as_ref()
            .ok_or_else(|| anyhow!("no EDL yet: run `dubfit analyze`"))
    }

    pub fn load_tracks(&self) -> Result<(Track, Track)> {
        let s = self.sources()?;
        let prober = self.prober();
        let r = load_track(
            &prober,
            &s.reference.path,
            &StreamSel::parse(&s.reference.stream),
            "ref",
            true,
        )?;
        let d = load_track(
            &prober,
            &s.dub.path,
            &StreamSel::parse(&s.dub.stream),
            "dub",
            true,
        )?;
        Ok((r, d))
    }

    pub fn matchmap(&self) -> Result<MatchMap> {
        let key = &self
            .analysis()
            .ok_or_else(|| anyhow!("no analysis yet: run `dubfit analyze`"))?
            .matchmap_key;
        let a = self
            .project
            .artifact(key)?
            .ok_or_else(|| anyhow!("MatchMap artifact {key} missing"))?;
        let mut m: MatchMap = serde_json::from_slice(&std::fs::read(&a.path)?)?;
        m.upgrade();
        Ok(m)
    }

    /// Sync analysis → derived EDL with placed boundaries and estimated
    /// gains, accepted as one `Auto` op.
    pub fn analyze(&mut self) -> Result<String> {
        self.analyze_with(None)
    }

    /// As [`analyze`](Self::analyze); `ratio` confirms a retime ratio
    /// (required for a non-standard speed).
    pub fn analyze_with(&mut self, ratio: Option<(i64, i64)>) -> Result<String> {
        self.analyze_opts(ratio, edl::SpeedStrategy::Auto)
    }

    /// As [`analyze_with`](Self::analyze_with); `strategy` overrides the
    /// whole-track / patches choice of a variable-speed map.
    pub fn analyze_opts(
        &mut self,
        ratio: Option<(i64, i64)>,
        strategy: edl::SpeedStrategy,
    ) -> Result<String> {
        self.analyze_full(ratio, strategy, None)
    }

    /// As [`analyze_opts`](Self::analyze_opts); `drift` picks the plan of
    /// a small constant drift (frame copy or full retime). `None` keeps the
    /// fit's last choice and limit.
    pub fn analyze_full(
        &mut self,
        ratio: Option<(i64, i64)>,
        strategy: edl::SpeedStrategy,
        drift: Option<edl::DriftOptions>,
    ) -> Result<String> {
        // The drift plan's limit is the project's sync tolerance.
        let tolerance = self
            .sync_run
            .tolerance
            .unwrap_or_else(|| self.project.state().settings.sync_tolerance());
        let mut drift = drift.unwrap_or_else(|| {
            self.analysis()
                .and_then(|a| a.drift.as_deref())
                .map(|p| edl::DriftOptions {
                    choice: p.choice,
                    sync_limit_ms: p.limit_ms,
                })
                .unwrap_or_default()
        });
        drift.sync_limit_ms = tolerance.max(0.5);
        self.stage(0.0, "decoding reference and dub")?;
        let (mut r, mut d) = self.load_tracks()?;
        let run = self.sync_run.clone();
        let points: Vec<project::SyncPoint> = if run.reset {
            vec![]
        } else {
            self.fit()?.sync_points.clone()
        };
        let mut params = SyncParams::default();
        if run.wide {
            params = params.wide();
        }
        // Sync points are fixed anchors of the match: output time is the
        // reference's stream-frame time.
        params.fixed = points.iter().map(|p| (p.file_t, p.base_t)).collect();
        self.stage(0.3, "sync analysis")?;
        // The matcher's own steps: "sync analysis · anchors" …
        let report = self.progress.clone();
        let step = move |what: &'static str| {
            let f = match what {
                "fingerprints" => 0.32,
                "anchors" => 0.45,
                _ => 0.6,
            };
            if let Some(p) = &report {
                p(f, &format!("sync analysis · {what}"));
            }
        };
        let (map, cached) = analyze_cached_with(&self.cache, &r, &d, &params, &step)?;
        self.stage(0.7, "deriving the EDL, placing fills, estimating gains")?;
        let name = sync::matchmap_cache_name(&r, &d, &params);
        let path = self.cache.path("sync", &name)?;
        let key = format!("matchmap:{name}");
        self.project.put_artifact(&project::Artifact {
            key: key.clone(),
            kind: "matchmap".into(),
            path,
            inputs_hash: Some(format!("{}+{}", r.source.hash.key(), d.source.hash.key())),
        })?;
        let channels = d
            .preview
            .as_ref()
            .map(|p| p.channels() as u16)
            .ok_or_else(|| anyhow!("dub preview missing"))?;
        let mut opts = DeriveOptions::for_map_with_ratio(&map, channels, ratio)?;
        opts.speed_strategy = strategy;
        // A small constant drift: frame copy next to the full retime.
        let small = edl::drift::frame_copy_eligible(&map, &opts)
            && (ratio.is_none() || drift.choice == edl::DriftChoice::FrameCopy);
        let mut drift_plans: Option<edl::DriftPlans> = None;
        let mut fc_model: Option<edl::FrameCopyModel> = None;
        let mut derived = if small {
            let full = derive(&map, &opts)?;
            let (fc, mut model) = edl::drift::derive_frame_copy(&map, &opts, drift.limit_ms())?;
            if let Ok(dub) = self.dub_stream() {
                let settings = self.render_settings(dub.index.codec, &[]);
                if let Ok(p) = render::plan(&fc.edl, dub.index.units.len() as i64, &settings, 0.0) {
                    model.plan.reencoded_secs = Some(p.budget.reencoded_secs);
                    model.plan.percent = Some(p.budget.percent);
                }
            }
            let mut p = edl::drift::plans(&map, &model, opts.retime.unwrap_or((1, 1)), &drift);
            p.retime.worst_ms = full.max_abs_residual_ms();
            let pick_fc = p.is_frame_copy();
            drift_plans = Some(p);
            if pick_fc {
                fc_model = Some(model);
                fc
            } else {
                full
            }
        } else {
            derive(&map, &opts)?
        };
        let pcms = self.pcms_for(&derived.edl, &mut r, &mut d)?;
        let mut notes = derived.notes.clone();
        // Edges of speed review items stay where derived: resolving one
        // splices its exact range, so a moved edge would leave a sliver of
        // the old mapping.
        let protect: Vec<i64> = derived
            .review
            .iter()
            .filter(|i| i.kind == edl::ReviewKind::Speed)
            .flat_map(|i| [i.out_start, i.out_end])
            .collect();
        // A same-fps fit of a non-48 kHz dub (e.g. 44.1 kHz AAC) is a pure
        // frame copy: its 48 kHz preview does not match the EDL grid, so
        // fill placement and gains are left out (a fill there must be
        // rendered as a whole-track encode, `--speed-strategy whole`).
        let pcm_ok = pcms.dub.rate() == derived.edl.rate;
        if !pcm_ok {
            notes.push(format!(
                "dub at {} Hz: frame-copy fit; fill placement and gain estimation skipped",
                derived.edl.rate
            ));
        }
        if pcm_ok {
            notes.extend(auto_fill_protected(
                &mut derived.edl,
                &pcms,
                None,
                &protect,
            )?);
            notes.extend(place_speed(&mut derived.edl, &pcms, &protect)?);
            if let Some(m) = fc_model.as_mut() {
                notes.extend(crate::drift::place_frame_fixes(
                    &mut derived.edl,
                    &mut derived.review,
                    m,
                    &pcms.dub,
                ));
            }
        }
        if let (Some(p), Some(m)) = (drift_plans.as_mut(), fc_model.as_ref()) {
            let (re, pct) = (p.frame_copy.reencoded_secs, p.frame_copy.percent);
            p.frame_copy = m.plan.clone();
            p.frame_copy.reencoded_secs = re;
            p.frame_copy.percent = pct;
        }
        if let Some(p) = &drift_plans {
            notes.push(p.summary());
            notes.push(p.reason.clone());
        }
        // Act-break pauses: fills on black frames of the base.
        let pauses = match self.sources() {
            Ok(src) if !crate::pauses::pause_candidates(&derived.edl).is_empty() => {
                if !self.tools.is_available(ToolId::Ffmpeg) {
                    notes.push("ffmpeg missing: act-break pauses not checked".into());
                    vec![]
                } else {
                    match crate::pauses::detect(
                        &self.tools,
                        &src.base,
                        &derived.edl,
                        map.reference.container_delay_secs,
                    ) {
                        Ok(p) => p,
                        Err(e) => {
                            notes.push(format!("act-break pauses not checked: {e:#}"));
                            vec![]
                        }
                    }
                }
            }
            _ => vec![],
        };
        if !pauses.is_empty() {
            notes.push(format!(
                "{} act-break pause(s) on black frames, filled from the original: {}",
                pauses.len(),
                pauses
                    .iter()
                    .map(|p| format!("{:.1} s ({:.1} s)", p.start_secs, p.end_secs - p.start_secs))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        // Fills inside review alternatives get the same treatment.
        for item in derived.review.iter_mut().filter(|_| pcm_ok) {
            for o in &mut item.options {
                if o.items.iter().any(|i| i.is_ref()) {
                    let mut e = derived.edl.clone();
                    let b = if item.tail { None } else { Some(item.out_end) };
                    if e.replace_range(item.out_start, b, &o.items).is_ok() {
                        let _ = auto_fill(&mut e, &pcms, Some((item.out_start, b)))?;
                        o.items = e
                            .items
                            .iter()
                            .filter(|i| {
                                i.out_start() >= item.out_start
                                    && b.is_none_or(|b| i.out_end() <= b)
                            })
                            .cloned()
                            .collect();
                    }
                }
            }
        }
        // The start / end check of this dub (`ends`): sound in its result
        // where its reference is silent.
        let ends = if pcm_ok {
            self.stage(0.9, "checking the start and end")?;
            match crate::editor::ends_of_fit(&derived.edl, &pcms.dub, &pcms.reference) {
                Ok(v) => Some(v),
                Err(e) => {
                    notes.push(format!("start and end not checked: {e:#}"));
                    None
                }
            }
        } else {
            None
        };
        // Sync points the match still disagrees with are applied on the
        // derived list.
        if !points.is_empty() {
            let n = derived.edl.frame_samples.max(1) as i64;
            let dub = &pcms.dub;
            let quiet = |lo: i64, hi: i64, level: i64| -> Option<i64> {
                crate::drift::quiet_points(dub, n, derived.edl.rate, lo, hi, level)
                    .first()
                    .map(|p| p.0)
            };
            let q: Option<crate::synchand::Quiet<'_>> = if pcm_ok { Some(&quiet) } else { None };
            let (e, pn) = crate::synchand::honour_points(&derived.edl, &points, q);
            derived.edl = e;
            notes.extend(pn);
        }
        if run.wide {
            notes.push(format!(
                "wide search: coarse match threshold {} bits, Stage B radius {} s",
                sync::WIDE_MAX_BIT_ERROR,
                sync::WIDE_SEARCH_SECS
            ));
        }
        // The start / end findings as moments.
        if let Some(v) = &ends {
            let next = derived.review.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            derived
                .review
                .extend(crate::editor::sting_items(&derived.edl, v, next));
        }
        // The predicted final sync and its suggestions.
        self.stage(0.92, crate::predict::STAGE)?;
        let predicted = match self.predict_edl(&derived.edl, &r, &d, tolerance, fc_model.is_some())
        {
            Ok(p) => {
                let next = derived.review.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                derived.review.extend(crate::predict::step_items(
                    &derived.edl,
                    &p,
                    tolerance,
                    next,
                ));
                notes.push(format!("predicted sync: {}", p.words(tolerance)));
                Some(p)
            }
            Err(e) => {
                notes.push(format!("predicted sync not measured: {e:#}"));
                None
            }
        };
        let mut summary = describe_map(&map, cached);
        if let Some(p) = &drift_plans {
            summary.push_str(&format!("\n{}", p.summary()));
        }
        let pause_keys: Vec<String> = pauses.iter().map(|p| p.key.clone()).collect();
        let analysis = Analysis {
            matchmap_key: key,
            summary: summary.clone(),
            residuals: derived.residuals.clone(),
            notes: notes.clone(),
            ref_container_delay_secs: map.reference.container_delay_secs,
            drift: drift_plans.map(Box::new),
            pauses,
            ends,
            predicted,
        };
        let n_review = derived.review.len();
        self.stage(0.95, "accepting the derived EDL")?;
        let track = self.fit_track()?;
        let accept = Op::AcceptAnalysis {
            analysis,
            edl: derived.edl.clone(),
            review: derived.review,
            track: track.clone(),
        };
        // Another base track or a reset: recorded with the analysis as one
        // history node.
        let mut first = Vec::new();
        if let (Some(r), Some(t)) = (&run.reference, &track)
            && self.fit()?.reference != *r
        {
            first.push(Op::SetReference {
                track: t.clone(),
                reference: r.clone(),
            });
        }
        if let Some(x) = run.tolerance
            && self.project.state().settings.sync_tolerance_ms != Some(x)
        {
            let mut settings = self.project.state().settings.clone();
            settings.sync_tolerance_ms = Some(x);
            first.push(Op::SetSettings { settings });
        }
        if run.reset
            && let Some(t) = &track
        {
            first.push(Op::SetSync {
                track: t.clone(),
                points: vec![],
                edits: vec![],
            });
        }
        if first.is_empty() {
            self.apply(accept, Actor::Auto)?;
        } else {
            first.push(accept);
            self.apply(Op::Batch { ops: first }, Actor::Auto)?;
        }
        if !pause_keys.is_empty() {
            self.confirm_pauses(&pause_keys)?;
        }
        let mut out = summary;
        out.push_str(&format!(
            "\nresiduals: {}\n",
            derived
                .residuals
                .iter()
                .map(|r| format!("seg {} {:+.3} ms", r.segment, r.error_ms))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        for n in &notes {
            out.push_str(&format!("note: {n}\n"));
        }
        out.push_str(&format!("EDL:\n{}", derived.edl.describe()));
        out.push_str(&format!("{n_review} review item(s)\n"));
        Ok(out)
    }

    /// Confirms the act-break pauses as one Auto node: the fill
    /// decision, or the open review item over it (its `fill` option).
    pub fn confirm_pauses(&mut self, keys: &[String]) -> Result<()> {
        let fit = self.fit_id()?;
        let f = self.fit()?.clone();
        let mut ops = Vec::new();
        for k in keys {
            let span = k
                .strip_prefix("fill@")
                .and_then(|x| x.split_once('-'))
                .and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.parse::<i64>().ok()?)));
            let item = span.and_then(|(a, b)| {
                f.review.iter().find(|r| {
                    r.resolved.is_none()
                        && r.option("fill").is_some()
                        && r.out_start < b
                        && r.out_end > a
                })
            });
            match item {
                Some(r) => ops.push(Op::ResolveReview {
                    item: r.id,
                    option: "fill".into(),
                    track: Some(fit.clone()),
                }),
                None => ops.push(Op::SetDecision {
                    track: fit.clone(),
                    key: k.clone(),
                    state: Some("confirmed".into()),
                }),
            }
        }
        self.apply(Op::Batch { ops }, Actor::Auto)?;
        Ok(())
    }

    /// Resolves a review item (its alternatives already carry estimated
    /// fill gains from `analyze`).
    pub fn resolve(&mut self, id: u32, option: &str) -> Result<String> {
        let track = self.fit_track()?;
        self.apply(
            Op::ResolveReview {
                item: id,
                option: option.into(),
                track,
            },
            Actor::User,
        )?;
        let mut placed = String::new();
        // A speed segment resolved as `resample`: its edges are new
        // speed joins; place them on quiet points (one Auto node).
        let item = self.fit()?.review.iter().find(|i| i.id == id).cloned();
        if let Some(it) = item
            && it.kind == edl::ReviewKind::Speed
            && option == "resample"
        {
            let mut edl = self.edl()?.clone();
            let (mut r, mut d) = self.load_tracks()?;
            let pcms = self.pcms_for(&edl, &mut r, &mut d)?;
            // Only this item's edges move, and only where no other
            // unresolved speed item shares the edge.
            let open_edges: Vec<i64> = self
                .fit()?
                .review
                .iter()
                .filter(|i| i.id != id && i.kind == edl::ReviewKind::Speed && i.resolved.is_none())
                .flat_map(|i| [i.out_start, i.out_end])
                .collect();
            let others: Vec<i64> = edl
                .boundaries()
                .into_iter()
                .filter(|b| (*b != it.out_start && *b != it.out_end) || open_edges.contains(b))
                .collect();
            let before = edl.clone();
            let notes = place_speed(&mut edl, &pcms, &others)?;
            if edl != before {
                let track = self.fit_track()?;
                let ops: Vec<Op> = moves_between(&before, &edl)
                    .into_iter()
                    .map(|edit| Op::Edit {
                        edit,
                        track: track.clone(),
                    })
                    .collect();
                self.apply(Op::Batch { ops }, Actor::Auto)?;
                for n in notes {
                    placed.push_str(&format!("note: {n}\n"));
                }
            }
        }
        Ok(format!(
            "review #{id} resolved as '{option}'\n{placed}{}",
            self.edl()?.describe()
        ))
    }

    pub fn edit(&mut self, op: EdlOp) -> Result<String> {
        let track = self.fit_track()?;
        self.apply(Op::Edit { edit: op, track }, Actor::User)?;
        Ok(self.edl()?.describe())
    }

    pub fn dub_stream(&self) -> Result<DubStream> {
        let s = self.sources()?;
        let prober = self.prober();
        let src = prober.probe(&s.dub.path)?;
        let sel = StreamSel::parse(&s.dub.stream);
        let idx = match sel {
            StreamSel::Index(i) => i,
            StreamSel::Lang(l) => src
                .info
                .audio_streams()
                .find(|x| x.lang.as_deref() == Some(l.as_str()))
                .map(|x| x.index)
                .ok_or_else(|| anyhow!("no dub stream {l}"))?,
            StreamSel::First => src
                .info
                .audio_streams()
                .next()
                .map(|x| x.index)
                .ok_or_else(|| anyhow!("no audio in the dub"))?,
        };
        let dm = prober.demux_audio(&src, idx)?;
        let data = std::fs::read(&dm.path)?;
        let index = bitstream::scan(&data)?;
        let params = EncodeParams::from_index(&index)?;
        Ok(DubStream {
            path: dm.path,
            data,
            index,
            params,
        })
    }

    pub(crate) fn render_settings(&self, codec: bitstream::Codec, force: &[i64]) -> RenderSettings {
        let mut s = RenderSettings::for_codec(codec);
        if let Some(b) = self.project.state().settings.bridges {
            s.bridges = b;
        }
        s.force_bridges = force.to_vec();
        s
    }

    fn worst_residual(&self) -> f64 {
        self.analysis()
            .map(|a| {
                a.residuals
                    .iter()
                    .map(|r| r.error_ms)
                    .fold(0.0f64, |m, e| if e.abs() > m.abs() { e } else { m })
            })
            .unwrap_or(0.0)
    }

    pub fn saved_force_bridges(&self) -> Vec<i64> {
        self.fit_meta("force_bridges")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// The render plan for the current EDL.
    pub fn plan(&self, dub: &DubStream, force: &[i64]) -> Result<Plan> {
        let edl = self.edl()?;
        let settings = self.render_settings(dub.index.codec, force);
        Ok(render::plan(
            edl,
            dub.index.units.len() as i64,
            &settings,
            self.worst_residual(),
        )?)
    }

    /// Picks the encoder. A missing real encoder is an error that names it;
    /// the stand-in is used only when the project asks for it.
    pub fn encoder(&self, dub: &DubStream) -> Result<(Box<dyn Encoder>, Vec<String>)> {
        let notes = Vec::new();
        let choice = self.project.state().settings.encoder.clone();
        let fake =
            |p: &Path| -> Result<Box<dyn Encoder>> { Ok(Box::new(FakeEncoder::from_file(p, 0)?)) };
        let enc: Box<dyn Encoder> = match (choice.as_deref(), dub.params.codec) {
            (Some("fake"), _) => fake(&dub.path)?,
            (Some(s), _) if s.starts_with("fake:") => fake(Path::new(&s[5..]))?,
            (Some("qaac") | None, TargetCodec::Aac) => {
                // Never a silent stand-in: a missing encoder blocks.
                if !self.tools.is_available(ToolId::Qaac) {
                    bail!("{}", QAAC_MISSING);
                }
                Box::new(QaacEncoder::new(self.tools.clone()))
            }
            (Some("deew") | None, TargetCodec::Ac3 | TargetCodec::Eac3) => {
                if !self.tools.is_available(ToolId::Deew) {
                    bail!(
                        "Dolby encoder not set up — needed for AC-3/E-AC-3 output. \
                         Set it up in Settings → Tools (or the deew override; `--encoder fake` for a plumbing run)"
                    );
                }
                Box::new(
                    DeewEncoder::new(self.tools.clone())
                        .with_temp_dir(self.cache.root().join("deew-temp")),
                )
            }
            (Some("eac3to") | None, TargetCodec::Dts) => {
                Box::new(Eac3toDtsEncoder::new(self.tools.clone()))
            }
            (Some(s), c) => bail!("encoder '{s}' cannot encode {c:?}"),
        };
        Ok((enc, notes))
    }

    pub fn default_output(&self, dub: &DubStream) -> PathBuf {
        self.fitted_output_path(dub.params.codec.extension())
    }

    /// `<project>.fitted.<ext>` for the default fit, else
    /// `<project>.fitted-<source>_<stream>.<ext>`.
    pub fn fitted_output_path(&self, ext: &str) -> PathBuf {
        let p = self.project.path();
        let stem = p.file_stem().unwrap_or_default().to_string_lossy();
        let st = self.project.state();
        let id = self.fit_id().ok();
        let tag = match id {
            Some(id) if st.fits.len() > 1 && st.default_fit_id().as_ref() != Some(&id) => {
                format!("fitted-{}", id.replace(':', "_"))
            }
            _ => "fitted".to_string(),
        };
        p.with_file_name(format!("{stem}.{tag}.{ext}"))
    }

    pub fn ensure_resolved(&self) -> Result<()> {
        let open: Vec<String> = self
            .fit()?
            .unresolved_review()
            // A start / end moment never blocks a render: its default plays
            // the dub as derived.
            .filter(|r| r.kind != edl::ReviewKind::Sting)
            .map(|r| {
                format!(
                    "  #{} {} (options: {}; default {})",
                    r.id,
                    r.message,
                    r.option_names().join(", "),
                    r.default_option
                )
            })
            .collect();
        if !open.is_empty() {
            bail!(
                "{} unresolved review item(s); resolve with `dubfit review resolve <id> <option>`:\n{}",
                open.len(),
                open.join("\n")
            );
        }
        Ok(())
    }

    /// Renders (approval given by the caller), with QC and the auto-bridge
    /// loop. Returns the record and the final QC report.
    pub fn render(
        &mut self,
        out: Option<PathBuf>,
        with_qc: bool,
        with_sync: bool,
    ) -> Result<(RenderRecord, Option<QcReport>)> {
        self.ensure_resolved()?;
        let dub = self.dub_stream()?;
        let (enc, mut notes) = self.encoder(&dub)?;
        let dec = FfmpegEsDecoder::new(self.tools.clone());
        // Calibration runs for its check and its cache; the delay itself is
        // loaded again where the render needs it.
        match encode::calibrate(enc.as_ref(), &dub.params, &dec, &self.cache) {
            Ok(_) => {}
            Err(e) if enc.name() == "qaac" => {
                notes.push(format!(
                    "qaac failed to run ({e}): FALLING BACK TO THE FAKE ENCODER"
                ));
                return self.render_with(
                    Box::new(FakeEncoder::from_file(&dub.path, 0)?),
                    &dub,
                    notes,
                    out,
                    with_qc,
                    with_sync,
                );
            }
            Err(e) => return Err(e.into()),
        }
        self.render_with(enc, &dub, notes, out, with_qc, with_sync)
    }

    fn render_with(
        &mut self,
        enc: Box<dyn Encoder>,
        dub: &DubStream,
        notes: Vec<String>,
        out: Option<PathBuf>,
        with_qc: bool,
        with_sync: bool,
    ) -> Result<(RenderRecord, Option<QcReport>)> {
        let dec = FfmpegEsDecoder::new(self.tools.clone());
        let cal = encode::calibrate(enc.as_ref(), &dub.params, &dec, &self.cache)?;
        let out_path = match out {
            Some(o) => absolute(&o)?,
            None => self.default_output(dub),
        };
        let (mut r, mut d) = self.load_tracks()?;
        let edl = self.edl()?.clone();
        let pcms = self.pcms_for(&edl, &mut r, &mut d)?;
        // Tempo parts of speed patches: `sox tempo` renders first.
        let (tempo_pcm, _) = fps::prepare_tempo(
            &edl,
            &pcms.dub,
            &self.sources()?.dub.path.to_string_lossy(),
            &self.tools,
            &fps::tempo_dir(&self.cache)?,
        )?;
        // A non-48 kHz dub (44.1 kHz AAC) can only be frame-copied here:
        // nothing may be re-encoded from its PCM model.
        let native_ok = pcms.dub.rate() == edl.rate;
        let silent = |ch: usize| patch::VecPcm {
            channels: ch,
            rate: edl.rate,
            lead: 0,
            data: vec![],
        };
        let (sd, sr) = (silent(edl.channels as usize), silent(2));
        let model = if native_ok {
            OutputModel::new(&edl, &pcms.dub, &pcms.reference)?
        } else {
            OutputModel::new(&edl, &sd, &sr)?
        }
        .with_tempo(
            tempo_pcm
                .iter()
                .map(|t| t.as_ref().map(|t| t.source()))
                .collect(),
        );
        let scratch = self.cache.scratch_dir("render")?;
        let threads = self
            .project
            .state()
            .settings
            .threads
            .unwrap_or_else(render::default_threads);
        let mut force: Vec<i64> = Vec::new();
        let mut rounds: Vec<String> = Vec::new();
        let mut last = None;
        for round in 0..3 {
            self.stage(0.1 + 0.25 * round as f32, &format!("render round {round}"))?;
            let plan = self
                .plan(dub, &force)?
                .with_commands(enc.as_ref(), &dub.params, &scratch);
            if !native_ok && plan.budget.reencoded_frames > 0 {
                bail!(
                    "dub at {} Hz: this fit needs {} re-encoded frame(s), which a non-48 kHz dub cannot patch; re-run `analyze --speed-strategy whole` for one 48 kHz encode",
                    edl.rate,
                    plan.budget.reencoded_frames
                );
            }
            let silence = if plan.budget.silence_frames == 0 {
                None
            } else if dub.params.codec == TargetCodec::Dts {
                // DTS: copied-frame silence, not an encode.
                Some(self.dts_silence(dub, &pcms.dub)?)
            } else {
                // The test encoder copies fixture units (its audio is
                // meaningless), so only a real encoder's silence unit is
                // decoded and checked for digital silence.
                let verify = (enc.name() != "fake").then_some(&dec as &dyn encode::EsDecoder);
                Some(encode::silence_unit(enc.as_ref(), &dub.params, verify, &self.cache)?.bytes)
            };
            let ro = render::execute(&render::RenderInputs {
                plan: &plan,
                dub_data: &dub.data,
                dub_index: &dub.index,
                model: &model,
                encoder: enc.as_ref(),
                calibration: &cal,
                params: &dub.params,
                silence: silence.as_deref(),
                scratch: &scratch,
                threads,
            })?;
            std::fs::write(&out_path, &ro.bytes)
                .with_context(|| format!("writing {}", out_path.display()))?;
            let rec = RenderRecord {
                output: out_path.clone(),
                history_node: self.project.head(),
                encoder: enc.identity(&dub.params),
                encoder_notes: notes.clone(),
                calibration: cal.clone(),
                params: dub.params.clone(),
                plan: plan.clone(),
                patches: ro.patches.clone(),
                joins_with_diffs: ro.splice.discontinuities().count(),
                auto_bridges: force.clone(),
                rounds: rounds.clone(),
                render_secs: ro.secs,
                ref_container_delay_secs: self
                    .analysis()
                    .map_or(0.0, |a| a.ref_container_delay_secs),
            };
            if !with_qc {
                last = Some((rec, None));
                break;
            }
            // Transient QC; failing bitstream joins get a bridge.
            let qc = self.qc_with(&rec, &edl, &pcms, false)?;
            let n = plan.frame_samples as i64;
            let new: Vec<i64> = qc
                .joins
                .iter()
                .filter(|j| {
                    j.kind.contains('|')
                        && (j.status == Status::Fail
                            || (j.status == Status::Warn && !j.kind.contains("patch")))
                })
                .map(|j| j.out_sample / n)
                .filter(|f| !force.contains(f))
                .collect();
            let failed: Vec<String> = qc
                .joins
                .iter()
                .filter(|j| j.status >= Status::Warn)
                .map(|j| {
                    format!(
                        "{} @ {:.3} s {:?} (excess {:+.1} dB, SNR {:.1} dB)",
                        j.kind, j.at_secs, j.status, j.excess_db, j.snr_db
                    )
                })
                .collect();
            let mut rec = rec;
            rounds.push(format!(
                "round {round}: {} joins, {} bridged by force; flagged: [{}]",
                qc.joins.len(),
                force.len(),
                failed.join("; ")
            ));
            rec.rounds = rounds.clone();
            last = Some((rec, Some(qc)));
            if new.is_empty() || round == 2 {
                break;
            }
            force.extend(new);
        }
        let _ = std::fs::remove_dir_all(&scratch);
        let (rec, qc) = last.expect("at least one round");
        let qc = match qc {
            Some(_) if with_sync => {
                self.stage(0.85, "final sync QC")?;
                Some(self.qc_with(&rec, &edl, &pcms, true)?)
            }
            q => q,
        };
        self.set_fit_meta("force_bridges", &serde_json::to_string(&rec.auto_bridges)?)?;
        self.set_fit_meta("output", &rec.output.to_string_lossy())?;
        self.record_render_inputs(&edl)?;
        std::fs::write(
            sidecar(&rec.output, "render.json"),
            serde_json::to_vec_pretty(&rec)?,
        )?;
        if let Some(q) = &qc {
            std::fs::write(
                sidecar(&rec.output, "qc.json"),
                serde_json::to_vec_pretty(q)?,
            )?;
        }
        // Provenance log; a failure is not a render failure.
        if let Err(e) = self.write_provenance() {
            tracing::warn!(target: "project", "provenance not written: {e:#}");
        }
        Ok((rec, qc))
    }

    /// QC of the last rendered output.
    pub fn qc(&self, with_sync: bool) -> Result<QcReport> {
        let out = self
            .fit_meta("output")?
            .ok_or_else(|| anyhow!("nothing rendered yet"))?;
        let rec: RenderRecord =
            serde_json::from_slice(&std::fs::read(sidecar(Path::new(&out), "render.json"))?)?;
        let (mut r, mut d) = self.load_tracks()?;
        let fit = self.fit_id()?;
        let edl = self
            .project
            .state_at(rec.history_node)?
            .edl(Some(&fit))
            .cloned()
            .ok_or_else(|| anyhow!("no EDL at node {}", rec.history_node))?;
        let pcms = self.pcms_for(&edl, &mut r, &mut d)?;
        let q = self.qc_with(&rec, &edl, &pcms, with_sync)?;
        std::fs::write(
            sidecar(&rec.output, "qc.json"),
            serde_json::to_vec_pretty(&q)?,
        )?;
        Ok(q)
    }

    fn qc_with(
        &self,
        rec: &RenderRecord,
        edl: &Edl,
        pcms: &Pcms,
        with_sync: bool,
    ) -> Result<QcReport> {
        let plan = &rec.plan;
        let n = plan.frame_samples;
        // Boundaries outside every patch are plain splices: hard cuts.
        let hard: Vec<i64> = edl
            .boundaries()
            .into_iter()
            .filter(|b| {
                !plan.units.iter().any(|u| {
                    matches!(u, Unit::Patch { .. })
                        && u.out().start * (n as i64) < *b
                        && *b < u.out().end * (n as i64)
                })
            })
            .collect();
        // A non-48 kHz frame-copy fit has no matching-rate PCM model: its
        // joins are byte copies (no transient check), the sync check stays.
        let skip_joins = pcms.dub.rate() != edl.rate;
        let silent = |ch: usize| patch::VecPcm {
            channels: ch,
            rate: edl.rate,
            lead: 0,
            data: vec![],
        };
        let (sd, sr) = (silent(edl.channels as usize), silent(2));
        let model = &if skip_joins {
            OutputModel::new(edl, &sd, &sr)?
        } else {
            OutputModel::new(edl, &pcms.dub, &pcms.reference)?
        }
        .with_hard_edges(&hard);
        let mut report = QcReport::default();
        if skip_joins {
            report.push(qc::Check::new(
                "transients",
                Status::Info,
                format!(
                    "dub at {} Hz: frame copy, joins not decoded against a model",
                    edl.rate
                ),
            ));
        }
        let data = std::fs::read(&rec.output)?;
        let ix = bitstream::scan(&data)?;
        report.push(qc::integrity(&ix, plan.out_frames as u64 * n as u64));
        report.push(qc::continuity(&ix));
        let map = self.matchmap()?;
        let ref_samples = (map.reference.duration_secs * plan.rate as f64).round() as i64;
        let explained = self.tail_explanation()?;
        report.push(with_ending(
            qc::duration(
                plan.out_frames * n as i64,
                ref_samples,
                n,
                plan.rate,
                explained.as_deref(),
            ),
            self.tail_ending()?,
        ));
        report.push(budget_with_pieces(qc::budget(&plan.budget), edl));

        // Decoded output at the EDL rate (48 kHz preview, or the native
        // 44.1 kHz decode of a 44.1 kHz fit; cached by content hash).
        let prober = self.prober();
        let src = prober.probe(&rec.output)?;
        let idx = src
            .info
            .audio_streams()
            .next()
            .map(|s| s.index)
            .ok_or_else(|| anyhow!("output has no audio stream"))?;
        let purpose = if edl.rate == 44_100 {
            pcm::Purpose::Native
        } else {
            pcm::Purpose::Preview
        };
        let dec = prober.decode(&src, idx, purpose)?.open()?;
        let lead = ix.total_samples() as i64 - dec.frames() as i64;
        let peak = {
            let mut p = 0f32;
            dec.for_each_chunk(1 << 16, |_, x| {
                p = x.iter().fold(p, |m, v| m.max(v.abs()));
            });
            20.0 * p.max(1e-12).log10()
        };
        let out_pcm = FilePcm::new(dec, lead);
        let mut joins: Vec<(i64, String)> = plan
            .joins
            .iter()
            .filter(|_| !skip_joins)
            .map(|j| (j.out_frame * n as i64, j.kind.clone()))
            .collect();
        for b in model.edl.boundaries().into_iter().filter(|_| !skip_joins) {
            if !joins.iter().any(|j| j.0 == b) {
                joins.push((b, "xfade".into()));
            }
        }
        if !skip_joins {
            joins.push((0, "start".into()));
            joins.push((plan.out_frames * n as i64, "end".into()));
        }
        joins.sort_by_key(|j| j.0);
        let (tc, jc) = qc::transients(&out_pcm, model, &joins, n, &qc::TransientParams::default());
        report.push(tc);
        report.joins = jc;
        // Each bed (fill, mute) against the dub's own level over the same
        // span, not before vs after its edges (a song starting there is a
        // natural change).
        report.push(bed_levels(model));
        report.push(qc::peak(peak, false));
        if with_sync {
            let (r, _) = self.load_tracks()?;
            let out_track = load_track(&prober, &rec.output, &StreamSel::First, "out", true)?;
            let m =
                sync::analyze_tracks(&r, &out_track, &crate::drift::check_params(self.analysis()))?;
            let expected = self
                .analysis()
                .and_then(|a| a.residuals.first().map(|x| x.error_ms));
            let tol = self.project.state().settings.sync_tolerance();
            let limits = crate::drift::check_limits(self.analysis(), n, plan.rate, tol);
            let (mut c, mut s) = qc::final_sync_with(&m, n, plan.rate, expected, Some(limits));
            // The parts of the measurement: each section's main level and
            // the stretches, grouped as the prediction does, and judged by
            // the prediction's rule.
            if let (Ok(o), Ok(rs)) = (out_track.analysis_signal(), r.analysis_signal()) {
                crate::predict::add_stretches(&mut s, &m, edl, &o, &rs);
                crate::predict::judge_final_sync(&mut c, &s, limits.fail_ms);
            }
            report.push(c);
            report.sync = Some(s);
        }
        Ok(report)
    }
}

/// The encode budget's check naming its largest re-encoded pieces (the
/// fills and mutes, longest first) with their times, so the line can say
/// which piece and open its moment.
pub fn budget_with_pieces(mut c: qc::Check, edl: &Edl) -> qc::Check {
    let rate = edl.rate.max(1) as f64;
    let mut pieces: Vec<(f64, f64, &str)> = edl
        .items
        .iter()
        .filter(|i| i.is_ref())
        .map(|i| (i.out_start() as f64 / rate, i.len() as f64 / rate, i.kind()))
        .collect();
    pieces.sort_by(|a, b| b.1.total_cmp(&a.1));
    pieces.truncate(3);
    if pieces.is_empty() {
        return c;
    }
    c.message = format!(
        "{}; largest: {}",
        c.message,
        pieces
            .iter()
            .map(|(a, l, k)| format!("{k} {l:.2} s at {a:.3} s"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if c.status == qc::Status::Warn {
        c.at_secs = pieces.iter().map(|p| p.0).collect();
    }
    c
}

/// Every fill and mute's bed against the dub's own level over the same span
/// (a mute: the dub's bed under the promo; a fill: the dub around it),
/// voice rejected, with the gain that matches it. Pass within 2 dB, warn
/// within 4 dB, else fail. The message lists each bed as `@a–b s bed G dB,
/// dub D dB (Δ x dB)`.
pub fn bed_levels(model: &patch::OutputModel<'_>) -> qc::Check {
    let edl = model.edl;
    let rate = edl.rate.max(1) as f64;
    let mut rows = Vec::new();
    for (i, it) in edl.items.iter().enumerate() {
        let (edl::EdlItem::Fill { gain, .. } | edl::EdlItem::Mute { gain, .. }) = it else {
            continue;
        };
        let Some(est) = estimate_gain(model, i, &GainParams::default()) else {
            continue;
        };
        if est.inside.is_none() && est.left.is_none() && est.right.is_none() {
            continue;
        }
        let d = |a: &[f32], b: &[f32]| -> f64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| (x - y) as f64)
                .fold(0.0, |m: f64, v| if v.abs() > m.abs() { v } else { m })
        };
        let ds = d(&gain.start_db, &est.gains.start_db);
        let de = d(&gain.end_db, &est.gains.end_db);
        let delta = if ds.abs() >= de.abs() { ds } else { de };
        rows.push((
            it.out_start() as f64 / rate,
            it.out_end() as f64 / rate,
            gain.start_db.first().copied().unwrap_or(0.0) as f64,
            est.gains.start_db.first().copied().unwrap_or(0.0) as f64,
            delta,
        ));
    }
    if rows.is_empty() {
        return qc::Check::new(
            "join loudness",
            qc::Status::Pass,
            "no fill or mute to compare",
        );
    }
    let worst = rows.iter().map(|r| r.4.abs()).fold(0.0, f64::max);
    let status = if worst <= 2.0 {
        qc::Status::Pass
    } else if worst <= 4.0 {
        qc::Status::Warn
    } else {
        qc::Status::Fail
    };
    let msg = rows
        .iter()
        .map(|r| {
            format!(
                "@{:.3}–{:.3} s bed {:+.1} dB, dub {:+.1} dB (Δ {:+.1} dB)",
                r.0, r.1, r.2, r.3, r.4
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let at = rows
        .iter()
        .filter(|r| r.4.abs() > 2.0)
        .map(|r| r.0)
        .collect();
    qc::Check::new("join loudness", status, msg)
        .value(worst)
        .at(at)
}

pub(crate) fn absolute(p: &Path) -> Result<PathBuf> {
    Ok(if p.is_absolute() {
        p.to_owned()
    } else {
        std::env::current_dir()?.join(p)
    })
}

/// A stable fingerprint of an edit list: SHA-256 of its JSON.
pub fn edl_fingerprint(edl: &Edl) -> String {
    use sha2::{Digest, Sha256};
    let b = serde_json::to_vec(edl).unwrap_or_default();
    Sha256::digest(&b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// `out.aac` → `out.aac.<suffix>`.
pub fn sidecar(out: &Path, suffix: &str) -> PathBuf {
    let mut s = out.as_os_str().to_owned();
    s.push(".");
    s.push(suffix);
    PathBuf::from(s)
}

/// Quiet-point placement + gain estimation of the ref items of `edl`
/// (optionally only inside `[a, b)`).
pub fn auto_fill(
    edl: &mut Edl,
    pcms: &Pcms,
    range: Option<(i64, Option<i64>)>,
) -> Result<Vec<String>> {
    auto_fill_protected(edl, pcms, range, &[])
}

/// As [`auto_fill`]; boundaries at `protect` positions do not move.
pub fn auto_fill_protected(
    edl: &mut Edl,
    pcms: &Pcms,
    range: Option<(i64, Option<i64>)>,
    protect: &[i64],
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let inside = |s: i64, e: i64| match range {
        None => true,
        Some((a, b)) => s >= a && b.is_none_or(|b| e <= b),
    };
    // Boundaries move only for the main EDL: a review alternative keeps
    // its range so it can be spliced in as derived.
    let moves = if range.is_none() {
        let m = OutputModel::new(edl, &pcms.dub, &pcms.reference)?;
        place_fill_boundaries(&m, &PlaceParams::default())
            .into_iter()
            .filter(|(_, pl)| !protect.contains(&pl.from))
            .collect()
    } else {
        vec![]
    };
    for (op, pl) in moves {
        if op.apply(edl).is_ok() {
            notes.push(format!(
                "fill boundary {} moved {:+.1} ms to a quieter spot ({:.1} → {:.1} dB)",
                pl.boundary,
                (pl.to - pl.from) as f64 / edl.rate as f64 * 1000.0,
                pl.energy_from_db,
                pl.energy_to_db
            ));
        }
    }
    let ests: Vec<_> = {
        let m = OutputModel::new(edl, &pcms.dub, &pcms.reference)?;
        (0..edl.items.len())
            .filter(|&i| {
                edl.items[i].is_ref() && inside(edl.items[i].out_start(), edl.items[i].out_end())
            })
            .filter_map(|i| estimate_gain(&m, i, &GainParams::default()))
            .collect()
    };
    for e in ests {
        let side = |s: &Option<patch::SideEstimate>| {
            s.as_ref().map_or("-".to_string(), |s| {
                format!(
                    "{:?} dB ({}, cells {:?}/{:?})",
                    s.gain_db
                        .iter()
                        .map(|g| (g * 100.0).round() / 100.0)
                        .collect::<Vec<_>>(),
                    s.method,
                    s.cells_kept,
                    s.cells_total
                )
            })
        };
        notes.push(format!(
            "fill item {} gain: left {} right {} → {:?}…{:?} dB {}",
            e.item,
            side(&e.left),
            side(&e.right),
            e.gains.start_db,
            e.gains.end_db,
            e.notes.join("; ")
        ));
        EdlOp::SetGain {
            item: e.item,
            start_db: e.gains.start_db.clone(),
            end_db: Some(e.gains.end_db.clone()),
        }
        .apply(edl)?;
    }
    Ok(notes)
}

/// Quiet-point placement of speed joins: ±50 ms, both sides keep
/// their mapping.
pub fn place_speed(edl: &mut Edl, pcms: &Pcms, protect: &[i64]) -> Result<Vec<String>> {
    if !edl.has_speed_items() {
        return Ok(vec![]);
    }
    let moves: Vec<_> = {
        let m = OutputModel::new(edl, &pcms.dub, &pcms.reference)?;
        patch::place_speed_joins(&m, 50.0, &PlaceParams::default())
            .into_iter()
            .filter(|(_, pl)| !protect.contains(&pl.from))
            .collect()
    };
    let mut notes = Vec::new();
    for (op, pl) in moves {
        if op.apply(edl).is_ok() {
            notes.push(format!(
                "speed join {} moved {:+.1} ms to a quieter spot ({:.1} → {:.1} dB)",
                pl.boundary,
                (pl.to - pl.from) as f64 / edl.rate as f64 * 1000.0,
                pl.energy_from_db,
                pl.energy_to_db
            ));
        }
    }
    Ok(notes)
}

/// The `MoveBoundary` ops that turn `a` into `b` (same items, moved
/// boundaries only).
fn moves_between(a: &Edl, b: &Edl) -> Vec<EdlOp> {
    a.items
        .iter()
        .zip(b.items.iter())
        .enumerate()
        .skip(1)
        .filter(|(_, (x, y))| x.out_start() != y.out_start())
        .map(|(i, (x, y))| EdlOp::MoveBoundary {
            boundary: i,
            delta: y.out_start() - x.out_start(),
        })
        .collect()
}

/// One row of the per-segment speed report.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SpeedSegment {
    pub index: usize,
    pub dub_start: f64,
    pub dub_end: f64,
    pub ref_start: f64,
    pub ref_end: f64,
    pub speed: f64,
    /// `num/den` and the candidate name (`1/0.95`), if any.
    pub ratio: Option<String>,
    pub measured_speed: Option<f64>,
    pub speed_confidence: Option<f64>,
    /// `resampled`, `tempo_changed`, `uncertain` (None at unit speed).
    pub pitch_class: Option<String>,
    pub pitch_measured_st: Option<f64>,
    pub pitch_if_resampled_st: Option<f64>,
    pub confidence: f64,
    pub offset_ms: f64,
}

/// The per-segment speed rows of a map.
pub fn speed_segments(m: &MatchMap) -> Vec<SpeedSegment> {
    m.segments
        .iter()
        .enumerate()
        .map(|(i, s)| SpeedSegment {
            index: i,
            dub_start: s.dub_start,
            dub_end: s.dub_end,
            ref_start: s.ref_start,
            ref_end: s.ref_end,
            speed: s.speed,
            ratio: s.ratio.as_ref().map(|r| {
                format!(
                    "{}/{}{}",
                    r.num,
                    r.den,
                    r.name
                        .as_deref()
                        .map(|n| format!(" ({n})"))
                        .unwrap_or_default()
                )
            }),
            measured_speed: s.measured_speed,
            speed_confidence: s.speed_confidence,
            pitch_class: s.pitch.as_ref().map(|p| p.class.label().to_string()),
            pitch_measured_st: s.pitch.as_ref().map(|p| p.measured_semitones),
            pitch_if_resampled_st: s.pitch.as_ref().map(|p| p.expected_semitones),
            confidence: s.confidence,
            offset_ms: s.offset * 1000.0,
        })
        .collect()
}

pub fn describe_map(m: &MatchMap, cached: bool) -> String {
    let mut s = format!(
        "MatchMap{}: speed {:?}, {} segment(s), {} gap(s), {} review",
        if cached { " (cached)" } else { "" },
        m.speed.kind,
        m.segments.len(),
        m.gaps.len(),
        m.review_count()
    );
    for g in &m.segments {
        s.push_str(&format!(
            "\n  segment dub {:.3}–{:.3} ↔ ref {:.3}–{:.3}, offset {:+.3} ms",
            g.dub_start,
            g.dub_end,
            g.ref_start,
            g.ref_end,
            g.offset * 1000.0
        ));
        if m.is_variable() {
            s.push_str(&format!(
                ", speed {}{}, confidence {:.2}",
                g.speed_label(),
                g.pitch
                    .as_ref()
                    .map(|p| format!(
                        " (pitch {:+.2} st, resample would be {:+.2})",
                        p.measured_semitones, p.expected_semitones
                    ))
                    .unwrap_or_default(),
                g.speed_confidence.unwrap_or(g.confidence)
            ));
        }
    }
    for g in &m.gaps {
        s.push_str(&format!(
            "\n  gap {:?}/{:?}: dub {:.3} s, ref {:.3} s{}",
            g.kind,
            g.action,
            g.dub_len(),
            g.ref_len(),
            if g.needs_review { " REVIEW" } else { "" }
        ));
    }
    s
}

/// The op's variant name for the log (formatting stops after 48
/// characters: ops can hold whole analyses).
fn op_name(op: &Op) -> String {
    if !tracing::enabled!(target: "project", tracing::Level::DEBUG) {
        return String::new();
    }
    struct Head(String);
    impl std::fmt::Write for Head {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.push_str(s);
            if self.0.len() > 48 {
                Err(std::fmt::Error)
            } else {
                Ok(())
            }
        }
    }
    let mut h = Head(String::new());
    let _ = std::fmt::write(&mut h, format_args!("{op:?}"));
    h.0.split([' ', '(', '{']).next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's retimed track ended where the dub ends (the outro left at
    /// its default "keep"): its duration is explained, so QC reports it as
    /// info on every render path; fill / silence / keep_silence reach the
    /// video's end and explain nothing.
    #[test]
    fn retime_duration_is_explained_by_the_outro() {
        let item = |resolved: Option<&str>| edl::ReviewItem {
            id: 1,
            kind: edl::ReviewKind::Gap,
            message: "outro".into(),
            out_start: 0,
            out_end: 10,
            tail: true,
            options: vec![],
            default_option: "keep".into(),
            resolved: resolved.map(str::to_string),
            reason: None,
        };
        let e = tail_explanation_of(&[item(None)]).unwrap();
        assert!(e.contains("default 'keep'"), "{e}");
        assert!(tail_explanation_of(&[item(Some("cut"))]).is_some());
        for o in ["fill", "silence", "keep_silence"] {
            assert!(tail_explanation_of(&[item(Some(o))]).is_none(), "{o}");
        }
        let c = qc::duration(-149_520 + 122_301_000, 122_301_000, 1536, 48_000, Some(&e));
        assert_eq!(c.status, qc::Status::Info);
    }

    /// The ending a render used, for the QC duration line: what the outro
    /// option adds, or how much shorter the track ends.
    #[test]
    fn tail_ending_names_the_outro_option() {
        let r = 48_000;
        let dub = edl::EdlItem::Dub {
            out_start: 100 * r,
            dub_start: 100 * r,
            len: 29 * r,
            speed: None,
        };
        let opt = |name: &str, items: Vec<edl::EdlItem>| edl::ReviewOption {
            name: name.into(),
            description: String::new(),
            items,
        };
        let mut item = edl::ReviewItem {
            id: 5,
            kind: edl::ReviewKind::Gap,
            message: "outro".into(),
            out_start: 100 * r,
            out_end: 132 * r,
            tail: true,
            options: vec![
                opt("keep", vec![dub.clone()]),
                opt(
                    "keep_silence",
                    vec![
                        dub,
                        edl::EdlItem::Silence {
                            out_start: 129 * r,
                            len: 3 * r,
                        },
                    ],
                ),
                opt("cut", vec![]),
            ],
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        };
        let e = |it: &edl::ReviewItem| tail_ending_of([it], r as u32).unwrap();
        assert_eq!(e(&item), "ending: keep default 3.000 s");
        item.resolved = Some("keep_silence".into());
        assert_eq!(e(&item), "ending: keep_silence chosen 3.000 s");
        item.resolved = Some("cut".into());
        assert_eq!(e(&item), "ending: cut chosen 32.000 s");
        item.tail = false;
        assert!(tail_ending_of([&item], r as u32).is_none());
        let c = with_ending(
            qc::duration(10, 10, 1536, 48_000, None),
            Some("ending: x".into()),
        );
        assert!(c.message.ends_with("; ending: x"), "{}", c.message);
    }
}
