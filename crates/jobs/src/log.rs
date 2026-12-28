//! A job's stages and its tool log (every tool run with its command,
//! exit code, duration and output), size-capped on insert.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tools::{OutputStream, RunOutcome, RunSink};

use crate::{JobId, JobStore};

/// A line is cut at this many characters.
pub const LINE_CAP: usize = 2000;
/// A run keeps its first lines …
pub const HEAD_LINES: usize = 40;
/// … and a rolling window of its last lines.
pub const TAIL_LINES: usize = 400;
/// A job keeps its last runs.
pub const MAX_RUNS: usize = 64;
/// Output bytes per job; past it the oldest finished runs lose their lines.
pub const JOB_LOG_BYTES: usize = 512 * 1024;
/// Stages per job; later stage messages only update the last one.
pub const MAX_STAGES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StageState {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// One stage of a job ("decoding reference and dub", "sync analysis", …).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stage {
    pub name: String,
    pub state: StageState,
    pub started_ms: i64,
    #[serde(default)]
    pub ended_ms: Option<i64>,
    /// The job's progress (0..1) when this stage last reported.
    #[serde(default)]
    pub fraction: f32,
}

/// One output line of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LogLine {
    /// `out`, `err`.
    pub stream: String,
    pub text: String,
}

/// One tool run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolRun {
    /// 1-based number within the job.
    pub n: u64,
    pub program: String,
    pub command: String,
    pub started_ms: i64,
    /// Duration once finished.
    #[serde(default)]
    pub secs: Option<f64>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// `ok`, `failed`, `cancelled`, `timed_out`, `idle`, `spawn_error`;
    /// `None` while running.
    #[serde(default)]
    pub outcome: Option<String>,
    pub lines: Vec<LogLine>,
    /// Lines dropped between the head and the tail.
    #[serde(default)]
    pub trimmed: u64,
}

impl ToolRun {
    fn bytes(&self) -> usize {
        self.lines.iter().map(|l| l.text.len()).sum()
    }
}

/// A job's tool log.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct JobLog {
    pub job: JobId,
    pub runs: Vec<ToolRun>,
    /// Runs dropped (the oldest) past [`MAX_RUNS`].
    #[serde(default)]
    pub dropped_runs: u64,
    #[serde(skip)]
    next: u64,
    #[serde(skip)]
    bytes: usize,
}

impl PartialEq for JobLog {
    fn eq(&self, o: &Self) -> bool {
        self.job == o.job && self.runs == o.runs && self.dropped_runs == o.dropped_runs
    }
}

impl JobLog {
    pub fn new(job: JobId) -> Self {
        Self {
            job,
            ..Default::default()
        }
    }

    /// Starts a run; returns its number.
    pub fn start(&mut self, program: &str, command: &str) -> u64 {
        if self.next == 0 {
            self.next = self.runs.last().map_or(0, |r| r.n);
        }
        self.next += 1;
        if self.runs.len() >= MAX_RUNS {
            let r = self.runs.remove(0);
            self.bytes = self.bytes.saturating_sub(r.bytes());
            self.dropped_runs += 1;
        }
        self.runs.push(ToolRun {
            n: self.next,
            program: program.into(),
            command: cut(command),
            started_ms: crate::now_ms(),
            secs: None,
            exit_code: None,
            outcome: None,
            lines: Vec::new(),
            trimmed: 0,
        });
        self.next
    }

    pub fn line(&mut self, run: u64, stream: &str, text: &str) {
        let Some(i) = self.runs.iter().position(|r| r.n == run) else {
            return;
        };
        let t = cut(text);
        self.bytes += t.len();
        let r = &mut self.runs[i];
        r.lines.push(LogLine {
            stream: stream.into(),
            text: t,
        });
        if r.lines.len() > HEAD_LINES + TAIL_LINES {
            let gone = r.lines.remove(HEAD_LINES);
            self.bytes = self.bytes.saturating_sub(gone.text.len());
            r.trimmed += 1;
        }
        // Over the job's budget: the oldest finished runs lose their lines.
        let mut k = 0;
        while self.bytes > JOB_LOG_BYTES && k < self.runs.len() {
            if k != i && self.runs[k].outcome.is_some() && !self.runs[k].lines.is_empty() {
                let r = &mut self.runs[k];
                let b = r.bytes();
                r.trimmed += r.lines.len() as u64;
                r.lines.clear();
                self.bytes = self.bytes.saturating_sub(b);
            }
            k += 1;
        }
    }

    pub fn finish(&mut self, run: u64, code: Option<i32>, outcome: &str, secs: f64) {
        if let Some(r) = self.runs.iter_mut().find(|r| r.n == run) {
            r.exit_code = code;
            r.outcome = Some(outcome.into());
            r.secs = Some(secs);
        }
    }

