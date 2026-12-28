//! The job queue: long operations (analyze, render,
//! retime, mux) run here so the CLI, the MCP server and the GUI can start
//! them, watch them and cancel them the same way.
//!
//! * **Workers.** A tokio dispatcher task starts at most `workers` jobs at
//!   once; each job's (blocking) work runs on `spawn_blocking`.
//! * **Priorities.** Higher [`Priority`] first, then submission order.
//! * **Exclusive keys.** Jobs sharing a key (e.g. a project file) never run
//!   at the same time; others overtake them.
//! * **Progress events** go out on a [`tokio::sync::broadcast`] channel
//!   ([`JobQueue::subscribe`]).
//! * **Cancellation.** Each job gets a [`tools::CancelToken`]; the work hands
//!   it to `Tools::with_cancel`, so cancelling kills its subprocesses. A
//!   queued job is cancelled without running.
//! * **Persistence.** With a [`JobStore`] (the project database,
//!   [`SqliteJobStore`]) every state change is written, so a restart still
//!   lists the history; jobs that were queued or running when the process
//!   died show up as `interrupted`.

pub mod log;
mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};
pub use tools::CancelToken;

pub use log::{JobLog, LogLine, Stage, StageState, ToolRun};
pub use store::{JobStore, SqliteJobStore, StoreError};

pub type JobId = i64;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    /// Queued or running when the process that owned it stopped.
    Interrupted,
}

impl JobState {
    pub fn is_finished(self) -> bool {
        !matches!(self, JobState::Queued | JobState::Running)
    }
}

/// Everything known about one job (what `jobs_list` / `job_status` show).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobRecord {
    pub id: JobId,
    /// `analyze`, `render`, `retime`, `mux`, …
    pub kind: String,
    pub label: String,
    pub priority: Priority,
    pub state: JobState,
    /// 0..1 (stage-level).
    pub progress: f32,
    pub message: String,
    pub created_ts: i64,
    pub started_ts: Option<i64>,
    pub finished_ts: Option<i64>,
    /// The job's JSON result on success.
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    /// Who submitted it (`user`, `mcp`, `auto`).
    pub actor: String,
    /// History node current when the job finished.
    pub history_node_id: Option<i64>,
    /// Process that owns the job (restarts mark its unfinished jobs
    /// `interrupted` once it is gone).
    #[serde(default)]
    pub owner_pid: u32,
    /// The fit or subtitle track the job ran on (Retry, Open result).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// Its stages, in order.
    #[serde(default)]
    pub stages: Vec<Stage>,
    /// The running tool's own progress, while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<serde_json::Value>")]
    pub detail: Option<Box<JobDetail>>,
    /// When it last reported progress (a stage or its tool), ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<i64>,
}

/// A tool's progress inside a job step with the time it was reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobDetail {
    #[serde(flatten)]
    pub progress: tools::progress::ToolProgress,
    pub at_ms: i64,
}

/// A queue event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum JobEvent {
    Queued {
        record: JobRecord,
    },
    Started {
        id: JobId,
    },
    Progress {
        id: JobId,
        fraction: f32,
        message: String,
        /// The running tool's own progress.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<Box<JobDetail>>,
    },
    Finished {
        record: JobRecord,
    },
}

/// Handed to running work.
#[derive(Clone)]
pub struct JobContext {
    pub id: JobId,
    cancel: CancelToken,
    inner: Arc<Inner>,
}

impl JobContext {
    /// Reports stage progress (0..1) with a message.
    pub fn progress(&self, fraction: f32, message: impl Into<String>) {
        let message = message.into();
        let fraction = fraction.clamp(0.0, 1.0);
        let mut new_stage = false;
        if let Some(r) = self.inner.lock().records.get_mut(&self.id) {
            r.progress = fraction;
            r.message = message.clone();
            r.updated_ms = Some(now_ms());
            new_stage = add_stage(&mut r.stages, &message, fraction);
            // A new stage ends the previous tool's progress.
            if new_stage {
                r.detail = None;
            }
        }
        if new_stage {
            tracing::info!(target: "jobs", job = self.id, "stage: {message}");
        }
        let _ = self.inner.events.send(JobEvent::Progress {
            id: self.id,
            fraction,
            message,
            detail: None,
        });
    }

