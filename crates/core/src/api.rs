//! The [`Api`] facade.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use edl::{EdlOp, Mode};
use jobs::{JobEvent, JobOutput, JobQueue, JobRecord, JobSpec, JobStore, SqliteJobStore};
use project::{Actor, NodeInfo, Op, Project, Settings, StreamRef};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::approval::{
    ApprovalInfo, ApprovalRequest, ApprovalState, Approver, Decision, DeferAll, GateKind, GatedOp,
};
use crate::pipeline::{Session, sidecar, take_pcm};
use crate::release::{MuxOptions, NamingArgs, RetimeRender};
use crate::syncstages::ADS_STAGE;
use crate::types::*;

mod editor;
mod layout;
mod mux_extras;
mod recent;
mod release_check;
mod roles;
mod season;
mod steps;
mod subads;
mod synchand;
mod tool_install;

pub use recent::Glance;
pub use release_check::{
    CheckedFile, CheckedTrack, PlainFinding, ReleaseCheck, release_check_with,
};
pub(crate) use roles::workflow_for;
pub use steps::{JoinSmoothReq, QcKeepReq};
pub use subads::{SubAdDecideReq, SubAdsDetectReq, SubAdsReq};

pub use editor::{
    DecisionNextReq, DecisionReq, DecisionsConfirmReq, EditorReq, EditorTimeline, LaneAudio,
    PeaksReq, PlayLane, ReviewPreviewReq, SpectroPairReq, SpectroReq,
};

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("no project is open: call project_create or project_open")]
    NoProject,
    #[error("{what} is not available until {until}")]
    NotAvailable { what: String, until: String },
    #[error("GUI not attached: the player tools need the dubfit GUI")]
    GuiNotAttached,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("approval: {0}")]
    Approval(String),
    #[error("{0}")]
    Failed(String),
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Failed(format!("{e:#}"))
    }
}

macro_rules! failed_from {
    ($($t:ty),*) => {$(
        impl From<$t> for ApiError {
            fn from(e: $t) -> Self { ApiError::Failed(e.to_string()) }
        }
    )*};
}
failed_from!(
    project::ProjectError,
    serde_json::Error,
    std::io::Error,
    jobs::StoreError,
    jobs::JobError,
    probe::ProbeError,
    subs::SubsError,
    tools::ToolError,
    pcm::PcmError
);

pub type ApiResult<T> = Result<T, ApiError>;

/// Who is calling: the actor recorded on history nodes, and the batch they
/// belong to (an MCP session's batch reverts as one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    pub actor: Actor,
    pub batch: Option<String>,
}

impl Caller {
    pub fn user() -> Self {
        Self {
            actor: Actor::User,
            batch: None,
        }
    }

    /// An MCP caller with a fresh batch id.
    pub fn mcp() -> Self {
        Self {
            actor: Actor::Mcp,
            batch: Some(new_batch_id("mcp")),
        }
    }
}

/// A fresh, unique batch id (`mcp-<unix secs>-<n>`).
pub fn new_batch_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    format!(
        "{prefix}-{}-{}-{}",
        jobs::now(),
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    )
}

/// Any response plus the current history node (every MCP response
/// carries it).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply<T> {
    pub history_node_id: Option<i64>,
    #[serde(flatten)]
    pub data: T,
}

/// Events for live front ends (the GUI).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApiEvent {
    Job {
        event: JobEvent,
    },
    /// HEAD moved (an op, undo/redo/revert).
    Head {
        project: PathBuf,
        head: i64,
    },
    /// A gated operation waits for approval (the GUI shows its dialog).
    ApprovalRequested {
        approval: ApprovalInfo,
    },
    ApprovalResolved {
        approval: ApprovalInfo,
    },
}

/// The player the `player_*` tools drive (the GUI attaches one).
pub trait Player: Send + Sync {
    fn seek(&self, t: f64) -> Result<(), String>;
    fn play(&self, tracks: &[String], from: Option<f64>) -> Result<(), String>;
    fn mark(&self, t: f64, note: &str) -> Result<(), String>;
}

struct Current {
    path: PathBuf,
    store: Arc<SqliteJobStore>,
}

struct Inner {
    jobs: JobQueue,
    current: Mutex<Option<Current>>,
    approver: RwLock<Arc<dyn Approver>>,
    player: RwLock<Option<Arc<dyn Player>>>,
    events: broadcast::Sender<ApiEvent>,
    approvals_lock: Mutex<()>,
    /// The open season, if any: `ep` then selects its episodes.
    season: Mutex<Option<PathBuf>>,
    /// The timeline editor's lanes (PCM, peaks) for the open project.
    editor: Arc<Mutex<editor::EditorCache>>,
    /// Tool installs: last outcomes, the update check, test sources.
    tools: tool_install::ToolsState,
}

/// The facade. Cheap to clone; every method is blocking (call it from a
/// blocking thread in async code).
#[derive(Clone)]
pub struct Api {
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn check_ep(ep: &Option<String>) -> ApiResult<()> {
    match ep.as_deref().map(str::trim) {
        None | Some("") | Some("1") | Some("e1") | Some("E1") | Some("01") => Ok(()),
        Some(e) => Err(ApiError::Invalid(format!(
            "episode '{e}': a project holds one episode (id \"1\"); open a season (season_open) to select episodes"
        ))),
    }
}

fn parse_ratio(s: &str) -> ApiResult<(i64, i64)> {
    let (a, b) = s
        .split_once('/')
        .ok_or_else(|| ApiError::Invalid("ratio must be N/D, e.g. 25025/24000".into()))?;
    let p = |x: &str| {
        x.trim()
            .parse::<i64>()
            .map_err(|_| ApiError::Invalid(format!("bad ratio '{s}'")))
    };
    Ok((p(a)?, p(b)?))
}

pub(crate) fn naming_args(n: &NamingReq) -> NamingArgs {
    n.clone()
}

fn mux_options(r: &MuxReq) -> MuxOptions {
    MuxOptions {
        out_dir: r.out_dir.clone(),
        naming: naming_args(&r.naming),
        keep_audio: r.keep_audio.clone(),
        keep_base_ukr: r.keep_base_ukr,
        base_subs: !r.no_base_subs,
        dub_subs: r.dub_subs,
        extra_subs: r.extra_subs.clone(),
    }
}

/// The layout mux, unless a legacy single-dub option asks for the old
/// single-dub builder.
fn mux_plan_for(s: &Session, r: &MuxReq) -> anyhow::Result<crate::release::MuxPlan> {
    let legacy = r.legacy
        || r.keep_audio.is_some()
        || r.keep_base_ukr
        || r.no_base_subs
        || r.dub_subs
        || !r.extra_subs.is_empty()
        || s.project.state().layout.is_empty();
    if legacy {
        s.mux_plan(&mux_options(r))
    } else {
        s.layout_mux_plan(&crate::layout_mux::LayoutMuxOptions {
            out_dir: r.out_dir.clone(),
            naming: naming_args(&r.naming),
            naming_gaps: false,
        })
    }
}

fn merge_settings(mut s: Settings, r: &SettingsReq) -> Settings {
    macro_rules! set {
        ($($f:ident),*) => {$( if r.$f.is_some() { s.$f = r.$f.clone(); } )*};
    }
    set!(
        video_tools,
        tools_dir,
        bridges,
        threads,
        encoder,
        imdb,
        tmdb,
        tvdb,
        original_lang,
        whisper_model,
        base_only,
        release_tag,
        sync_tolerance_ms
    );
    if s.release_tag
        .as_deref()
        .is_some_and(|t| t.trim().is_empty())
    {
        s.release_tag = None;
    }
    // `real` (or `auto`, empty) clears an override: the real encoder for
    // each format (qaac, deew + DEE, eac3to). An unset field keeps the
    // value, so this is the only way back from the stand-in.
    if s.encoder
        .as_deref()
        .is_some_and(|e| matches!(e.trim(), "" | "real" | "auto"))
    {
        s.encoder = None;
    }
    s
}

/// Job kinds of the quick lane: seconds of work started by hand (find again
/// in a range, the predicted sync measured again).
pub const QUICK_JOBS: &[&str] = &["rematch", "predict"];

impl Api {
    /// A facade whose job queue runs on `rt` with `workers` parallel jobs.
    pub fn new(rt: &tokio::runtime::Handle, workers: usize, approver: Arc<dyn Approver>) -> Self {
        let jobs = JobQueue::new(rt, workers);
        let (events, _) = broadcast::channel(1024);
        let api = Self {
            inner: Arc::new(Inner {
                jobs: jobs.clone(),
                current: Mutex::new(None),
                approver: RwLock::new(approver),
                player: RwLock::new(None),
                events: events.clone(),
                approvals_lock: Mutex::new(()),
                season: Mutex::new(None),
                editor: Arc::default(),
                tools: Default::default(),
            }),
        };
        let mut rx = jobs.subscribe();
        rt.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let _ = events.send(ApiEvent::Job { event });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        api
    }

    /// Headless default: everything gated is deferred.
    pub fn headless(rt: &tokio::runtime::Handle) -> Self {
        Self::new(
            rt,
            jobs::default_workers(),
            Arc::new(DeferAll { allow_mcp: false }),
        )
    }

    pub fn set_approver(&self, a: Arc<dyn Approver>) {
        *self
            .inner
            .approver
            .write()
            .unwrap_or_else(|e| e.into_inner()) = a;
    }

    /// Attaches (or detaches) the GUI player.
    pub fn set_player(&self, p: Option<Arc<dyn Player>>) {
        *self.inner.player.write().unwrap_or_else(|e| e.into_inner()) = p;
    }

    /// Job, history and approval events.
    pub fn subscribe(&self) -> broadcast::Receiver<ApiEvent> {
        self.inner.events.subscribe()
    }

    pub fn jobs(&self) -> &JobQueue {
        &self.inner.jobs
    }