    /// The log as text (Copy / Save log): one `$ command (exit N, T s)`
    /// header per run, then its lines; `tail` keeps the last lines of
    /// each run.
    pub fn to_text(&self, tail: Option<usize>) -> String {
        let mut s = String::new();
        if self.dropped_runs > 0 {
            let _ = writeln!(s, "… {} earlier tool runs not kept …", self.dropped_runs);
        }
        for r in &self.runs {
            let _ = writeln!(s, "$ {} ({})", r.command, run_status(r));
            let skip = tail.map_or(0, |t| r.lines.len().saturating_sub(t));
            for (k, l) in r.lines.iter().enumerate().skip(skip) {
                if k == HEAD_LINES && r.trimmed > 0 && skip == 0 {
                    let _ = writeln!(s, "… {} lines trimmed …", r.trimmed);
                }
                s.push_str(&l.text);
                s.push('\n');
            }
        }
        s
    }
}

/// `exit 0, 3.1 s` / `running` / `cancelled after 2.0 s`.
pub fn run_status(r: &ToolRun) -> String {
    match (&r.outcome, r.exit_code, r.secs) {
        (None, _, _) => "running".into(),
        (_, Some(c), Some(t)) => format!("exit {c}, {t:.1} s"),
        (Some(o), None, Some(t)) => format!("{} after {t:.1} s", o.replace('_', " ")),
        (Some(o), _, _) => o.replace('_', " "),
    }
}

fn cut(s: &str) -> String {
    if s.chars().count() <= LINE_CAP {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(LINE_CAP).collect();
        t.push('…');
        t
    }
}

/// What a job does with its running tool's progress.
pub(crate) type ProgressHook = Box<dyn Fn(&tools::progress::ToolProgress) + Send + Sync>;

/// The sink a job's cancel token carries: runs go into the job's log,
/// which is persisted through the job's store at run start and end.
pub(crate) struct JobSink {
    pub id: JobId,
    pub log: Arc<Mutex<JobLog>>,
    pub store: Option<Arc<dyn JobStore>>,
    pub on_progress: Option<ProgressHook>,
}

impl JobSink {
    fn lock(&self) -> std::sync::MutexGuard<'_, JobLog> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn persist(&self) {
        if let Some(s) = &self.store {
            let l = self.lock().clone();
            let _ = s.save_log(&l);
        }
    }
}

impl RunSink for JobSink {
    fn job(&self) -> Option<i64> {
        Some(self.id)
    }

    fn run_started(&self, program: &str, command: &str) -> u64 {
        let n = self.lock().start(program, command);
        self.persist();
        n
    }

    fn run_line(&self, run: u64, stream: OutputStream, text: &str) {
        let s = match stream {
            OutputStream::Stdout => "out",
            OutputStream::Stderr => "err",
        };
        self.lock().line(run, s, text);
    }

    fn run_finished(&self, run: u64, code: Option<i32>, outcome: RunOutcome, elapsed: Duration) {
        self.lock()
            .finish(run, code, outcome.name(), elapsed.as_secs_f64());
        self.persist();
    }

    fn progress(&self, p: &tools::progress::ToolProgress) {
        if let Some(f) = &self.on_progress {
            f(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_long_runs_and_many_runs() {
        let mut l = JobLog::new(1);
        let r = l.start("ffmpeg", "ffmpeg -i a");
        for i in 0..1000 {
            l.line(r, "err", &format!("line {i}"));
        }
        l.line(r, "out", &"x".repeat(3000));
        l.finish(r, Some(0), "ok", 3.1);
        let run = &l.runs[0];
        assert_eq!(run.lines.len(), HEAD_LINES + TAIL_LINES);
        assert_eq!(run.trimmed, 1001 - 440);
        assert_eq!(run.lines[0].text, "line 0");
        assert_eq!(run.lines[39].text, "line 39");
        assert_eq!(run.lines.last().unwrap().text.chars().count(), LINE_CAP + 1);
        let t = l.to_text(None);
        assert!(
            t.starts_with("$ ffmpeg -i a (exit 0, 3.1 s)\nline 0\n"),
            "{}",
            &t[..80]
        );
        assert!(t.contains("line 39\n… 561 lines trimmed …\nline 601\n"));
        assert_eq!(l.to_text(Some(2)).lines().count(), 3);
        for i in 0..70 {
            let r = l.start("sox", &format!("sox {i}"));
            l.finish(r, Some(1), "failed", 0.5);
        }
        assert_eq!(l.runs.len(), MAX_RUNS);
        assert_eq!(l.dropped_runs, 7);
        assert_eq!(l.runs.last().unwrap().n, 71);
        assert!(
            l.to_text(None)
                .starts_with("… 7 earlier tool runs not kept …")
        );
        // The byte budget empties old finished runs first.
        let mut l = JobLog::new(2);
        let a = l.start("a", "a");
        for _ in 0..200 {
            l.line(a, "out", &"y".repeat(1900));
        }
        l.finish(a, Some(0), "ok", 1.0);
        let b = l.start("b", "b");
        for _ in 0..200 {
            l.line(b, "out", &"z".repeat(1900));
        }
        assert!(l.runs[0].lines.is_empty() && l.runs[0].trimmed == 200);
        assert_eq!(l.runs[1].lines.len(), 200);
        assert_eq!(run_status(&l.runs[1]), "running");
    }
}