    /// The job's record as it is now.
    pub fn record(&self) -> Option<JobRecord> {
        self.inner.lock().records.get(&self.id).cloned()
    }

    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Records a progress report in `stages`: a new message starts a stage
/// (the running one is done), a repeat updates its fraction. Returns
/// whether a stage started.
fn add_stage(stages: &mut Vec<Stage>, message: &str, fraction: f32) -> bool {
    let now = now_ms();
    if let Some(last) = stages.last_mut()
        && last.name == message
    {
        last.fraction = fraction;
        return false;
    }
    let full = stages.len() >= log::MAX_STAGES;
    if let Some(last) = stages.last_mut() {
        if full {
            last.fraction = fraction;
            return false;
        }
        if last.state == StageState::Running {
            last.state = StageState::Done;
            last.ended_ms = Some(now);
        }
    }
    stages.push(Stage {
        name: message.to_string(),
        state: StageState::Running,
        started_ms: now,
        ended_ms: None,
        fraction,
    });
    true
}

/// Closes the running stage as `state`.
fn close_stages(stages: &mut [Stage], state: StageState) {
    if let Some(last) = stages.last_mut()
        && last.state == StageState::Running
    {
        last.state = state;
        last.ended_ms = Some(now_ms());
    }
}

/// What a job returns: a JSON result and the history node it left HEAD at.
#[derive(Debug, Clone, Default)]
pub struct JobOutput {
    pub result: serde_json::Value,
    pub history_node_id: Option<i64>,
}

pub type JobWork = Box<dyn FnOnce(&JobContext) -> Result<JobOutput, String> + Send + 'static>;

/// How to run a job.
pub struct JobSpec {
    pub kind: String,
    pub label: String,
    pub priority: Priority,
    pub actor: String,
    /// Jobs with the same key never run concurrently.
    pub exclusive: Option<String>,
    /// Where the record is persisted.
    pub store: Option<Arc<dyn JobStore>>,
    /// The fit or subtitle track it runs on.
    pub track: Option<String>,
}

impl JobSpec {
    pub fn new(kind: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            label: label.into(),
            priority: Priority::Normal,
            actor: "user".into(),
            exclusive: None,
            store: None,
            track: None,
        }
    }
}

struct Pending {
    id: JobId,
    priority: Priority,
    exclusive: Option<String>,
    work: JobWork,
}

#[derive(Default)]
struct State {
    next_id: JobId,
    pending: Vec<Pending>,
    running: usize,
    running_keys: HashSet<String>,
    records: BTreeMap<JobId, JobRecord>,
    tokens: HashMap<JobId, CancelToken>,
    stores: HashMap<JobId, Arc<dyn JobStore>>,
    keys: HashMap<JobId, String>,
    /// Tool logs of this process's jobs (the newest [`LIVE_LOGS`]).
    logs: BTreeMap<JobId, Arc<log::JobSink>>,
}

/// Tool logs kept in memory (older ones are read from the store).
const LIVE_LOGS: usize = 100;

struct Inner {
    state: Mutex<State>,
    wake: Notify,
    events: broadcast::Sender<JobEvent>,
    workers: usize,
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The queue. Cheap to clone.
#[derive(Clone)]
pub struct JobQueue {
    inner: Arc<Inner>,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("no job {0}")]
    NotFound(JobId),
    #[error("job {0} has already finished")]
    Finished(JobId),
}

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Extra slots for High-priority jobs past the workers.
pub const QUICK_LANE: usize = 2;

/// Default worker count: half the cores (at least 1), like deew's.
pub fn default_workers() -> usize {
    (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).max(1)
}