    fn approver(&self) -> Arc<dyn Approver> {
        self.inner
            .approver
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // ------------------------------------------------------------ plumbing

    fn path(&self) -> ApiResult<PathBuf> {
        lock(&self.inner.current)
            .as_ref()
            .map(|c| c.path.clone())
            .ok_or(ApiError::NoProject)
    }

    fn store(&self) -> ApiResult<Arc<SqliteJobStore>> {
        lock(&self.inner.current)
            .as_ref()
            .map(|c| c.store.clone())
            .ok_or(ApiError::NoProject)
    }

    /// The open project's file.
    pub fn project_path(&self) -> Option<PathBuf> {
        self.path().ok()
    }

    fn session(&self, c: &Caller) -> ApiResult<Session> {
        let mut s = Session::open(&self.path()?)?;
        s.actor = c.actor;
        s.batch = c.batch.clone();
        Ok(s)
    }

    /// A session on the selected fitted track (`track`, else the default
    /// fit; a project without fits still opens, for listing).
    fn fit_session(
        &self,
        c: Option<&Caller>,
        ep: &Option<String>,
        track: &Option<String>,
    ) -> ApiResult<Session> {
        let path = self.ep_path(ep)?;
        let mut s = Session::open(&path)?;
        if let Some(c) = c {
            s.actor = c.actor;
            s.batch = c.batch.clone();
        }
        if track.as_deref().is_some_and(|t| !t.is_empty()) || !s.project.state().fits.is_empty() {
            s.select_fit(track.as_deref())?;
        }
        Ok(s)
    }

    /// The open season file.
    pub fn season_path(&self) -> Option<PathBuf> {
        lock(&self.inner.season).clone()
    }

    /// The project an `ep` selects: the open project when `ep` is omitted
    /// (or `"1"` outside a season); with a season open, that episode's
    /// project (it must exist: apply the template or `episode_select`).
    fn ep_path(&self, ep: &Option<String>) -> ApiResult<PathBuf> {
        let e = ep.as_deref().map(str::trim).filter(|e| !e.is_empty());
        if let (Some(sp), Some(e)) = (self.season_path(), e) {
            let season = crate::season::Season::open(&sp)?;
            let x = season
                .episode(e)
                .ok_or_else(|| ApiError::NotFound(format!("no episode '{e}' in the season")))?;
            if !x.project.exists() {
                return Err(ApiError::NotFound(format!(
                    "{}: no project yet (template_apply or episode_select creates it)",
                    x.id
                )));
            }
            return Ok(x.project.clone());
        }
        check_ep(ep)?;
        self.path()
    }

    /// Gated operations act on the open project only.
    fn require_current(&self, ep: &Option<String>) -> ApiResult<()> {
        let p = self.ep_path(ep)?;
        if p != self.path()? {
            return Err(ApiError::Invalid(format!(
                "render and mux act on the open project: episode_select {} first",
                ep.as_deref().unwrap_or("")
            )));
        }
        Ok(())
    }

    fn set_current(&self, path: &Path) -> ApiResult<()> {
        let store = SqliteJobStore::open(path)?;
        store.mark_interrupted()?;
        *lock(&self.inner.current) = Some(Current {
            path: path.to_owned(),
            store: Arc::new(store),
        });
        Ok(())
    }

    fn emit_head(&self, head: i64) {
        if let Ok(p) = self.path() {
            let _ = self.inner.events.send(ApiEvent::Head { project: p, head });
        }
    }

    /// The current history node (`None` without a project).
    pub fn head(&self) -> Option<i64> {
        let p = self.path().ok()?;
        Project::open(&p).ok().map(|p| p.head())
    }

    /// `data` with the current history node.
    pub fn reply<T>(&self, data: T) -> Reply<T> {
        Reply {
            history_node_id: self.head(),
            data,
        }
    }

    /// Runs `f` on a fresh session as a job. `f` gets the session (with the
    /// job's cancel token on every subprocess, and stage progress).
    fn submit<F>(
        &self,
        c: &Caller,
        kind: &str,
        label: String,
        track: Option<String>,
        f: F,
    ) -> ApiResult<JobStarted>
    where
        F: FnOnce(&mut Session) -> anyhow::Result<Value> + Send + 'static,
    {
        self.submit_at(self.path()?, c, kind, label, track, f)
    }

    /// [`submit`](Self::submit) on project `path` (an episode of the open
    /// season may differ from the open project; its records then stay in
    /// memory only).
    fn submit_at<F>(
        &self,
        path: PathBuf,
        c: &Caller,
        kind: &str,
        label: String,
        track: Option<String>,
        f: F,
    ) -> ApiResult<JobStarted>
    where
        F: FnOnce(&mut Session) -> anyhow::Result<Value> + Send + 'static,
    {
        let current = self.path().ok();
        let store: Option<Arc<dyn JobStore>> = if current.as_ref() == Some(&path) {
            Some(self.store()?)
        } else {
            None
        };
        let caller = c.clone();
        let mut spec = JobSpec::new(kind, label.clone());
        spec.actor = c.actor.as_str().into();
        // Quick jobs the user waits for run at once.
        if QUICK_JOBS.contains(&kind) {
            spec.priority = jobs::Priority::High;
        }
        // Jobs of one fitted track never overlap; different tracks run in
        // parallel. Project-wide jobs (mux) use the bare path.
        spec.exclusive = Some(match &track {
            Some(t) => format!("{}#{t}", path.to_string_lossy()),
            None => path.to_string_lossy().into_owned(),
        });
        spec.store = store;
        // The fit or subtitle track (keys like `subs:2:1` name it too).
        spec.track = track.as_ref().map(|t| match t.split_once(':') {
            Some((p, rest)) if p.chars().all(|c| c.is_ascii_alphabetic()) => rest.to_string(),
            _ => t.clone(),
        });
        let events = self.inner.events.clone();
        let id = self.inner.jobs.submit(
            spec,
            Box::new(move |ctx| {
                let pctx = ctx.clone();
                let progress: crate::pipeline::ProgressFn =
                    Arc::new(move |f: f32, m: &str| pctx.progress(f, m));
                let started = std::time::Instant::now();
                let run = || -> anyhow::Result<JobOutput> {
                    let mut s = Session::open(&path)?
                        .with_cancel(ctx.cancel_token().clone())
                        .with_progress(progress);
                    s.actor = caller.actor;
                    s.batch = caller.batch.clone();
                    // The key selects the fit when it names one (sub-sync
                    // and speech jobs use their own keys).
                    if let Some(t) = &track
                        && s.project.state().fits.contains_key(t)
                    {
                        s.select_fit(Some(t))?;
                    }
                    let before = s.project.head();
                    let v = f(&mut s)?;
                    s.project.sync_head()?;
                    let head = s.project.head();
                    if head != before {
                        let _ = events.send(ApiEvent::Head {
                            project: path.clone(),
                            head,
                        });
                    }
                    // This computer's history of the kind.
                    if let Some(r) = ctx.record() {
                        let mut rates = std::collections::BTreeMap::new();
                        if let Some(d) = r.detail.as_ref()
                            && let Some(x) = d.progress.rate
                        {
                            rates.insert(d.progress.tool.clone(), x);
                        }
                        crate::jobtimes::record(
                            &r.kind,
                            crate::jobtimes::Run {
                                secs: started.elapsed().as_secs_f64(),
                                stages: r.stages.len(),
                                rates,
                                ts: jobs::now_ms() / 1000,
                            },
                        );
                    }
                    Ok(JobOutput {
                        result: v,
                        history_node_id: Some(head),
                    })
                };
                run().map_err(|e| format!("{e:#}"))
            }),
        );
        Ok(JobStarted {
            job_id: id,
            kind: kind.into(),
            message: format!("{label}: started as job {id}; poll job_status"),
        })
    }

    /// How long each kind of job takes on this computer: the median of its
    /// last runs, its usual stage count and tool rates.
    pub fn job_times(&self) -> ApiResult<Value> {
        Ok(json!({ "kinds": crate::jobtimes::summarize(&crate::jobtimes::load()) }))
    }

    // ------------------------------------------------------------ project

    pub fn project_create(&self, c: &Caller, r: &ProjectCreateReq) -> ApiResult<ProjectInfo> {
        let settings = merge_settings(Settings::default(), &r.settings);
        let s = Session::create_as(&r.path, settings, c.actor, c.batch.clone())?;
        let p = s.project.path().to_owned();
        drop(s);
        self.set_current(&p)?;
        tracing::info!(target: "project", "project opened: {}", p.display());
        self.project_info()
    }

    /// Opens a project. A legacy (single-dub) project is migrated here: its
    /// sources are probed and the base tracks become pass-through layout
    /// tracks (one `Auto` node, "schema migration").
    pub fn project_open(&self, r: &ProjectOpenReq) -> ApiResult<ProjectInfo> {
        let mut s = Session::open(&r.path)?;
        if s.migrate_legacy()?.is_some() {
            self.emit_head(s.project.head());
        }
        let p = s.project.path().to_owned();
        drop(s);
        self.set_current(&p)?;
        tracing::info!(target: "project", "project opened: {}", p.display());
        self.project_info()
    }

    pub fn project_info(&self) -> ApiResult<ProjectInfo> {
        let mut s = Session::open(&self.path()?)?;
        if !s.project.state().fits.is_empty() {
            s.select_fit(None)?;
        }
        let st = s.project.state();
        let fit = s.fit().ok();
        let edl = fit.and_then(|f| f.edl.as_ref());
        Ok(ProjectInfo {
            path: s.project.path().to_owned(),
            cache_dir: s.project.cache_dir(),
            head: s.project.head(),
            settings: serde_json::to_value(&st.settings)?,
            sources: if st.sources.is_empty() {
                None
            } else {
                Some(serde_json::to_value(&st.sources)?)
            },
            analysed: fit.is_some_and(|f| f.analysis.is_some()),
            edl_items: edl.map_or(0, |e| e.items.len()),
            edl_mode: edl.map(|e| match e.mode {
                Mode::SameFps if e.has_speed_items() => "same_fps+speed_patches".to_string(),
                Mode::SameFps => "same_fps".to_string(),
                Mode::Retime { num, den } => format!("retime {num}/{den}"),
                Mode::Variable => "variable".to_string(),
            }),
            review_open: st.unresolved_review().count(),
            rendered_output: s.rendered().ok().map(|r| r.output),
            episodes: vec!["1".into()],
            fits: st.fit_ids(),
            default_fit: st.default_fit_id(),
            layout_tracks: st.layout.len(),
            legacy_pending: st.legacy_pending,
        })
    }

    pub fn project_settings_set(&self, c: &Caller, r: &SettingsReq) -> ApiResult<ProjectInfo> {
        if let Some(x) = r.sync_tolerance_ms {
            check_tolerance(x, "sync_tolerance_ms")?;
        }
        let mut s = self.session(c)?;
        let before = s.project.state().settings.sync_tolerance();
        let settings = merge_settings(s.project.state().settings.clone(), r);
        let after = settings.sync_tolerance();
        // A new tolerance re-judges every stored prediction: the open
        // sync-step items are made again in the same node.
        let mut ops = vec![Op::SetSettings { settings }];
        if (after - before).abs() > 1e-9 {
            ops.extend(crate::predict::rejudge_ops(s.project.state(), after));
        }
        let op = if ops.len() == 1 {
            ops.remove(0)
        } else {
            Op::Batch { ops }
        };
        let head = s.apply(op, Actor::User)?;
        self.emit_head(head);
        self.project_info()
    }

    /// Tool health (overrides, versions, caveats).
    pub fn tools_health(&self) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let h = s.tools.health();
        Ok(json!({
            "report": h.to_string(),
            "blocking": h.blocking().iter().map(|t| t.name()).collect::<Vec<_>>(),
        }))
    }

    // ------------------------------------------------------------ sources

    pub fn sources_import(&self, c: &Caller, r: &ImportReq) -> ApiResult<ImportResp> {
        let mut s = self.fit_session(Some(c), &r.ep, &None)?;
        let abs = |p: &Path| crate::pipeline::absolute(p).map_err(ApiError::from);
        let base = abs(&r.base)?;
        let reference = StreamRef {
            path: abs(r.reference.as_deref().unwrap_or(&r.base))?,
            stream: r.ref_stream.clone(),
        };
        let dub = StreamRef {
            path: abs(&r.dub)?,
            stream: r.dub_stream.clone(),
        };
        let out = s.import(&base, reference, dub)?;
        let mut lines: Vec<String> = out.lines().map(str::to_string).collect();
        if !r.subs.is_empty() {
            let v: Vec<String> = r.subs.iter().map(|p| p.display().to_string()).collect();
            s.project
                .set_meta("dub_subs", &serde_json::to_string(&v)?)?;
            lines.push(format!("{} subtitle file(s) noted for mux", v.len()));
        }
        self.emit_head(s.project.head());
        Ok(ImportResp {
            lines,
            sources: serde_json::to_value(&s.project.state().sources)?,
        })
    }

    /// `base`, `reference`, `dub` (of the default fit), a source id
    /// (`#2` or `2`), or a path.
    fn source_path(&self, s: &Session, id: &str) -> ApiResult<PathBuf> {
        let st = s.project.state();
        let fs = || {
            st.default_fit_id()
                .and_then(|f| st.fit_sources(&f))
                .ok_or(ApiError::NotFound("no fitted track".into()))
        };
        Ok(match id {
            "base" => st
                .base_source()
                .ok_or(ApiError::NotFound("no sources".into()))?
                .path
                .clone(),
            "reference" | "ref" => fs()?.reference.path,
            "dub" => fs()?.dub.path,
            p if p.trim_start_matches('#').parse::<u32>().is_ok() => {
                let n: u32 = p.trim_start_matches('#').parse().expect("checked");
                st.source(n)
                    .ok_or_else(|| ApiError::NotFound(format!("no source {n}")))?
                    .path
                    .clone()
            }
            p => crate::pipeline::absolute(Path::new(p))?,
        })
    }

    pub fn source_probe(&self, r: &SourceReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let p = self.source_path(&s, &r.id)?;
        let src = s.prober().probe(&p)?;
        Ok(serde_json::to_value(src)?)
    }

    /// Import diagnostics: fps hint, CRC errors, mixed
    /// parameters, leading silence, first-frame-silent, clipping. The raw
    /// `findings` and, judged for this file, `notes` in plain words.
    pub fn diagnose_source(&self, r: &SourceReq) -> ApiResult<Value> {
        let mut s = Session::open(&self.path()?)?;
        let p = self.source_path(&s, &r.id)?;
        let is_base = r.id == "reference"
            || r.id == "base"
            || s.project.state().base_source().is_some_and(|x| x.path == p);
        let speed = measured_speed(&mut s, &p);
        let reference_duration_secs = match s.project.state().base_source() {
            Some(x) if r.id != "reference" && r.id != "base" && x.path != p => s
                .prober()
                .probe(&x.path)
                .ok()
                .and_then(|x| x.info.duration_secs),
            _ => None,
        };
        let imp = s.prober().import(
            &p,
            &probe::ImportOptions {
                demux: true,
                analysis: false,
                preview: true,
                reference_duration_secs,
            },
        )?;
        let notes = probe::notes::notes(
            &imp.findings,
            &imp.source.info,
            &probe::notes::NoteContext { is_base, speed },
        );
        Ok(json!({
            "path": p,
            "findings": imp.findings,
            "notes": notes,
            "audio_streams": imp.audio.iter().map(|a| a.stream_index).collect::<Vec<_>>(),
        }))
    }

    // ------------------------------------------------------------ analysis

    /// Sync analysis → derived EDL (a job; the accepted result is one
    /// history node).
    pub fn analyze_sync(&self, c: &Caller, r: &AnalyzeReq) -> ApiResult<JobStarted> {
        let ratio = r.ratio.as_deref().map(parse_ratio).transpose()?;
        let strategy = match r.speed_strategy.as_deref() {
            None | Some("auto") => edl::SpeedStrategy::Auto,
            Some("whole") | Some("whole_track") => edl::SpeedStrategy::WholeTrack,
            Some("patches") => edl::SpeedStrategy::Patches,
            Some(x) => {
                return Err(ApiError::Invalid(format!(
                    "speed_strategy '{x}': use auto, whole or patches"
                )));
            }
        };
        // Refuse a bad plan or limit before anything else.
        drift_options(None, r)?;
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        s.sources()?;
        let drift = drift_options(s.analysis(), r)?;
        let track = s.fit_id()?;
        let run = self.sync_run_of(&s, r, false)?;
        let path = s.project.path().to_owned();
        // Ad detection runs in this job after the match unless turned off,
        // so a Sync run from MCP, the CLI or a closed GUI ends with the ads
        // found.
        let ads = (r.ads != Some(false)).then(|| {
            self.ads_options(
                &s,
                &AdsDetectReq {
                    ep: r.ep.clone(),
                    track: Some(track.clone()),
                    llm: r.llm,
                    ..Default::default()
                },
            )
        });
        drop(s);
        self.submit_at(
            path,
            c,
            "analyze",
            format!("sync analysis {track}"),
            Some(track.clone()),
            move |s| {
                s.sync_run = run;
                let text = s.analyze_full(ratio, strategy, drift)?;
                // Subtitles that follow this audio could not sync before it
                // had an edit list: sync them now.
                s.stage(0.95, "syncing the subtitles that follow this track")?;
                let subs: Vec<Value> = s
                    .sync_followers(&track)
                    .into_iter()
                    .map(|(t, r)| match r {
                        Ok(d) => json!({ "track": t, "synced": d }),
                        Err(e) => json!({ "track": t, "error": e }),
                    })
                    .collect();
                // Ads after the match: their own progress band and stage
                // words ("ads · …"). A failure there keeps the analysis and
                // is reported; a stop stops the job.
                let ads = match ads {
                    Some(o) => {
                        let outer = s.progress.clone();
                        if let Some(p) = &outer {
                            let p = p.clone();
                            s.progress = Some(Arc::new(move |f: f32, m: &str| {
                                p(f, &format!("{ADS_STAGE}{m}"))
                            }));
                        }
                        s.stage(0.0, "starting")?;
                        let r = s.ads_detect(&o);
                        s.progress = outer;
                        match r {
                            Ok(rep) => json!({ "candidates": rep.candidates.len(), "review_items": rep.review_items, "summary": rep.summary }),
                            Err(e) if format!("{e:#}").contains("cancelled") => return Err(e),
                            Err(e) => json!({ "error": format!("{e:#}") }),
                        }
                    }
                    None => Value::Null,
                };
                let f = s.fit()?;
                Ok(json!({
                    "track": track,
                    "subtitles": subs,
                    "ads": ads,
                    "summary": text,
                    "review_open": f.unresolved_review().count(),
                    "edl_items": f.edl.as_ref().map_or(0, |e| e.items.len()),
                }))
            },
        )
    }

    /// `sync_predict` (a job): the predicted final sync of the fit's
    /// current edit list and its `sync_step` review items again, one
    /// history node.
    pub fn sync_predict(&self, c: &Caller, r: &EpReq) -> ApiResult<JobStarted> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        s.edl()?;
        let track = s.fit_id()?;
        let path = s.project.path().to_owned();
        drop(s);
        self.submit_at(
            path,
            c,
            "predict",
            format!("predicted sync {track}"),
            Some(track),
            move |s| s.sync_predict(),
        )
    }

    /// The reference check: how closely each fit matches each of the base's
    /// audio tracks; shown next to the reference, nothing is changed (a
    /// job).
    pub fn reference_check(&self, c: &Caller, r: &ReferenceCheckReq) -> ApiResult<JobStarted> {
        let path = self.ep_path(&r.ep)?;
        let s = Session::open(&path)?;
        if crate::refcheck::candidates(s.project.state()).len() < 2 {
            return Err(ApiError::Invalid(
                "the base has only one non-Ukrainian audio track: nothing to choose from".into(),
            ));
        }
        drop(s);
        let tracks = r.tracks.clone();
        self.submit_at(
            path,
            c,
            "reference_check",
            "reference check".into(),
            None,
            move |s| {
                let v = s.reference_check(tracks)?;
                Ok(json!({ "fits": v.into_iter().map(|(t, b)| json!({
                    "track": t,
                    "words": b.words(),
                    "best": b,
                })).collect::<Vec<_>>() }))
            },
        )
    }

    /// Measures the bitrate of audio tracks whose file has no bitrate tag
    /// (a job).
    pub fn bitrates_measure(&self, c: &Caller, r: &BitratesReq) -> ApiResult<JobStarted> {
        let path = self.ep_path(&r.ep)?;
        let tracks = r.tracks.clone();
        self.submit_at(path, c, "bitrates", "measure bitrates".into(), None, move |s| {
            let v = s.measure_bitrates(tracks)?;
            Ok(json!({ "measured": v.iter().map(|(t, k)| json!({"track": t, "bitrate_kbps": k})).collect::<Vec<_>>() }))
        })
    }

    /// One analysis job per fitted track of the layout, in parallel.
    pub fn analyze_all(&self, c: &Caller, r: &EpReq) -> ApiResult<Vec<JobStarted>> {
        let fits = Session::open(&self.ep_path(&r.ep)?)?
            .project
            .state()
            .active_fit_ids();
        if fits.is_empty() {
            return Err(ApiError::NotFound("no fitted tracks in the layout".into()));
        }
        fits.into_iter()
            .map(|t| {
                self.analyze_sync(
                    c,
                    &AnalyzeReq {
                        ep: r.ep.clone(),
                        track: Some(t),
                        ratio: None,
                        speed_strategy: None,
                        ..Default::default()
                    },
                )
            })
            .collect()
    }

    /// Re-derives the EDL from the (cached) analysis.
    pub fn edl_derive(&self, c: &Caller, r: &EpReq) -> ApiResult<JobStarted> {
        self.analyze_sync(
            c,
            &AnalyzeReq {
                ep: r.ep.clone(),
                track: r.track.clone(),
                ratio: None,
                speed_strategy: None,
                // A re-derive is not a Sync run: no ad detection.
                ads: Some(false),
                ..Default::default()
            },
        )
    }

    pub fn analysis_get(&self, r: &AnalysisGetReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let a = s
            .analysis()
            .cloned()
            .ok_or_else(|| ApiError::NotFound("no analysis yet: run analyze_sync".into()))?;
        let mut v = json!({
            "summary": a.summary,
            "residuals": a.residuals,
            "notes": a.notes,
            "ref_container_delay_secs": a.ref_container_delay_secs,
            "drift": a.drift,
            "pauses": a.pauses,
        });
        if let Ok(m) = s.matchmap()
            && m.is_variable()
        {
            v["speed_segments"] = serde_json::to_value(crate::pipeline::speed_segments(&m))?;
        }
        if r.detail {
            v["matchmap"] = serde_json::to_value(s.matchmap()?)?;
        }
        Ok(v)
    }

    pub fn detect_speed(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let m = s.matchmap()?;
        let hint = probe::diagnose::fps_hint(m.dub.duration_secs, m.reference.duration_secs);
        Ok(json!({
            "speed": m.speed,
            "exact_ratio": m.speed.ratio_name.as_deref().and_then(sync::exact_ratio),
            "duration_hint": hint,
            "segments": crate::pipeline::speed_segments(&m),
        }))
    }

    /// Per-segment speed: dub and reference ranges, exact ratio,
    /// pitch class and confidence of every matched segment, plus the
    /// EDL's speed plan.
    pub fn speed_segments(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let m = s.matchmap()?;
        let edl = s.edl().ok();
        Ok(json!({
            "variable": m.is_variable(),
            "segments": crate::pipeline::speed_segments(&m),
            "edl_mode": edl.map(|e| format!("{:?}", e.mode)),
            "speed_items": edl.map(|e| e.items.iter().filter(|i| i.speed().is_some()).count()),
            "notes": s.analysis().map(|a| a.notes.clone()).unwrap_or_default(),
        }))
    }

    // ------------------------------------------------------------ review

    pub fn review_list(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let fit = s.fit()?;
        let rate = fit.edl.as_ref().map_or(48_000, |e| e.rate) as f64;
        let items: Vec<Value> = fit
            .review
            .iter()
            .map(|i| {
                json!({
                    "id": i.id,
                    "kind": i.kind,
                    "message": i.message,
                    "start_secs": i.out_start as f64 / rate,
                    "end_secs": i.out_end as f64 / rate,
                    "options": i.options.iter().map(|o| json!({"name": o.name, "description": o.description})).collect::<Vec<_>>(),
                    "default_option": i.default_option,
                    "resolved": i.resolved,
                    "reason": i.reason,
                })
            })
            .collect();
        Ok(json!({ "track": s.fit_id()?, "items": items, "open": fit.unresolved_review().count() }))
    }

    pub fn review_accept(&self, c: &Caller, r: &ReviewItemReq) -> ApiResult<Value> {
        self.with_corpus(c, &r.ep, || self.review_accept_inner(c, r))
    }