impl JobQueue {
    /// Starts the dispatcher on `rt`.
    pub fn new(rt: &tokio::runtime::Handle, workers: usize) -> Self {
        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                next_id: 1,
                ..Default::default()
            }),
            wake: Notify::new(),
            events,
            workers: workers.max(1),
        });
        let q = Self { inner };
        let d = q.clone();
        rt.spawn(async move { d.dispatch().await });
        q
    }

    pub fn workers(&self) -> usize {
        self.inner.workers
    }

    /// Progress events of every job.
    pub fn subscribe(&self) -> broadcast::Receiver<JobEvent> {
        self.inner.events.subscribe()
    }

    /// Queues `work`. Returns its id at once.
    pub fn submit(&self, spec: JobSpec, work: JobWork) -> JobId {
        let rec;
        {
            let mut st = self.inner.lock();
            let floor = spec
                .store
                .as_ref()
                .and_then(|s| s.max_id().ok().flatten())
                .map_or(0, |m| m + 1);
            let id = st.next_id.max(floor);
            st.next_id = id + 1;
            rec = JobRecord {
                id,
                kind: spec.kind,
                label: spec.label,
                priority: spec.priority,
                state: JobState::Queued,
                progress: 0.0,
                message: "queued".into(),
                created_ts: now(),
                started_ts: None,
                finished_ts: None,
                result: None,
                error: None,
                actor: spec.actor,
                history_node_id: None,
                owner_pid: std::process::id(),
                track: spec.track,
                stages: Vec::new(),
                detail: None,
                updated_ms: None,
            };
            st.records.insert(id, rec.clone());
            // The running tool's progress goes to the record and out as a
            // progress event.
            let weak = Arc::downgrade(&self.inner);
            let on_progress: log::ProgressHook = Box::new(move |p| {
                let Some(inner) = weak.upgrade() else { return };
                let d = JobDetail {
                    progress: p.clone(),
                    at_ms: now_ms(),
                };
                let ev = {
                    let mut st = inner.lock();
                    let Some(r) = st.records.get_mut(&id) else {
                        return;
                    };
                    r.detail = Some(Box::new(d.clone()));
                    r.updated_ms = Some(d.at_ms);
                    JobEvent::Progress {
                        id,
                        fraction: r.progress,
                        message: r.message.clone(),
                        detail: Some(Box::new(d)),
                    }
                };
                let _ = inner.events.send(ev);
            });
            let sink = Arc::new(log::JobSink {
                id,
                log: Arc::new(Mutex::new(JobLog::new(id))),
                store: spec.store.clone(),
                on_progress: Some(on_progress),
            });
            st.tokens
                .insert(id, CancelToken::new().with_sink(sink.clone()));
            st.logs.insert(id, sink);
            while st.logs.len() > LIVE_LOGS {
                st.logs.pop_first();
            }
            if let Some(s) = spec.store {
                let _ = s.save(&rec);
                st.stores.insert(id, s);
            }
            st.pending.push(Pending {
                id,
                priority: spec.priority,
                exclusive: spec.exclusive,
                work,
            });
        }
        tracing::info!(
            target: "jobs",
            job = rec.id,
            "queued: {} ({}, by {})",
            rec.label,
            rec.kind,
            rec.actor
        );
        let _ = self.inner.events.send(JobEvent::Queued {
            record: rec.clone(),
        });
        self.inner.wake.notify_one();
        rec.id
    }

    /// The live record of a job submitted to this queue.
    pub fn get(&self, id: JobId) -> Option<JobRecord> {
        self.inner.lock().records.get(&id).cloned()
    }

    /// The live tool log of a job of this process.
    pub fn log(&self, id: JobId) -> Option<JobLog> {
        let sink = self.inner.lock().logs.get(&id).cloned()?;
        let l = sink.log.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Some(l)
    }

    /// Jobs submitted to this queue (oldest first).
    pub fn list(&self) -> Vec<JobRecord> {
        self.inner.lock().records.values().cloned().collect()
    }

    /// Cancels a job: a queued one never runs; a running one has its token
    /// cancelled (its subprocesses are killed) and ends as `cancelled`.
    pub fn cancel(&self, id: JobId) -> Result<JobRecord, JobError> {
        let finished = {
            let mut st = self.inner.lock();
            let state = st.records.get(&id).ok_or(JobError::NotFound(id))?.state;
            if state.is_finished() {
                return Err(JobError::Finished(id));
            }
            if let Some(t) = st.tokens.get(&id) {
                t.cancel();
            }
            if state == JobState::Queued {
                st.pending.retain(|p| p.id != id);
                let r = st.records.get_mut(&id).expect("present");
                r.state = JobState::Cancelled;
                close_stages(&mut r.stages, StageState::Cancelled);
                r.message = "cancelled before it started".into();
                r.finished_ts = Some(now());
                let r = r.clone();
                if let Some(s) = st.stores.get(&id) {
                    let _ = s.save(&r);
                }
                Some(r)
            } else {
                None
            }
        };
        if let Some(r) = finished {
            let _ = self
                .inner
                .events
                .send(JobEvent::Finished { record: r.clone() });
            return Ok(r);
        }
        self.get(id).ok_or(JobError::NotFound(id))
    }

    /// Waits until the job has finished (or `timeout` passes) and returns
    /// its record.
    pub async fn wait(&self, id: JobId, timeout: Option<Duration>) -> Result<JobRecord, JobError> {
        let deadline = timeout.map(|t| tokio::time::Instant::now() + t);
        let mut rx = self.subscribe();
        loop {
            let r = self.get(id).ok_or(JobError::NotFound(id))?;
            if r.state.is_finished() {
                return Ok(r);
            }
            let ev = async {
                loop {
                    match rx.recv().await {
                        Ok(JobEvent::Finished { record }) if record.id == id => break,
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => break,
                        Err(broadcast::error::RecvError::Closed) => {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            break;
                        }
                    }
                }
            };
            match deadline {
                Some(d) => {
                    if tokio::time::timeout_at(d, ev).await.is_err() {
                        return self.get(id).ok_or(JobError::NotFound(id));
                    }
                }
                None => {
                    // Bounded so a missed event can never hang the waiter.
                    let _ = tokio::time::timeout(Duration::from_millis(500), ev).await;
                }
            }
        }
    }

    async fn dispatch(self) {
        loop {
            let next = {
                let mut st = self.inner.lock();
                // The quick lane: High-priority jobs (a find
                // again, a rematch: seconds of work the user waits for) may
                // start on QUICK_LANE slots past the workers, so long jobs
                // (whisper waiting its turn) never hold them back.
                let full = st.running >= self.inner.workers;
                if st.running >= self.inner.workers + QUICK_LANE {
                    None
                } else {
                    let pick = st
                        .pending
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| !full || p.priority == Priority::High)
                        .filter(|(_, p)| {
                            p.exclusive
                                .as_ref()
                                .is_none_or(|k| !st.running_keys.contains(k))
                        })
                        .max_by(|(_, a), (_, b)| a.priority.cmp(&b.priority).then(b.id.cmp(&a.id)))
                        .map(|(i, _)| i);
                    pick.map(|i| {
                        let mut p = st.pending.remove(i);
                        st.running += 1;
                        if let Some(k) = p.exclusive.take() {
                            st.running_keys.insert(k.clone());
                            st.keys.insert(p.id, k);
                        }
                        let r = st.records.get_mut(&p.id).expect("queued record");
                        r.state = JobState::Running;
                        r.started_ts = Some(now());
                        r.message = "running".into();
                        let r = r.clone();
                        if let Some(s) = st.stores.get(&p.id) {
                            let _ = s.save(&r);
                        }
                        let tok = st.tokens.get(&p.id).cloned().unwrap_or_default();
                        (p, tok)
                    })
                }
            };
            let Some((p, cancel)) = next else {
                self.inner.wake.notified().await;
                continue;
            };
            tracing::info!(target: "jobs", job = p.id, "started");
            let _ = self.inner.events.send(JobEvent::Started { id: p.id });
            let q = self.clone();
            tokio::spawn(async move {
                let ctx = JobContext {
                    id: p.id,
                    cancel: cancel.clone(),
                    inner: q.inner.clone(),
                };
                let work = p.work;
                let res = tokio::task::spawn_blocking(move || work(&ctx))
                    .await
                    .unwrap_or_else(|e| Err(format!("job panicked: {e}")));
                q.finish(p.id, res, cancel.is_cancelled());
            });
        }
    }

    fn finish(&self, id: JobId, res: Result<JobOutput, String>, cancelled: bool) {
        let rec = {
            let mut st = self.inner.lock();
            st.running -= 1;
            if let Some(k) = st.keys.remove(&id) {
                st.running_keys.remove(&k);
            }
            st.tokens.remove(&id);
            let sink = st.logs.get(&id).cloned();
            let r = st.records.get_mut(&id).expect("running record");
            r.finished_ts = Some(now());
            match res {
                Ok(out) => {
                    r.state = JobState::Succeeded;
                    close_stages(&mut r.stages, StageState::Done);
                    r.progress = 1.0;
                    r.message = "done".into();
                    r.result = Some(out.result);
                    r.history_node_id = out.history_node_id;
                }
                Err(e) if cancelled => {
                    r.state = JobState::Cancelled;
                    close_stages(&mut r.stages, StageState::Cancelled);
                    r.message = "cancelled".into();
                    r.error = Some(e);
                }
                Err(e) => {
                    r.state = JobState::Failed;
                    close_stages(&mut r.stages, StageState::Failed);
                    r.message = "failed".into();
                    r.error = Some(e);
                }
            }
            let r = r.clone();
            if let Some(s) = st.stores.remove(&id) {
                let _ = s.save(&r);
            }
            drop(st);
            if let Some(k) = sink {
                k.persist();
            }
            r
        };
        let secs = rec.finished_ts.unwrap_or(0) - rec.started_ts.unwrap_or(rec.created_ts);
        match rec.state {
            JobState::Succeeded => {
                tracing::info!(target: "jobs", job = id, "finished: {} in {secs} s", rec.label)
            }
            JobState::Cancelled => {
                tracing::info!(target: "jobs", job = id, "cancelled: {} after {secs} s", rec.label)
            }
            _ => tracing::warn!(
                target: "jobs",
                job = id,
                "failed: {} after {secs} s: {}",
                rec.label,
                rec.error.as_deref().unwrap_or("")
            ),
        }
        let _ = self.inner.events.send(JobEvent::Finished { record: rec });
        self.inner.wake.notify_one();
    }
}