    fn review_accept_inner(&self, c: &Caller, r: &ReviewItemReq) -> ApiResult<Value> {
        if let Some(more) = r.more.as_ref().filter(|m| !m.is_empty()) {
            return self.review_accept_many(c, r, more);
        }
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let item = s
            .fit()?
            .review
            .iter()
            .find(|i| i.id == r.item)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("no review item {}", r.item)))?;
        let opt = r.option.clone().unwrap_or(item.default_option.clone());
        let text = s.resolve(r.item, &opt)?;
        self.emit_head(s.project.head());
        Ok(json!({ "resolved": opt, "edl": text }))
    }

    /// One option for a review item in several fits, one history node. An
    /// item without that option is named in `skipped`; when none has it,
    /// nothing changes and the call fails.
    fn review_accept_many(
        &self,
        c: &Caller,
        r: &ReviewItemReq,
        more: &[ReviewRef],
    ) -> ApiResult<Value> {
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let st = s.project.state().clone();
        let mut list = vec![(s.fit_id()?, r.item)];
        for m in more {
            if !list.contains(&(m.track.clone(), m.item)) {
                list.push((m.track.clone(), m.item));
            }
        }
        let mut ops = Vec::new();
        let mut skipped = Vec::new();
        let mut chosen = String::new();
        for (t, id) in &list {
            let item = st
                .fits
                .get(t)
                .and_then(|f| f.review.iter().find(|i| i.id == *id));
            let Some(item) = item else {
                skipped.push(
                    json!({ "track": t, "item": id, "reason": format!("no review item {id}") }),
                );
                continue;
            };
            let opt = r.option.clone().unwrap_or(item.default_option.clone());
            if !item.option_names().contains(&opt.as_str()) {
                skipped.push(json!({ "track": t, "item": id, "reason": format!("it has no option '{opt}'") }));
                continue;
            }
            chosen = opt.clone();
            ops.push(Op::ResolveReview {
                item: *id,
                option: opt,
                track: Some(t.clone()),
            });
            if let Some(why) = r.reason.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
                ops.push(Op::SetReviewReason {
                    track: t.clone(),
                    item: *id,
                    reason: Some(why.to_string()),
                });
            }
        }
        if ops.is_empty() {
            return Err(ApiError::Invalid(format!(
                "nothing changed: {}",
                skipped
                    .iter()
                    .map(|x| x["reason"].as_str().unwrap_or("").to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            )));
        }
        let n = list.len() - skipped.len();
        let label = format!(
            "{} in {n} {}",
            chosen.replace('_', " "),
            if n == 1 { "dub" } else { "dubs" }
        );
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        Ok(json!({ "resolved": chosen, "label": label, "count": n, "skipped": skipped }))
    }

    /// Rejects the suggestion: `keep` (leave the dub as is) when offered,
    /// else the first non-default option.
    pub fn review_reject(&self, c: &Caller, r: &ReviewItemReq) -> ApiResult<Value> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let item = s
            .fit()?
            .review
            .iter()
            .find(|i| i.id == r.item)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("no review item {}", r.item)))?;
        let names = item.option_names();
        let opt = if names.contains(&"keep") && item.default_option != "keep" {
            "keep".to_string()
        } else {
            names
                .iter()
                .find(|n| **n != item.default_option)
                .map(|n| n.to_string())
                .ok_or_else(|| ApiError::Invalid("the item has no alternative".into()))?
        };
        drop(s);
        self.review_accept(
            c,
            &ReviewItemReq {
                ep: r.ep.clone(),
                track: r.track.clone(),
                item: r.item,
                option: Some(opt),
                more: None,
                reason: None,
            },
        )
    }

    /// Moves the EDL boundaries at a review item's start and end to new
    /// times (frame-snapped), as one history node.
    pub fn review_adjust(&self, c: &Caller, r: &ReviewAdjustReq) -> ApiResult<Value> {
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let track = s.fit_track()?;
        let fit = s.fit()?.clone();
        let edl = fit
            .edl
            .as_ref()
            .ok_or_else(|| ApiError::NotFound("no EDL".into()))?;
        let item = fit
            .review
            .iter()
            .find(|i| i.id == r.item)
            .ok_or_else(|| ApiError::NotFound(format!("no review item {}", r.item)))?;
        let n = edl.frame_samples.max(1) as i64;
        let snap = |t: f64| ((t * edl.rate as f64 / n as f64).round() as i64) * n;
        let mut ops = Vec::new();
        for (at, to) in [(item.out_start, snap(r.start)), (item.out_end, snap(r.end))] {
            if at == to {
                continue;
            }
            let b = edl
                .items
                .iter()
                .position(|i| i.out_start() == at)
                .filter(|&b| b > 0)
                .ok_or_else(|| {
                    ApiError::Invalid(format!(
                        "no movable EDL boundary at {:.3} s",
                        at as f64 / edl.rate as f64
                    ))
                })?;
            ops.push(Op::Edit {
                track: track.clone(),
                edit: EdlOp::MoveBoundary {
                    boundary: b,
                    delta: to - at,
                },
            });
        }
        if ops.is_empty() {
            return Ok(json!({"message": "nothing to move"}));
        }
        s.apply(Op::Batch { ops }, Actor::User)?;
        self.emit_head(s.project.head());
        Ok(json!({ "edl": s.edl()?.describe() }))
    }

    // ------------------------------------------------------------ edl

    pub fn edl_get(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let edl = s.edl()?;
        Ok(json!({ "describe": edl.describe(), "edl": edl }))
    }

    /// Applies EDL ops as ONE history node (an `Op::Batch`).
    pub fn edl_apply(&self, c: &Caller, r: &EdlApplyReq) -> ApiResult<Value> {
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let track = s.fit_track()?;
        let ops = r
            .ops
            .iter()
            .map(|v| {
                serde_json::from_value::<EdlOp>(v.clone())
                    .map(|edit| Op::Edit {
                        edit,
                        track: track.clone(),
                    })
                    .map_err(|e| ApiError::Invalid(format!("bad EDL op {v}: {e}")))
            })
            .collect::<ApiResult<Vec<_>>>()?;
        if ops.is_empty() {
            return Err(ApiError::Invalid("no ops".into()));
        }
        let head = s.apply(Op::Batch { ops }, Actor::User)?;
        self.emit_head(head);
        Ok(json!({ "describe": s.edl()?.describe() }))
    }

    // ------------------------------------------------------------ fill

    pub fn fill_estimate_gain(&self, r: &FillItemReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let edl = s.edl()?.clone();
        if !edl.items.get(r.item).is_some_and(|i| i.is_ref()) {
            return Err(ApiError::Invalid(format!(
                "EDL item {} is not a fill",
                r.item
            )));
        }
        let (mut rt, mut d) = s.load_tracks()?;
        let p = s.pcms_for(&edl, &mut rt, &mut d)?;
        let model =
            patch::OutputModel::new(&edl, &p.dub, &p.reference).map_err(anyhow::Error::from)?;
        let e = patch::estimate_gain(&model, r.item, &patch::GainParams::default())
            .ok_or_else(|| ApiError::Failed("no gain estimate (no dub context)".into()))?;
        Ok(serde_json::to_value(e)?)
    }

    pub fn fill_set(&self, c: &Caller, r: &FillSetReq) -> ApiResult<Value> {
        let mut s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let track = s.fit_track()?;
        let ch = s.edl()?.channels as usize;
        let widen = |v: &Vec<f32>| {
            if v.len() == 1 {
                vec![v[0]; ch]
            } else {
                v.clone()
            }
        };
        let mut ops = Vec::new();
        if let Some(g) = &r.gain_db {
            ops.push(Op::Edit {
                track: track.clone(),
                edit: EdlOp::SetGain {
                    item: r.item,
                    start_db: widen(g),
                    end_db: r.end_db.as_ref().map(widen),
                },
            });
        }
        if r.xfade_in_ms.is_some() || r.xfade_out_ms.is_some() {
            let cur = match s.edl()?.items.get(r.item) {
                Some(edl::EdlItem::Fill {
                    xfade_in_ms,
                    xfade_out_ms,
                    ..
                }) => (*xfade_in_ms, *xfade_out_ms),
                _ => (30.0, 30.0),
            };
            ops.push(Op::Edit {
                track: track.clone(),
                edit: EdlOp::SetCrossfade {
                    item: r.item,
                    in_ms: r.xfade_in_ms.unwrap_or(cur.0),
                    out_ms: r.xfade_out_ms.unwrap_or(cur.1),
                },
            });
        }
        if ops.is_empty() {
            return Err(ApiError::Invalid("nothing to set".into()));
        }
        let head = s.apply(Op::Batch { ops }, Actor::User)?;
        self.emit_head(head);
        Ok(json!({ "describe": s.edl()?.describe() }))
    }

    // ------------------------------------------------------------ fps

    pub fn fps_plan(&self, r: &FpsPlanReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let edl = s.edl()?;
        if edl.mode == Mode::Variable {
            let p = s.retime_plan(None)?;
            return Ok(
                json!({ "retime": true, "variable": true, "describe": p.describe(), "plan": p }),
            );
        }
        let cur = match edl.mode {
            Mode::Retime { num, den } => Some((num, den)),
            Mode::SameFps | Mode::Variable => None,
        };
        if let Some(want) = r.ratio.as_deref().map(parse_ratio).transpose()?
            && Some(want) != cur
        {
            return Err(ApiError::Invalid(format!(
                "the EDL is {}; run analyze_sync with ratio {}/{} first",
                cur.map_or("same-fps".into(), |(a, b)| format!("retimed {a}/{b}")),
                want.0,
                want.1
            )));
        }
        if cur.is_none() {
            return Ok(json!({
                "retime": false,
                "message": "same fps: no retime needed (use render_plan)",
            }));
        }
        let p = s.retime_plan(None)?;
        Ok(json!({ "retime": true, "describe": p.describe(), "plan": p }))
    }

    pub fn fps_check_pitch(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let out = s.rendered()?;
        if !out.retime {
            return Ok(json!({"message": "the last render was same-fps: pitch is untouched"}));
        }
        let rr: RetimeRender =
            serde_json::from_slice(&std::fs::read(sidecar(&out.output, "render.json"))?)?;
        Ok(json!({ "pitch": rr.record.pitch, "pitch_items": rr.record.pitch_items }))
    }

    // ------------------------------------------------------------ render

    fn plan_of(&self, s: &Session, out: Option<PathBuf>) -> ApiResult<(RenderPlanResp, PathBuf)> {
        plan_of_session(s, out)
    }

    /// Units + encode budget + exact commands.
    pub fn render_plan(&self, r: &EpReq) -> ApiResult<RenderPlanResp> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        Ok(self.plan_of(&s, None)?.0)
    }

    /// Gated: returns `pending_approval` with the plan unless the approver
    /// approves at once.
    pub fn render(&self, c: &Caller, r: &RenderReq) -> ApiResult<GateOutcome> {
        self.require_current(&r.ep)?;
        let (req, fr, summary, overwrites) = self.prepare_render(c, r)?;
        let mut kinds = vec![GateKind::Render];
        if overwrites {
            kinds.push(GateKind::Overwrite);
        }
        let plain = json!({ "what": "render", "render": fr });
        self.gate(c, kinds, summary, plain, GatedOp::Render(req))
    }

    /// Every fitted track of the output (or `tracks`) under ONE approval:
    /// each is checked as `render` checks it; a refused one is named and
    /// nothing is asked. Approving starts one job per track.
    pub fn render_all(&self, c: &Caller, r: &RenderAllReq) -> ApiResult<GateOutcome> {
        self.require_current(&r.ep)?;
        let fits = match &r.tracks {
            Some(t) if !t.is_empty() => t.clone(),
            _ => {
                let path = self.ep_path(&r.ep)?;
                Session::open(&path)?.project.state().active_fit_ids()
            }
        };
        if fits.is_empty() {
            return Err(ApiError::Invalid(
                "nothing to render: no fitted track in the output".into(),
            ));
        }
        let mut reqs = Vec::new();
        let mut renders = Vec::new();
        let mut summary = String::new();
        let mut overwrite = false;
        let mut refused = Vec::new();
        for f in &fits {
            let one = RenderReq {
                ep: r.ep.clone(),
                track: Some(f.clone()),
                out: None,
                no_qc: r.no_qc,
                no_sync: r.no_sync,
                accept_suggestions: r.accept_suggestions,
            };
            match self.prepare_render(c, &one) {
                Ok((req, fr, s, ow)) => {
                    reqs.push(req);
                    renders.push(fr);
                    summary.push_str(&s);
                    overwrite |= ow;
                }
                Err(e) => refused.push(e.to_string()),
            }
        }
        if !refused.is_empty() {
            return Err(ApiError::Invalid(format!(
                "render is blocked:\n  {}",
                refused.join("\n  ")
            )));
        }
        let total: f64 = renders
            .iter()
            .filter_map(|x| x.pointer("/plan/reencoded_secs").and_then(Value::as_f64))
            .sum();
        let mut kinds = vec![GateKind::Render];
        if overwrite {
            kinds.push(GateKind::Overwrite);
        }
        let plain =
            json!({ "what": "render_batch", "renders": renders, "reencoded_total_secs": total });
        self.gate(
            c,
            kinds,
            summary,
            plain,
            GatedOp::RenderBatch { renders: reqs },
        )
    }

    /// The checks of one render request and what its approval shows: the
    /// request to run, the fit's render overview, the summary lines and
    /// whether it overwrites.
    fn prepare_render(
        &self,
        c: &Caller,
        r: &RenderReq,
    ) -> ApiResult<(RenderReq, Value, String, bool)> {
        let fit = self.fit_session(None, &r.ep, &r.track)?.fit_id()?;
        // Nothing is rendered from unconfirmed suggestions.
        if r.accept_suggestions {
            self.decisions_confirm(
                c,
                &DecisionsConfirmReq {
                    ep: r.ep.clone(),
                    track: Some(fit.clone()),
                    include_needs: Some(false),
                },
            )?;
        }
        let s = self.fit_session(Some(c), &r.ep, &Some(fit.clone()))?;
        let (sug, _) = crate::steps::open_decisions(s.project.state(), &fit);
        if sug > 0 {
            return Err(ApiError::Invalid(format!(
                "render is blocked: {}: {sug} suggestion{} not confirmed. Confirm them (decision_set, decisions_confirm) or render with accept_suggestions",
                crate::roles::track_name(s.project.state(), &fit),
                if sug == 1 { "" } else { "s" }
            )));
        }
        let (plan, out) = self.plan_of(&s, r.out.clone())?;
        if !plan.blocked.is_empty() {
            return Err(ApiError::Invalid(format!(
                "render is blocked:\n  {}",
                plan.blocked.join("\n  ")
            )));
        }
        let mut summary = format!("RENDER {}\n{}", out.display(), plan.describe);
        let overwrites = out.exists();
        if overwrites {
            summary.push_str(&format!("OVERWRITES {}\n", out.display()));
        }
        let mut req = r.clone();
        req.out = Some(out.clone());
        req.track = Some(fit.clone());
        req.accept_suggestions = false;
        drop(s);
        let mut fr = self.render_overview(&EpReq {
            ep: r.ep.clone(),
            track: Some(fit),
        })?["fits"][0]
            .take();
        fr["output_name"] = json!(out.file_name().map(|x| x.to_string_lossy().into_owned()));
        fr["overwrites"] = json!(overwrites);
        Ok((req, fr, summary, overwrites))
    }

    fn start_render(&self, c: &Caller, r: RenderReq) -> ApiResult<JobStarted> {
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        let track = s.fit_id()?;
        let kind = if s.is_retime() { "retime" } else { "render" };
        drop(s);
        self.submit(
            c,
            kind,
            format!(
                "{kind} {track} {}",
                r.out
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ),
            Some(track.clone()),
            move |s| {
                if s.is_retime() {
                    let (rr, qc) = s.render_retime(r.out, !r.no_qc, !r.no_sync)?;
                    Ok(json!({
                        "kind": "retime",
                        "output": rr.output,
                        "compat": rr.compat,
                        "plan": rr.record.plan.describe(),
                        "pitch": rr.record.pitch,
                        "pitch_items": rr.record.pitch_items,
                        "tempo": rr.record.tempo,
                        "timings": rr.timings,
                        "ref_container_delay_ms": rr.ref_container_delay_secs * 1000.0,
                        "qc": qc.as_ref().map(|q| q.describe()),
                        "qc_overall": qc.as_ref().map(|q| q.overall()),
                    }))
                } else {
                    let (rec, qc) = s.render(r.out, !r.no_qc, !r.no_sync)?;
                    Ok(json!({
                        "kind": "same_fps",
                        "output": rec.output,
                        "encoder": rec.encoder,
                        "encoder_notes": rec.encoder_notes,
                        "budget": rec.plan.budget,
                        "patches": rec.patches.len(),
                        "rounds": rec.rounds,
                        "auto_bridges": rec.auto_bridges,
                        "ref_container_delay_ms": rec.ref_container_delay_secs * 1000.0,
                        "qc": qc.as_ref().map(|q| q.describe()),
                        "qc_overall": qc.as_ref().map(|q| q.overall()),
                    }))
                }
            },
        )
    }

    // ------------------------------------------------------------ qc

    /// QC of the last render (a job: the sync check re-analyses).
    pub fn qc_run(&self, c: &Caller, r: &QcRunReq) -> ApiResult<JobStarted> {
        let with_sync = r.checks.is_empty() || r.checks.iter().any(|c| c == "sync");
        let s = self.fit_session(Some(c), &r.ep, &r.track)?;
        s.rendered()?;
        let track = s.fit_id()?;
        let path = s.project.path().to_owned();
        drop(s);
        self.submit_at(
            path,
            c,
            "qc",
            format!("QC of {track}"),
            Some(track.clone()),
            move |s| {
                let q = if s.is_retime() {
                    let out = s.rendered()?.output;
                    let rr: RetimeRender =
                        serde_json::from_slice(&std::fs::read(sidecar(&out, "render.json"))?)?;
                    s.qc_retime(&rr, with_sync)?
                } else {
                    s.qc(with_sync)?
                };
                Ok(json!({ "describe": q.describe(), "overall": q.overall(), "report": q }))
            },
        )
    }

    /// The last render, QC and mux reports (also the episode report
    /// resource).
    pub fn qc_report(&self, r: &EpReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let read = |p: PathBuf| -> Option<Value> {
            std::fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
        };
        let mut v = json!({});
        if let Ok(out) = s.rendered() {
            v["output"] = json!(out.output);
            if let Some(q) = read(sidecar(&out.output, "qc.json")) {
                v["qc"] = q;
            }
            if let Some(rj) = read(sidecar(&out.output, "render.json")) {
                v["render"] = json!({
                    "kind": rj.get("kind").cloned().unwrap_or(json!("same_fps")),
                    "budget": rj.pointer("/plan/budget").cloned(),
                    "encoder": rj.get("encoder").cloned(),
                    "history_node": rj.get("history_node").cloned(),
                    "rounds": rj.get("rounds").cloned(),
                });
            }
        }
        if let Some(m) = s.project.meta("mux_output")?
            && let Some(mj) = read(sidecar(Path::new(&m), "mux.json"))
        {
            v["mux"] = json!({
                "output": m,
                "validation": mj.get("validation").cloned(),
                "sync": mj.get("sync").cloned(),
            });
        }
        if v.as_object().is_some_and(|o| o.is_empty()) {
            return Err(ApiError::NotFound("nothing rendered yet".into()));
        }
        Ok(v)
    }

    // ------------------------------------------------------------ subs

    pub fn subs_shift(&self, c: &Caller, r: &SubsShiftReq) -> ApiResult<GateOutcome> {
        check_ep(&r.ep)?;
        let out = crate::pipeline::absolute(&r.output)?;
        if out.exists() {
            let summary = format!(
                "subs_shift {} → {} OVERWRITES the existing file",
                r.input.display(),
                out.display()
            );
            let plain = json!({
                "what": "overwrite",
                "file_name": out.file_name().map(|x| x.to_string_lossy().into_owned()),
            });
            return self.gate(
                c,
                vec![GateKind::Overwrite],
                summary,
                plain,
                GatedOp::SubsShift(r.clone()),
            );
        }
        Ok(GateOutcome::Done {
            result: self.do_subs_shift(r)?,
        })
    }

    fn do_subs_shift(&self, r: &SubsShiftReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let edl = s.edl()?.clone();
        let m = s.matchmap()?;
        let map = subs::TimeMap::from_edl(
            &edl,
            r.src_delay_ms
                .map_or(m.dub.container_delay_secs, |x| x / 1000.0),
            r.out_delay_ms
                .map_or(m.reference.container_delay_secs, |x| x / 1000.0),
        );
        let rep = subs::shift_file(&r.input, &r.output, &map)?;
        Ok(json!({
            "report": rep.describe(),
            "output": r.output,
            "constant_shift_ms": map.constant_shift().map(|c| c * 1000.0),
        }))
    }

    // ------------------------------------------------------------ output

    /// The folder of the open project's muxed release file ("Open the
    /// folder"), if it has been muxed.
    pub fn muxed_folder(&self) -> ApiResult<Option<PathBuf>> {
        let s = Session::open(&self.path()?)?;
        Ok(s.project
            .meta("mux_output")?
            .map(PathBuf::from)
            .and_then(|p| p.parent().map(Path::to_path_buf)))
    }

    /// MediaInfo of the muxed release file (or of `path`): the summary,
    /// the English text (Complete name = the file name), the cross-check
    /// against titles and the name, the video facts; `save` writes the
    /// text next to the muxed file.
    pub fn mediainfo(&self, r: &MediaInfoReq) -> ApiResult<Value> {
        let s = Session::open(&self.ep_path(&r.ep)?)?;
        let muxed = s.project.meta("mux_output")?.map(PathBuf::from);
        let file = match (&r.path, &muxed) {
            (Some(p), _) => p.clone(),
            (None, Some(m)) => m.clone(),
            (None, None) => {
                return Err(ApiError::NotAvailable {
                    what: "MediaInfo of the release file".into(),
                    until: "the mux has run".into(),
                });
            }
        };
        if !file.is_file() {
            return Err(ApiError::Invalid(format!(
                "{}: no such file",
                file.display()
            )));
        }
        let mut v = release_check::mediainfo_json(&s.tools, &file, None)?;
        let text = v["text"].as_str().unwrap_or_default().to_string();
        let file_name = file
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        let same = |a: &Path, b: &Path| {
            a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
        };
        let is_output = muxed.as_deref().is_some_and(|m| same(m, &file));
        let saved = if r.save {
            if !is_output {
                return Err(ApiError::Invalid(
                    "Save is only for the muxed release file: nothing is written next to a source"
                        .into(),
                ));
            }
            let out = file.with_file_name(format!("{file_name}.mediainfo.txt"));
            std::fs::write(&out, &text)
                .map_err(|e| ApiError::Failed(format!("writing {}: {e}", out.display())))?;
            Some(out)
        } else {
            None
        };
        v["path"] = json!(file);
        v["file_name"] = json!(file_name);
        v["is_output"] = json!(is_output);
        v["saved"] = json!(saved);
        Ok(v)
    }

    pub fn naming_preview(&self, r: &NamingPreviewReq) -> ApiResult<NamingResp> {
        check_ep(&r.ep)?;
        let s = Session::open(&self.path()?)?;
        let args = naming_args(&r.naming);
        if r.base.is_none() && s.rendered().is_ok() {
            let plan = s.mux_plan(&MuxOptions {
                naming: args,
                ..Default::default()
            })?;
            let release = plan.release.release();
            return Ok(NamingResp {
                name_errors: mux::name::check(&release)
                    .into_iter()
                    .map(|f| f.message)
                    .collect(),
                release,
                file_name: plan.file_name,
                mkv_title: plan.mkv_title,
                track_titles: plan.titles,
            });
        }
        let base = match &r.base {
            Some(b) => b.clone(),
            None => s.sources()?.base.clone(),
        };
        naming_from_base(&s.tools, &args, &base)
    }

    /// The fitted tracks whose last QC has a failing check, as "<name>
    /// (<check>, <check>)".
    fn failed_checks(&self, ep: &Option<String>) -> ApiResult<Vec<String>> {
        Ok(self.qc_findings(ep)?.0)
    }

    /// The failing checks (as [`failed_checks`](Self::failed_checks)) and
    /// the QC findings kept on purpose, as "<name>: <check> <from>–<to> —
    /// <reason>".
    fn qc_findings(&self, ep: &Option<String>) -> ApiResult<(Vec<String>, Vec<String>)> {
        let ov = self.render_overview(&EpReq {
            ep: ep.clone(),
            track: None,
        })?;
        let mut kept = Vec::new();
        for f in ov["fits"].as_array().into_iter().flatten() {
            for l in f["qc"]["lines"].as_array().into_iter().flatten() {
                for b in l["beds"].as_array().into_iter().flatten() {
                    if let Some(why) = b["kept"].as_str() {
                        kept.push(format!(
                            "{}: {} {}–{} — {why}",
                            f["name"].as_str().unwrap_or(""),
                            l["name"].as_str().unwrap_or(""),
                            crate::editor::short_tc(b["start_secs"].as_f64().unwrap_or(0.0)),
                            crate::editor::short_tc(b["end_secs"].as_f64().unwrap_or(0.0)),
                        ));
                    }
                }
            }
        }
        let failed = ov["fits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["qc"]["overall"] == "fail")
            .map(|f| {
                let checks: Vec<&str> = f["qc"]["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|l| l["status"] == "fail")
                    .filter_map(|l| l["name"].as_str())
                    .collect();
                format!(
                    "{} ({})",
                    f["name"].as_str().unwrap_or(""),
                    checks.join(", ")
                )
            })
            .collect();
        Ok((failed, kept))
    }

    /// Gated: the mux plan (names, titles, exact commands) is the summary.
    pub fn mux(&self, c: &Caller, r: &MuxReq) -> ApiResult<GateOutcome> {
        self.require_current(&r.ep)?;
        // A failing QC check blocks unless overridden with a reason, or the
        // reason is asked at approval.
        let (failed, kept) = self.qc_findings(&r.ep)?;
        let reason = r
            .qc_override
            .as_deref()
            .map(str::trim)
            .filter(|x| !x.is_empty());
        if !failed.is_empty() && reason.is_none() && !r.reason_at_approval {
            return Err(ApiError::Invalid(format!(
                "mux is blocked: a check failed for {}. Render again, or mux with a reason (qc_override)",
                failed.join("; ")
            )));
        }
        let s = self.session(c)?;
        let plan = mux_plan_for(&s, r)?;
        let mut kinds = vec![GateKind::Mux];
        let mut summary = format!("MUX\n{}", plan.describe(&s.tools));
        if plan.spec.output.exists() {
            kinds.push(GateKind::Overwrite);
            summary.push_str(&format!("OVERWRITES {}\n", plan.spec.output.display()));
        }
        if let Some(x) = reason {
            summary.push_str(&format!("QC OVERRIDE: {x}\n"));
        }
        // Findings kept on purpose, with their stored reasons.
        for k in &kept {
            summary.push_str(&format!("QC KEPT: {k}\n"));
        }
        let folder = plan
            .spec
            .output
            .parent()
            .and_then(|p| p.file_name())
            .map(|f| f.to_string_lossy().into_owned());
        drop(s);
        let prev = self
            .output_preview(&NamingPreviewReq {
                ep: r.ep.clone(),
                naming: r.naming.clone(),
                base: None,
            })
            .unwrap_or(Value::Null);
        // What the mux dialog lists.
        let plain = json!({
            "what": "mux",
            "file_name": prev["file_name"], "tracks": prev["tracks"], "counts": prev["counts"],
            "overwrites": prev["output_exists"], "qc_override": reason, "qc_failed": failed, "qc_kept": kept,
            "needs_reason": !failed.is_empty() && reason.is_none(),
            "chapters": prev["chapter_list"].as_array().map_or(0, Vec::len),
            "chapters_edited": prev["chapters_edited"], "chapters_from_words": prev["chapters_from_words"],
            "cover": prev["cover"], "fonts": prev["fonts"], "tags": prev["tags"], "folder": folder,
        });
        self.gate(c, kinds, summary, plain, GatedOp::Mux(Box::new(r.clone())))
    }

    fn start_mux(&self, c: &Caller, r: MuxReq) -> ApiResult<JobStarted> {
        // The findings kept on purpose go into `mux.json`.
        let kept = self.qc_findings(&r.ep).map(|x| x.1).unwrap_or_default();
        self.submit(c, "mux", "mux".into(), None, move |s| {
            s.stage(0.0, "building the mux plan")?;
            let plan = mux_plan_for(s, &r)?;
            s.stage(0.1, "mkvmerge")?;
            let rep = s.mux_run(&plan, !r.no_sync)?;
            if let Some(x) = r
                .qc_override
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty())
            {
                s.project.set_meta("qc_override", x)?;
                let p = sidecar(&rep.run.output, "mux.json");
                if let Ok(mut v) = std::fs::read(&p)
                    .map_err(anyhow::Error::from)
                    .and_then(|b| Ok(serde_json::from_slice::<Value>(&b)?))
                {
                    v["qc_override"] = json!(x);
                    std::fs::write(&p, serde_json::to_vec_pretty(&v)?)?;
                }
            } else {
                s.project.set_meta("qc_override", "")?;
            }
            if !kept.is_empty() {
                let p = sidecar(&rep.run.output, "mux.json");
                if let Ok(mut v) = std::fs::read(&p)
                    .map_err(anyhow::Error::from)
                    .and_then(|b| Ok(serde_json::from_slice::<Value>(&b)?))
                {
                    v["qc_kept"] = json!(kept);
                    std::fs::write(&p, serde_json::to_vec_pretty(&v)?)?;
                }
            }
            s.project
                .set_meta("mux_output", &rep.run.output.to_string_lossy())?;
            s.project
                .set_meta("muxed", &rep.run.output.to_string_lossy())?;
            Ok(json!({
                "output": rep.run.output,
                "validation": rep.validation.describe(),
                "passes": rep.validation.passes(),
                "sync": rep.sync.as_ref().map(|x| x.message.clone()),
                "sync_pass": rep.sync.as_ref().map(|x| x.pass),
                "tracks": rep.tracks.iter().map(|t| t.message.clone()).collect::<Vec<_>>(),
                "tracks_pass": rep.tracks.iter().all(|t| t.pass),
                "mkvmerge_warnings": rep.run.mkvmerge_warnings,
                "retitled": mux::mediainfo::retitle_words(&rep.after_mux.retitled),
                "mediainfo": rep.after_mux.summary,
                "mediainfo_error": rep.after_mux.error,
            }))
        })
    }

    /// Gated (delete): removes the project's cache folder (all of it can be
    /// regenerated).
    pub fn cache_clear(&self, c: &Caller) -> ApiResult<GateOutcome> {
        let s = Session::open(&self.path()?)?;
        let d = s.project.cache_dir();
        self.gate(
            c,
            vec![GateKind::Delete],
            format!("DELETE the cache folder {}", d.display()),
            json!({ "what": "delete", "text": "Delete the project's cache (everything in it can be made again)." }),
            GatedOp::CacheClear,
        )
    }

    // ------------------------------------------------------------ history

    pub fn history_list(&self) -> ApiResult<Vec<NodeInfo>> {
        let p = Project::open(&self.path()?)?;
        Ok(p.history()?)
    }

    pub fn undo(&self) -> ApiResult<HeadResp> {
        let mut p = Project::open(&self.path()?)?;
        let r = p.undo()?;
        self.emit_head(p.head());
        Ok(HeadResp {
            head: p.head(),
            message: match r {
                Some(n) => format!("HEAD → {n}"),
                None => "already at the root".into(),
            },
        })
    }

    pub fn redo(&self) -> ApiResult<HeadResp> {
        let mut p = Project::open(&self.path()?)?;
        let r = p.redo()?;
        self.emit_head(p.head());
        Ok(HeadResp {
            head: p.head(),
            message: match r {
                Some(n) => format!("HEAD → {n}"),
                None => "nothing to redo".into(),
            },
        })
    }

    /// HEAD to a node, or a whole batch reverted (HEAD to the parent of its
    /// first node).
    pub fn revert(&self, r: &RevertReq) -> ApiResult<HeadResp> {
        let mut p = Project::open(&self.path()?)?;
        let message = match (r.node, &r.batch) {
            (Some(n), None) => {
                p.revert(n)?;
                format!("HEAD → {n}")
            }
            (None, Some(b)) => {
                let n = p.batch_nodes(b)?.len();
                let h = p.revert_batch(b)?;
                format!("batch '{b}' ({n} node(s)) reverted: HEAD → {h}")
            }
            _ => {
                return Err(ApiError::Invalid(
                    "give exactly one of node or batch".into(),
                ));
            }
        };
        self.emit_head(p.head());
        Ok(HeadResp {
            head: p.head(),
            message,
        })
    }

    pub fn checkpoint(&self, r: &LabelReq) -> ApiResult<HeadResp> {
        let mut p = Project::open(&self.path()?)?;
        p.checkpoint(&r.label)?;
        Ok(HeadResp {
            head: p.head(),
            message: format!("labelled node {} '{}'", p.head(), r.label),
        })
    }

    // ------------------------------------------------------------ jobs

    /// This process's jobs plus the project's persisted history.
    pub fn jobs_list(&self) -> ApiResult<Vec<JobRecord>> {
        let mut all: BTreeMap<i64, JobRecord> = BTreeMap::new();
        if let Ok(st) = self.store() {
            for r in st.list()? {
                all.insert(r.id, r);
            }
        }
        // Live records (fresher progress) win over the stored ones.
        for r in self.inner.jobs.list() {
            all.insert(r.id, r);
        }
        Ok(all.into_values().collect())
    }

    /// A job's record; with `wait_secs`, waits (polling) up to that long
    /// for it to finish.
    pub fn job_status(&self, r: &JobReq) -> ApiResult<JobRecord> {
        let deadline =
            Instant::now() + Duration::from_secs_f64(r.wait_secs.unwrap_or(0.0).max(0.0));
        loop {
            let rec = match self.inner.jobs.get(r.id) {
                Some(x) => x,
                None => self
                    .store()
                    .ok()
                    .and_then(|s| s.list().ok())
                    .and_then(|l| l.into_iter().find(|x| x.id == r.id))
                    .ok_or_else(|| ApiError::NotFound(format!("no job {}", r.id)))?,
            };
            if rec.state.is_finished() || Instant::now() >= deadline {
                return Ok(rec);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn job_cancel(&self, r: &JobReq) -> ApiResult<JobRecord> {
        Ok(self.inner.jobs.cancel(r.id)?)
    }

    /// A job's stages and tool log: live for this process's jobs, else the
    /// copy persisted in the project.
    pub fn job_log(&self, r: &JobLogReq) -> ApiResult<Value> {
        let rec = self.job_status(&JobReq {
            id: r.id,
            wait_secs: None,
        })?;
        let log = match self.inner.jobs.log(r.id) {
            Some(l) => Some(l),
            None => self
                .store()
                .ok()
                .and_then(|s| s.load_log(r.id).ok().flatten()),
        };
        let mut log = log.unwrap_or_else(|| jobs::JobLog::new(r.id));
        let text = log.to_text(r.tail);
        if let Some(t) = r.tail {
            for run in &mut log.runs {
                let n = run.lines.len();
                run.lines.drain(..n.saturating_sub(t));
            }
        }
        Ok(json!({
            "job": rec.id,
            "kind": rec.kind,
            "label": rec.label,
            "state": rec.state,
            "track": rec.track,
            "started_ts": rec.started_ts,
            "finished_ts": rec.finished_ts,
            "stages": rec.stages,
            "error": rec.error,
            "runs": log.runs,
            "dropped_runs": log.dropped_runs,
            "text": text,
        }))
    }

    /// The app log's recent lines of this process.
    pub fn log_recent(&self, r: &LogRecentReq) -> ApiResult<Value> {
        let f = r.filter()?;
        let lines = applog::recent(&f);
        Ok(json!({
            "lines": lines,
            "last_seq": applog::last_seq(),
            "level": applog::level(),
            "file": applog::current_file(),
            "folder": applog::log_dir(),
        }))
    }

    /// Records one MCP call in the open project's session log; a no-op
    /// without a project or with the setting off.
    pub fn session_log_append(&self, call: &crate::sessions::McpCall) {
        if !applog::AppSettings::load().mcp_session_log {
            return;
        }
        let Ok(p) = self.path() else { return };
        if let Err(e) = crate::sessions::append(&p, call) {
            tracing::warn!(target: "mcp", "session log not written: {e}");
        }
    }

    /// The open project's recorded MCP calls.
    pub fn session_log(&self, r: &SessionLogReq, current: Option<&str>) -> ApiResult<Value> {
        let p = self.path()?;
        let fail = |e: rusqlite::Error| ApiError::Failed(format!("session log: {e}"));
        if r.sessions.unwrap_or(false) {
            let v = crate::sessions::sessions(&p).map_err(fail)?;
            return Ok(json!({ "sessions": v, "current": current }));
        }
        let session = r.session.clone().or_else(|| current.map(str::to_string));
        let limit = r
            .limit
            .unwrap_or(500)
            .clamp(1, crate::sessions::KEPT_CALLS as usize);
        let calls = crate::sessions::calls(&p, session.as_deref(), limit).map_err(fail)?;
        Ok(json!({ "session": session, "current": current, "calls": calls }))
    }

    /// Runs `f` (an op that may decide ad candidates) and appends a
    /// corpus record for every candidate whose decision appeared or
    /// changed; the saved marks go into the project metadata.
    pub(crate) fn with_corpus<T>(
        &self,
        c: &Caller,
        ep: &Option<String>,
        f: impl FnOnce() -> ApiResult<T>,
    ) -> ApiResult<T> {
        let on = crate::corpus::enabled() && matches!(c.actor, Actor::User | Actor::Mcp);
        let path = if on { self.ep_path(ep).ok() } else { None };
        let before = path
            .as_ref()
            .and_then(|p| Project::open(p).ok())
            .map(|p| crate::corpus::decisions(p.state()));
        let out = f()?;
        if let (Some(p), Some(before)) = (path, before)
            && let Err(e) = self.corpus_record(&p, &before, c)
        {
            tracing::warn!(target: "project", "ad corpus not written: {e}");
        }
        Ok(out)
    }

    fn corpus_record(
        &self,
        path: &Path,
        before: &BTreeMap<String, String>,
        c: &Caller,
    ) -> ApiResult<()> {
        let pr = Project::open(path)?;
        let by = if c.actor == Actor::Mcp {
            "claude"
        } else {
            "user"
        };
        let name = path.file_name().map(|f| f.to_string_lossy().into_owned());
        let recs = crate::corpus::changed(before, pr.state(), by, name.as_deref());
        if recs.is_empty() {
            return Ok(());
        }
        let dir = crate::corpus::dir()
            .ok_or_else(|| ApiError::Failed("no app data folder for the ad corpus".into()))?;
        let mut marks: BTreeMap<String, crate::corpus::Mark> = pr
            .meta(crate::corpus::MARKS_KEY)?
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        for r in &recs {
            crate::corpus::append_in(&dir, r)?;
            tracing::info!(
                target: "project",
                "saved to ad corpus: {} {} by {} ({})",
                r.decision,
                r.category,
                r.by,
                r.studio.as_deref().or(r.source.as_deref()).unwrap_or("unknown")
            );
            marks.insert(
                format!("{}#{}", r.fit, r.candidate),
                crate::corpus::Mark {
                    category: r.category.clone(),
                    studio: r
                        .studio
                        .clone()
                        .or(r.source.clone())
                        .unwrap_or_else(|| "unknown studio".into()),
                    decision: r.decision.clone(),
                    ts_ms: r.ts_ms,
                },
            );
        }
        pr.set_meta(crate::corpus::MARKS_KEY, &serde_json::to_string(&marks)?)?;
        Ok(())
    }

    /// Changes a saved corpus record's category and/or studio (the user
    /// only): `key` is `"<fit>#<candidate>"` of the current project's (or
    /// episode `ep`'s) mark. The record moves to the new studio's file; the
    /// project's mark follows.
    pub fn ads_corpus_edit(
        &self,
        c: &Caller,
        ep: &Option<String>,
        key: &str,
        category: Option<&str>,
        studio: Option<&str>,
    ) -> ApiResult<crate::corpus::Mark> {
        if c.actor != Actor::User {
            return Err(ApiError::Approval(
                "only the user edits the ad corpus (Review → the corpus note)".into(),
            ));
        }
        if let Some(cat) = category
            && ads::classify::Category::parse(cat)
                .is_none_or(|x| x == ads::classify::Category::None)
        {
            return Err(ApiError::Invalid(format!("'{cat}' is not an ad category")));
        }
        let (fit, cand) = key
            .rsplit_once('#')
            .and_then(|(f, n)| Some((f, n.parse::<u32>().ok()?)))
            .ok_or_else(|| ApiError::Invalid(format!("'{key}' is not <fit>#<candidate>")))?;
        let path = self.ep_path(ep)?;
        let dir = crate::corpus::dir()
            .ok_or_else(|| ApiError::Failed("no app data folder for the ad corpus".into()))?;
        let name = path.file_name().map(|f| f.to_string_lossy().into_owned());
        let r = crate::corpus::edit_in(&dir, name.as_deref(), fit, cand, category, studio)
            .map_err(|e| ApiError::Failed(e.to_string()))?
            .ok_or_else(|| ApiError::NotFound(format!("no corpus record for {key}")))?;
        let pr = Project::open(&path)?;
        let mut marks = self.corpus_marks(&path);
        let m = crate::corpus::Mark {
            category: r.category.clone(),
            studio: r
                .studio
                .clone()
                .or(r.source.clone())
                .unwrap_or_else(|| "unknown studio".into()),
            decision: r.decision.clone(),
            ts_ms: r.ts_ms,
        };
        marks.insert(key.to_string(), m.clone());
        pr.set_meta(crate::corpus::MARKS_KEY, &serde_json::to_string(&marks)?)?;
        tracing::info!(target: "project", "ad corpus record {key} edited: {} · {}", m.category, m.studio);
        Ok(m)
    }

    /// The saved corpus marks of a project.
    pub(crate) fn corpus_marks(&self, path: &Path) -> BTreeMap<String, crate::corpus::Mark> {
        Project::open(path)
            .ok()
            .and_then(|p| p.meta(crate::corpus::MARKS_KEY).ok().flatten())
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default()
    }

    /// Logs the startup facts: version, platform, the app settings and
    /// every tool's path and status. Blocking (the tool probes): call it
    /// from a background thread.
    pub fn log_startup(&self, process: &str) {
        let st = applog::AppSettings::load();
        tracing::info!(
            target: "app",
            "{process} {} on {}/{}; data folder {}; log level {}; ad corpus {}; MCP session log {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            applog::data_dir().map(|d| d.display().to_string()).unwrap_or_else(|| "none".into()),
            st.log_level,
            if st.ads_corpus { "on" } else { "off" },
            if st.mcp_session_log { "on" } else { "off" },
        );
        match self.tools_status() {
            Ok(t) => {
                for r in &t.tools {
                    tracing::info!(
                        target: "tools",
                        "{}: {} · {} · {}",
                        r.tool,
                        r.status,
                        r.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "not found".into()),
                        r.version.as_deref().unwrap_or("version unknown")
                    );
                }
            }
            Err(e) => tracing::warn!(target: "tools", "tool health not read: {e}"),
        }
    }

    /// The ad corpus counts.
    pub fn ads_corpus_stats(&self) -> ApiResult<Value> {
        let dir = crate::corpus::dir();
        let studios = dir
            .as_deref()
            .map(crate::corpus::stats_in)
            .unwrap_or_default();
        Ok(json!({
            "enabled": crate::corpus::enabled(),
            "folder": dir,
            "entries": studios.iter().map(|s| s.entries).sum::<usize>(),
            "not_an_ad": studios.iter().map(|s| s.not_an_ad).sum::<usize>(),
            "studios": studios,
        }))
    }

    // ------------------------------------------------------------ approvals

    fn load_approvals(p: &Project) -> ApiResult<Vec<ApprovalRequest>> {
        Ok(match p.meta("approvals")? {
            Some(j) => serde_json::from_str(&j)?,
            None => vec![],
        })
    }

    fn save_approval(&self, req: &ApprovalRequest) -> ApiResult<()> {
        tracing::info!(
            target: "jobs",
            job = req.job_id,
            "approval {} ({}): {:?}, requested by {}",
            req.id,
            req.kinds.iter().map(|k| format!("{k:?}").to_lowercase()).collect::<Vec<_>>().join(", "),
            req.state,
            req.actor.as_str()
        );
        let _g = lock(&self.inner.approvals_lock);
        let p = Project::open(&self.path()?)?;
        let mut all = Self::load_approvals(&p)?;
        match all.iter_mut().find(|a| a.id == req.id) {
            Some(a) => *a = req.clone(),
            None => all.push(req.clone()),
        }
        // Keep the file small: the last 100.
        let n = all.len();
        if n > 100 {
            all.drain(..n - 100);
        }
        p.set_meta("approvals", &serde_json::to_string(&all)?)?;
        Ok(())
    }

    fn next_approval_id(&self) -> ApiResult<u64> {
        let p = Project::open(&self.path()?)?;
        Ok(Self::load_approvals(&p)?
            .iter()
            .map(|a| a.id)
            .max()
            .unwrap_or(0)
            + 1)
    }

    pub fn approvals_list(&self) -> ApiResult<Vec<ApprovalInfo>> {
        let p = Project::open(&self.path()?)?;
        Ok(Self::load_approvals(&p)?
            .iter()
            .map(ApprovalInfo::from)
            .collect())
    }

    fn gate(
        &self,
        c: &Caller,
        kinds: Vec<GateKind>,
        summary: String,
        plain: Value,
        op: GatedOp,
    ) -> ApiResult<GateOutcome> {
        let mut req = {
            let _g = lock(&self.inner.approvals_lock);
            ApprovalRequest {
                id: self.next_approval_id()?,
                kinds: kinds.clone(),
                summary: summary.clone(),
                plain,
                op,
                actor: c.actor,
                batch: c.batch.clone(),
                created_ts: jobs::now(),
                state: ApprovalState::Pending,
                job_id: None,
            }
        };
        match self.approver().review(&req) {
            Decision::Approve => {
                req.state = ApprovalState::Approved;
                let out = self.execute(c, &mut req)?;
                self.save_approval(&req)?;
                Ok(out)
            }
            Decision::Deny(reason) => {
                req.state = ApprovalState::Denied;
                self.save_approval(&req)?;
                Ok(GateOutcome::Denied { reason })
            }
            Decision::Defer => {
                self.save_approval(&req)?;
                let _ = self.inner.events.send(ApiEvent::ApprovalRequested {
                    approval: ApprovalInfo::from(&req),
                });
                Ok(GateOutcome::PendingApproval {
                    approval_id: req.id,
                    kinds,
                    summary,
                })
            }
        }
    }

    fn execute(&self, c: &Caller, req: &mut ApprovalRequest) -> ApiResult<GateOutcome> {
        // The work is recorded as the requester (an MCP render stays in its
        // MCP batch even when a human approves it).
        let requester = Caller {
            actor: req.actor,
            batch: req.batch.clone(),
        };
        let _ = c;
        Ok(match req.op.clone() {
            GatedOp::Render(r) => {
                let j = self.start_render(&requester, r)?;
                req.job_id = Some(j.job_id);
                GateOutcome::Started {
                    job_id: j.job_id,
                    kind: j.kind,
                }
            }
            GatedOp::RenderBatch { renders } => {
                let mut jobs = Vec::new();
                for r in renders {
                    let track = r.track.clone();
                    let j = self.start_render(&requester, r)?;
                    req.job_id.get_or_insert(j.job_id);
                    jobs.push(json!({ "track": track, "job_id": j.job_id, "kind": j.kind }));
                }
                GateOutcome::Done {
                    result: json!({ "jobs": jobs }),
                }
            }
            GatedOp::Mux(r) => {
                let j = self.start_mux(&requester, *r)?;
                req.job_id = Some(j.job_id);
                GateOutcome::Started {
                    job_id: j.job_id,
                    kind: j.kind,
                }
            }
            GatedOp::SubsShift(r) => GateOutcome::Done {
                result: self.do_subs_shift(&r)?,
            },
            GatedOp::CacheClear => {
                let d = Project::open(&self.path()?)?.cache_dir();
                if d.is_dir() {
                    std::fs::remove_dir_all(&d)?;
                }
                GateOutcome::Done {
                    result: json!({ "deleted": d }),
                }
            }
        })
    }

    fn pending(&self, id: u64) -> ApiResult<ApprovalRequest> {
        let p = Project::open(&self.path()?)?;
        let req = Self::load_approvals(&p)?
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| ApiError::NotFound(format!("no approval {id}")))?;
        if req.state != ApprovalState::Pending {
            return Err(ApiError::Approval(format!(
                "approval {id} is already {:?}",
                req.state
            )));
        }
        Ok(req)
    }

    /// Runs a pending gated operation.
    pub fn approve(&self, c: &Caller, id: &IdReq) -> ApiResult<GateOutcome> {
        self.approve_with(
            c,
            &ApproveReq {
                id: id.id,
                qc_override: None,
            },
        )
    }

    /// Runs a pending gated operation; a mux request takes the reason to
    /// mux although a check failed. A mux is refused, and stays
    /// pending, while a check fails and neither the request nor the
    /// approval has a reason.
    pub fn approve_with(&self, c: &Caller, a: &ApproveReq) -> ApiResult<GateOutcome> {
        let mut req = self.pending(a.id)?;
        if let GatedOp::Mux(m) = &mut req.op {
            let given = a
                .qc_override
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty());
            if let Some(x) = given {
                m.qc_override = Some(x.to_string());
                req.summary.push_str(&format!("QC OVERRIDE: {x}\n"));
                req.plain["qc_override"] = json!(x);
                req.plain["needs_reason"] = json!(false);
            }
            let has = m
                .qc_override
                .as_deref()
                .is_some_and(|x| !x.trim().is_empty());
            if !has {
                let failed = self.failed_checks(&m.ep)?;
                if !failed.is_empty() {
                    return Err(ApiError::Approval(format!(
                        "approval {} needs a reason: a check failed for {}. Approve with qc_override, or render again",
                        a.id,
                        failed.join("; ")
                    )));
                }
            }
        }
        if !self.approver().may_approve(&req, c.actor) {
            return Err(ApiError::Approval(format!(
                "approval {} needs a human: run `dubfit -p {} approve {}` (or start the MCP server with --allow-render)",
                req.id,
                self.path()?.display(),
                req.id
            )));
        }
        req.state = ApprovalState::Approved;
        tracing::info!(target: "jobs", "approval {} approved by {}", req.id, c.actor.as_str());
        let out = self.execute(c, &mut req)?;
        self.save_approval(&req)?;
        let _ = self.inner.events.send(ApiEvent::ApprovalResolved {
            approval: ApprovalInfo::from(&req),
        });
        Ok(out)
    }

    pub fn deny(&self, id: &IdReq) -> ApiResult<ApprovalInfo> {
        let mut req = self.pending(id.id)?;
        req.state = ApprovalState::Denied;
        self.save_approval(&req)?;
        let info = ApprovalInfo::from(&req);
        let _ = self.inner.events.send(ApiEvent::ApprovalResolved {
            approval: info.clone(),
        });
        Ok(info)
    }

    // ------------------------------------------------------------ player

    fn player(&self) -> ApiResult<Arc<dyn Player>> {
        self.inner
            .player
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(ApiError::GuiNotAttached)
    }

    pub fn player_seek(&self, r: &PlayerSeekReq) -> ApiResult<Value> {
        self.player()?.seek(r.t).map_err(ApiError::Failed)?;
        Ok(json!({"ok": true}))
    }

    pub fn player_play(&self, r: &PlayerPlayReq) -> ApiResult<Value> {
        self.player()?
            .play(&r.tracks, r.from)
            .map_err(ApiError::Failed)?;
        Ok(json!({"ok": true}))
    }

    pub fn player_mark(&self, r: &PlayerMarkReq) -> ApiResult<Value> {
        self.player()?
            .mark(r.t, &r.note)
            .map_err(ApiError::Failed)?;
        Ok(json!({"ok": true}))
    }

    // ------------------------------------------------------------ tools

    pub(crate) fn current_settings(&self) -> Settings {
        self.path()
            .ok()
            .and_then(|p| Project::open(&p).ok())
            .map(|p| p.state().settings.clone())
            .unwrap_or_default()
    }

    /// Sets or resets one tool's override (a settings change in history).
    pub fn tool_override_set(&self, c: &Caller, r: &ToolOverrideReq) -> ApiResult<ProjectInfo> {
        if tools::ToolId::from_name(&r.tool).is_none() {
            return Err(ApiError::Invalid(format!("unknown tool '{}'", r.tool)));
        }
        let mut s = self.session(c)?;
        let mut settings = s.project.state().settings.clone();
        match &r.path {
            Some(p) => {
                settings
                    .tool_overrides
                    .insert(r.tool.clone(), crate::pipeline::absolute(p)?);
            }
            None => {
                settings.tool_overrides.remove(&r.tool);
            }
        }
        let head = s.apply(Op::SetSettings { settings }, Actor::User)?;
        self.emit_head(head);
        self.project_info()
    }

    // ------------------------------------------------------------ markers

    pub fn markers_list(&self) -> ApiResult<Vec<project::Marker>> {
        let p = Project::open(&self.path()?)?;
        Ok(p.state().markers.iter().cloned().collect())
    }

    pub fn marker_add(&self, c: &Caller, r: &MarkerReq) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let head = s.apply(
            Op::AddMarker {
                at_secs: r.t,
                note: r.note.clone(),
            },
            Actor::User,
        )?;
        self.emit_head(head);
        let m = s.project.state().markers.last().cloned();
        Ok(json!({ "marker": m }))
    }

    pub fn marker_remove(&self, c: &Caller, r: &MarkerIdReq) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let head = s.apply(Op::RemoveMarker { id: r.id }, Actor::User)?;
        self.emit_head(head);
        Ok(json!({ "removed": r.id }))
    }

    // ------------------------------------------------------------ editor

    /// Everything the waveform editor draws and plays: the 48 kHz preview
    /// PCM of reference and dub (decoded on first use, then cached) with
    /// their peak pyramids, the EDL, review ranges, markers and the base
    /// video's timing. Slow the first time (decodes): call it off the UI
    /// thread.
    pub fn editor_view(&self, r: &EpReq) -> ApiResult<EditorView> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let edl = s.edl()?.clone();
        let (mut rt, mut dt) = s.load_tracks()?;
        let src = s.sources()?.clone();
        let base = s.prober().probe(&src.base)?;
        let video_fps = base
            .info
            .video()
            .and_then(|v| v.fps.as_ref())
            .map(|f| (f.num, f.den));
        let ref_label = rt.info.label.clone();
        let dub_label = dt.info.label.clone();
        let reference = take_pcm(&mut rt)?;
        let dub = s.model_dub_pcm(&edl, &mut dt)?;
        let track = |label: String, f: &patch::FilePcm| -> ApiResult<EditorTrack> {
            let path = f.file.path().to_owned();
            let stem = path
                .file_stem()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (peaks, _) = s.cache.get_or_produce::<_, pcm::PcmError>(
                "peaks",
                &format!("{stem}.peaks"),
                |tmp| pcm::PeakPyramid::build(&f.file).write(tmp),
            )?;
            Ok(EditorTrack {
                label,
                pcm: path,
                peaks,
                lead: f.lead,
                rate: f.file.sample_rate(),
                channels: f.file.channels(),
                frames: f.file.frames(),
            })
        };
        let st = s.project.state();
        let delay = s.analysis().map_or(0.0, |a| a.ref_container_delay_secs);
        let label_of = |t: &str| {
            st.pool_stream(t)
                .map(|(src, p)| {
                    format!(
                        "{t} {} {}",
                        p.map(|p| p.lang.as_str()).unwrap_or(""),
                        src.file_name()
                    )
                })
                .unwrap_or_else(|| t.to_string())
        };
        let fit_lanes = st
            .fit_ids()
            .into_iter()
            .filter_map(|t| {
                let e = st.fits[&t].edl.as_ref()?;
                Some(FitLane {
                    label: label_of(&t),
                    edl: serde_json::to_value(e).ok()?,
                    track: t,
                })
            })
            .collect();
        let cue_lanes = st
            .layout
            .iter()
            .filter(|t| t.kind == project::StreamKind::Subtitles)
            .filter_map(|t| {
                let cues = s.track_cues(&t.track).ok()?;
                let map = s.sub_time_map(&t.track).ok().flatten();
                let cues = cues
                    .into_iter()
                    .filter_map(|(a, b)| match &map {
                        Some(m) => m.map_span(a, b).map(|(x, y, _)| (x - delay, y - delay)),
                        None => Some((a - delay, b - delay)),
                    })
                    .collect();
                Some(CueLane {
                    track: t.track.clone(),
                    label: format!("{} subs", label_of(&t.track)),
                    cues,
                })
            })
            .collect();
        Ok(EditorView {
            track: s.fit_id()?,
            fit_lanes,
            cue_lanes,
            head: s.project.head(),
            edl: serde_json::to_value(&edl)?,
            reference: track(ref_label, &reference)?,
            dub: track(dub_label, &dub)?,
            base_video: src.base.clone(),
            video_fps,
            ref_container_delay_secs: s.analysis().map_or(0.0, |a| a.ref_container_delay_secs),
            review: self.review_list(&EpReq {
                ep: None,
                track: Some(s.fit_id()?),
            })?,
            markers: st.markers.iter().cloned().collect(),
        })
    }

    // ------------------------------------------------------------ resources

    /// `dubfit://episode/{id}/report`.
    pub fn episode_report(&self, ep: &str) -> ApiResult<Value> {
        let e = Some(ep.to_string());
        let path = self.ep_path(&e)?;
        let info = if Some(&path) == self.path().ok().as_ref() {
            serde_json::to_value(self.project_info()?)?
        } else {
            json!({ "path": path })
        };
        let report = self
            .qc_report(&EpReq {
                ep: e.clone(),
                track: None,
            })
            .ok();
        let provenance = self.provenance_get(&EpReq { ep: e, track: None }).ok();
        Ok(json!({ "project": info, "report": report, "provenance": provenance }))
    }
}

/// Release name, file name and MKV Title from a base file (no render).
pub fn naming_from_base(
    tools: &tools::Tools,
    args: &NamingArgs,
    base: &Path,
) -> ApiResult<NamingResp> {
    let m = mux::identify(tools, base).map_err(|e| ApiError::Failed(e.to_string()))?;
    let facts = mux::StreamFacts {
        format: String::new(),
        channels: String::new(),
        bitrate_kbps: None,
    };
    let r = crate::release::release_name(args, &m, &facts)?;
    let release = r.release();
    Ok(NamingResp {
        name_errors: mux::name::check(&release)
            .into_iter()
            .map(|f| f.message)
            .collect(),
        file_name: r.file_name("mkv"),
        mkv_title: if r.is_series() {
            r.episode_label().unwrap_or_default()
        } else {
            release.clone()
        },
        release,
        track_titles: vec![],
    })
}

/// The render plan of a session's selected fit (the body of
/// `render_plan`).
pub(crate) fn plan_of_session(
    s: &Session,
    out: Option<PathBuf>,
) -> ApiResult<(RenderPlanResp, PathBuf)> {
    let mut blocked = Vec::new();
    if let Err(e) = s.ensure_resolved() {
        blocked.push(format!("{e:#}"));
    }
    if s.is_retime() {
        let p = s.retime_plan(out.clone())?;
        blocked.extend(p.blocked.iter().cloned());
        let pol = s.format_policy(None).ok();
        let o = match out {
            Some(o) => crate::pipeline::absolute(&o)?,
            None => s.fitted_output_path(p.output.main.codec.extension()),
        };
        let variable = s.is_variable();
        let mut describe = drift_words(s);
        describe.push_str(&p.describe());
        if let Some(pol) = &pol {
            for l in &pol.lines {
                describe.push_str(&format!("policy [{:?}] {}\n", l.severity, l.message));
            }
        }
        return Ok((
            RenderPlanResp {
                kind: if variable { "variable" } else { "retime" }.into(),
                describe,
                budget: if variable {
                    json!({"reencoded": "100% (variable speed: the whole track, one generation)", "ratio": p.ratio})
                } else {
                    json!({"reencoded": "100% (retime: the whole track, one generation)"})
                },
                blocked,
                plan: serde_json::to_value(&p)?,
                drift: drift_value(s),
            },
            o,
        ));
    }
    let dub = s.dub_stream()?;
    let o = match out {
        Some(o) => crate::pipeline::absolute(&o)?,
        None => s.default_output(&dub),
    };
    let (enc_notes, plan) = match s.encoder(&dub) {
        Ok((enc, notes)) => {
            let scratch = s.project.cache_dir().join("tmp");
            (
                notes,
                s.plan(&dub, &s.saved_force_bridges())?.with_commands(
                    enc.as_ref(),
                    &dub.params,
                    &scratch,
                ),
            )
        }
        Err(e) => {
            let plan = s.plan(&dub, &s.saved_force_bridges())?;
            if plan.budget.reencoded_frames > 0 {
                blocked.push(format!("{e:#}"));
            }
            (vec![], plan)
        }
    };
    let mut describe = format!(
        "dub: {:?} {} Hz {} ch, {} kbps ({}), {} units\n",
        dub.params.codec,
        dub.params.sample_rate,
        dub.params.channels,
        dub.params.bitrate_kbps,
        if dub.params.vbr { "VBR" } else { "CBR" },
        dub.index.units.len()
    );
    for n in enc_notes {
        describe.push_str(&format!("note: {n}\n"));
    }
    // Format policies: DTS Express, Atmos, 44.1 kHz.
    if let Ok(pol) = s.format_policy(Some((&plan, &dub.index))) {
        for l in &pol.lines {
            describe.push_str(&format!("policy [{:?}] {}\n", l.severity, l.message));
        }
        blocked.extend(pol.blockers());
    }
    describe.push_str(&drift_words(s));
    describe.push_str(&plan.describe());
    Ok((
        RenderPlanResp {
            kind: "same_fps".into(),
            describe,
            budget: serde_json::to_value(&plan.budget)?,
            blocked,
            plan: serde_json::to_value(&plan)?,
            drift: drift_value(s),
        },
        o,
    ))
}

/// The drift plans of the fit's analysis as JSON, and in words in the
/// plan description.
fn drift_value(s: &Session) -> Option<Value> {
    s.analysis()
        .and_then(|a| a.drift.as_deref())
        .and_then(|d| serde_json::to_value(d).ok())
}

/// The two plans of a small drift in words.
fn drift_words(s: &Session) -> String {
    let Some(d) = s.analysis().and_then(|a| a.drift.as_deref()) else {
        return String::new();
    };
    let fc = &d.frame_copy;
    let mark = |c: edl::DriftChoice| if d.picked == c { "*" } else { " " };
    format!(
        "small drift {:+.1} ppm ({:.0} ms over the track){}; sync limit {:.0} ms ({})\n {} frame copy: worst sync {:.1} ms, {} frame correction(s){}{}\n {} full re-encode: exact speed {}/{}, sync < 1 ms, 100 % re-encoded\n {}\n",
        d.ppm,
        d.drift_ms,
        d.cause
            .as_ref()
            .map(|c| format!(", {}", c.text))
            .unwrap_or_default(),
        d.limit_ms,
        d.choice.as_str(),
        mark(edl::DriftChoice::FrameCopy),
        fc.worst_ms,
        fc.corrections,
        fc.reencoded_secs
            .map(|x| format!(", {x:.2} s re-encoded ({:.2} %)", fc.percent.unwrap_or(0.0)))
            .unwrap_or_default(),
        if fc.meets_limit {
            ""
        } else {
            " (over the limit)"
        },
        mark(edl::DriftChoice::Retime),
        d.retime.num,
        d.retime.den,
        d.reason
    )
}

/// The essentials of a fit's render plan (season dashboard).
#[derive(Debug, Clone)]
pub(crate) struct PlanSummary {
    pub kind: String,
    pub reencoded_secs: Option<f64>,
    pub budget_pct: Option<f64>,
    /// A retime or variable-speed fit: the whole track is re-encoded once.
    pub whole_track: bool,
    pub blocked: Option<String>,
}

/// A sync tolerance in range (0–100 ms).
pub(crate) fn check_tolerance(x: f64, name: &str) -> ApiResult<f64> {
    let (lo, hi) = edl::predict::SYNC_TOLERANCE_RANGE_MS;
    if !x.is_finite() || x < lo || x > hi {
        return Err(ApiError::Invalid(format!("{name} {x}: use 0 to 100 ms")));
    }
    Ok(x)
}

/// The sync tolerance an analyze request sets (`sync_tolerance_ms`, or its
/// old name `sync_limit_ms`).
pub(crate) fn tolerance_of(r: &AnalyzeReq) -> ApiResult<Option<f64>> {
    match (r.sync_tolerance_ms, r.sync_limit_ms) {
        (Some(x), _) => check_tolerance(x, "sync_tolerance_ms").map(Some),
        (None, Some(x)) => check_tolerance(x, "sync_limit_ms").map(Some),
        _ => Ok(None),
    }
}

/// The drift plan options of an analyze request: `None` keeps the fit's
/// last choice; a limit alone keeps the last choice with the new limit.
fn drift_options(
    prev: Option<&project::Analysis>,
    r: &AnalyzeReq,
) -> ApiResult<Option<edl::DriftOptions>> {
    if r.drift_plan.is_none() && r.sync_limit_ms.is_none() && r.sync_tolerance_ms.is_none() {
        return Ok(None);
    }
    let last = prev.and_then(|a| a.drift.as_deref());
    let choice = match r.drift_plan.as_deref() {
        Some(x) => edl::DriftChoice::parse(x).ok_or_else(|| {
            ApiError::Invalid(format!("drift_plan '{x}': use auto, frame_copy or retime"))
        })?,
        None => last.map_or(edl::DriftChoice::Auto, |p| p.choice),
    };
    // The limit is the project's sync tolerance; the session sets it from
    // the project (or the run's new tolerance).
    let limit = match tolerance_of(r)? {
        Some(l) => l,
        None => last.map_or(edl::drift::DEFAULT_SYNC_LIMIT_MS, |p| p.limit_ms),
    };
    Ok(Some(edl::DriftOptions {
        choice,
        sync_limit_ms: limit,
    }))
}

pub(crate) fn render_plan_for(s: &Session) -> ApiResult<PlanSummary> {
    let (p, _) = plan_of_session(s, None)?;
    let b = |k: &str| p.budget.get(k).and_then(|v| v.as_f64());
    Ok(PlanSummary {
        kind: p.kind.clone(),
        reencoded_secs: b("reencoded_secs"),
        budget_pct: b("percent"),
        whole_track: p.kind == "retime" || p.kind == "variable",
        // Open review items are listed on their own (season exceptions).
        blocked: {
            let other: Vec<&String> = p
                .blocked
                .iter()
                .filter(|b| !b.contains("unresolved review item"))
                .collect();
            (!other.is_empty()).then(|| {
                other
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
        },
    })
}

/// What Sync measured for the fits of one file's audio: None until every
/// fit of it is analysed; Same when all run at the base's speed.
fn measured_speed(s: &mut Session, path: &Path) -> Option<probe::notes::MeasuredSpeed> {
    use probe::notes::MeasuredSpeed;
    let st = s.project.state();
    let fits: Vec<(String, bool)> = st
        .fits
        .iter()
        .filter(|(id, _)| st.pool_stream(id).is_some_and(|(src, _)| src.path == path))
        .map(|(id, f)| (id.to_string(), f.analysis.is_some()))
        .collect();
    if fits.is_empty() || fits.iter().any(|f| !f.1) {
        return None;
    }
    let mut out = MeasuredSpeed::Same;
    for (id, _) in fits {
        s.select_fit(Some(&id)).ok()?;
        let m = s.matchmap().ok()?;
        match m.speed.kind {
            sync::SpeedKind::Same => {}
            sync::SpeedKind::Variable => out = MeasuredSpeed::Variable,
            _ => {
                return Some(MeasuredSpeed::Ratio {
                    name: m
                        .speed
                        .ratio_name
                        .clone()
                        .unwrap_or_else(|| format!("{:.5}", m.speed.applied)),
                    ratio: (m.speed.applied > 0.0).then(|| 1.0 / m.speed.applied),
                });
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_req_takes_drift_plan() {
        let req = |p: Option<&str>, l: Option<f64>| AnalyzeReq {
            drift_plan: p.map(Into::into),
            sync_limit_ms: l,
            ..Default::default()
        };
        assert_eq!(drift_options(None, &req(None, None)).unwrap(), None);
        let o = drift_options(None, &req(Some("frame_copy"), None))
            .unwrap()
            .unwrap();
        assert_eq!(o.choice, edl::DriftChoice::FrameCopy);
        assert_eq!(o.sync_limit_ms, 20.0);
        let o = drift_options(None, &req(None, Some(12.0)))
            .unwrap()
            .unwrap();
        assert_eq!((o.choice, o.sync_limit_ms), (edl::DriftChoice::Auto, 12.0));
        assert!(drift_options(None, &req(Some("bogus"), None)).is_err());
        assert!(drift_options(None, &req(None, Some(500.0))).is_err());
        // One tolerance, 0–100 ms, under either name.
        assert!(drift_options(None, &req(None, Some(-1.0))).is_err());
        assert!(drift_options(None, &req(None, Some(101.0))).is_err());
        assert_eq!(tolerance_of(&req(None, Some(0.0))).unwrap(), Some(0.0));
        let t = AnalyzeReq {
            sync_tolerance_ms: Some(30.0),
            ..Default::default()
        };
        assert_eq!(tolerance_of(&t).unwrap(), Some(30.0));
        assert_eq!(
            drift_options(None, &t).unwrap().unwrap().sync_limit_ms,
            30.0
        );
        // The schema names the new fields (MCP).
        let schema = serde_json::to_string(&schemars::schema_for!(AnalyzeReq)).unwrap();
        assert!(schema.contains("drift_plan") && schema.contains("sync_limit_ms"));
    }

    /// The way back from the stand-in: `real` clears the override; an
    /// unset field keeps the project's value (the Defaults "Apply" used to
    /// leave a project on the stand-in for good).
    #[test]
    fn real_encoder_clears_the_stand_in() {
        let s = merge_settings(
            Settings::default(),
            &SettingsReq {
                encoder: Some("fake".into()),
                ..Default::default()
            },
        );
        assert_eq!(s.encoder.as_deref(), Some("fake"));
        let kept = merge_settings(s.clone(), &SettingsReq::default());
        assert_eq!(kept.encoder.as_deref(), Some("fake"));
        let real = merge_settings(
            s,
            &SettingsReq {
                encoder: Some("real".into()),
                ..Default::default()
            },
        );
        assert_eq!(real.encoder, None);
        assert!(!fps::EncoderChoice::from_setting(real.encoder.as_deref()).is_test_double());
    }
}
