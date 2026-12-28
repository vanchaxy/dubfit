//! Subprocess runner: output capture, line hooks for progress parsing,
//! timeouts and cancellation.
//!
//! * stdin is always the null device. Never pipe input to a tool; the
//!   Windows ffmpeg hangs on piped E-AC3. Pass files.
//! * Every run can have a total timeout and an idle timeout (no output for
//!   that long), after which the child is killed.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::error::ProcessError;

/// Cooperative cancellation flag shared between a job and its subprocess.
/// It can also carry the job's [`RunSink`], so every command built with
/// the token reports its runs to that job's tool log.
#[derive(Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    sink: Option<Arc<dyn RunSink>>,
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelToken")
            .field("cancelled", &self.is_cancelled())
            .field("sink", &self.sink.is_some())
            .finish()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    /// The same flag, with runs reported to `sink`.
    pub fn with_sink(mut self, sink: Arc<dyn RunSink>) -> Self {
        self.sink = Some(sink);
        self
    }
    pub fn sink(&self) -> Option<&Arc<dyn RunSink>> {
        self.sink.as_ref()
    }
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Ok,
    Failed,
    Cancelled,
    TimedOut,
    Idle,
    SpawnError,
}

impl RunOutcome {
    pub fn name(self) -> &'static str {
        match self {
            RunOutcome::Ok => "ok",
            RunOutcome::Failed => "failed",
            RunOutcome::Cancelled => "cancelled",
            RunOutcome::TimedOut => "timed_out",
            RunOutcome::Idle => "idle",
            RunOutcome::SpawnError => "spawn_error",
        }
    }
}

/// Receives every tool run of a job (its tool log).
pub trait RunSink: Send + Sync {
    /// The job the runs belong to (for the app log).
    fn job(&self) -> Option<i64> {
        None
    }
    /// A run starts; returns its number within the sink.
    fn run_started(&self, program: &str, command: &str) -> u64;
    fn run_line(&self, run: u64, stream: OutputStream, text: &str);
    fn run_finished(
        &self,
        run: u64,
        exit_code: Option<i32>,
        outcome: RunOutcome,
        elapsed: Duration,
    );
    /// The running tool's own progress, at most twice a second.
    fn progress(&self, _p: &crate::progress::ToolProgress) {}
}

/// One command-line argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Passed verbatim.
    Str(OsString),
    /// A file system path.
    Path(PathBuf),
    /// `prefix` followed by a path in one argument (e.g. mkvextract's
    /// `1:out.aac`).
    PrefixedPath(String, PathBuf),
}

/// Which stream a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// A line of child output. Lines are split on `\n` *and* `\r`, so
/// carriage-return progress updates arrive one by one.
#[derive(Debug, Clone, Copy)]
pub struct OutputLine<'a> {
    pub stream: OutputStream,
    pub text: &'a str,
}

/// Result of a finished run.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed: Duration,
}

impl ProcessOutput {
    pub fn success(&self) -> bool {
        self.status.success()
    }
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
    /// The last `n` non-empty lines of stderr (for error messages).
    pub fn stderr_tail(&self, n: usize) -> String {
        tail_lines(&self.stderr, n)
    }
}

fn tail_lines(bytes: &[u8], n: usize) -> String {
    let s = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = s
        .split(['\n', '\r'])
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// A configured invocation of an external program.
#[derive(Debug, Clone)]
pub struct ToolCommand {
    program: PathBuf,
    args: Vec<Arg>,
    cwd: Option<PathBuf>,
    timeout: Option<Duration>,
    idle_timeout: Option<Duration>,
    cancel: Option<CancelToken>,
    env: Vec<(OsString, OsString)>,
}

impl ToolCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            timeout: None,
            idle_timeout: None,
            cancel: None,
            env: Vec::new(),
        }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn arg(mut self, a: impl AsRef<OsStr>) -> Self {
        self.args.push(Arg::Str(a.as_ref().to_owned()));
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| Arg::Str(a.as_ref().to_owned())));
        self
    }

    /// A path argument.
    pub fn path_arg(mut self, p: impl Into<PathBuf>) -> Self {
        self.args.push(Arg::Path(p.into()));
        self
    }

    /// `prefix` + path as one argument.
    pub fn prefixed_path_arg(mut self, prefix: impl Into<String>, p: impl Into<PathBuf>) -> Self {
        self.args.push(Arg::PrefixedPath(prefix.into(), p.into()));
        self
    }

    pub fn push(mut self, a: Arg) -> Self {
        self.args.push(a);
        self
    }

    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Kill the child if the whole run takes longer than `d`.
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = Some(d);
        self
    }

    /// Kill the child if it produces no output for `d`.
    pub fn idle_timeout(mut self, d: Duration) -> Self {
        self.idle_timeout = Some(d);
        self
    }

    pub fn cancel_token(mut self, t: CancelToken) -> Self {
        self.cancel = Some(t);
        self
    }

    pub fn env(mut self, k: impl AsRef<OsStr>, v: impl AsRef<OsStr>) -> Self {
        self.env
            .push((k.as_ref().to_owned(), v.as_ref().to_owned()));
        self
    }

    /// The final argument list.
    pub fn resolved_args(&self) -> Vec<OsString> {
        self.args
            .iter()
            .map(|a| match a {
                Arg::Str(s) => s.clone(),
                Arg::Path(p) => p.as_os_str().to_owned(),
                Arg::PrefixedPath(pre, p) => {
                    let mut s = OsString::from(pre);
                    s.push(p);
                    s
                }
            })
            .collect()
    }

    /// Human-readable command line for logs.
    pub fn display(&self) -> String {
        let mut s = self.program.display().to_string();
        for a in self.resolved_args() {
            let a = a.to_string_lossy();
            if a.is_empty() || a.contains([' ', '\'', '"']) {
                let _ = write!(s, " \"{a}\"");
            } else {
                s.push(' ');
                s.push_str(&a);
            }
        }
        s
    }

    /// Runs to completion and returns the output, whatever the exit status.
    pub fn run(&self) -> Result<ProcessOutput, ProcessError> {
        self.run_with(&mut |_| {})
    }

    /// Runs and fails with [`ProcessError::Failed`] on a non-zero exit.
    pub fn run_checked(&self) -> Result<ProcessOutput, ProcessError> {
        self.run_checked_with(&mut |_| {})
    }

    pub fn run_checked_with(
        &self,
        on_line: &mut dyn FnMut(OutputLine<'_>),
    ) -> Result<ProcessOutput, ProcessError> {
        let out = self.run_with(on_line)?;
        if out.success() {
            Ok(out)
        } else {
            let tail = tail_lines(
                if out.stderr.is_empty() {
                    &out.stdout
                } else {
                    &out.stderr
                },
                12,
            );
            let is_deew = self
                .program
                .file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case("deew"));
            let hint = if is_deew {
                let all = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                crate::deew::explain_failure(&all)
                    .map(|h| format!("{h}\n"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Err(ProcessError::Failed {
                hint,
                command: self.display(),
                status: out.status.to_string(),
                stderr_tail: tail,
            })
        }
    }

    /// The program's short name (`ffmpeg`, `deew`, …) for logs.
    pub fn program_name(&self) -> String {
        self.program
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.program.display().to_string())
    }

    /// Runs the command, calling `on_line` for every stdout/stderr line as
    /// it arrives. The run is reported to the app log and, when the cancel
    /// token carries a [`RunSink`], to that job's tool log.
    pub fn run_with(
        &self,
        on_line: &mut dyn FnMut(OutputLine<'_>),
    ) -> Result<ProcessOutput, ProcessError> {
        let start = Instant::now();
        let name = self.program_name();
        let command = self.display();
        let sink = self.cancel.as_ref().and_then(|c| c.sink().cloned());
        let job = sink.as_ref().and_then(|s| s.job());
        let run = sink.as_ref().map(|s| s.run_started(&name, &command));
        tracing::debug!(target: "tools", job, "{name} started: {command}");
        let mut last_progress: Option<Instant> = None;
        let mut both = |l: OutputLine<'_>| {
            if let (Some(s), Some(r)) = (&sink, run) {
                s.run_line(r, l.stream, l.text);
                if let Some(p) = crate::progress::tool_line(&name, l.text)
                    && (last_progress.is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
                        || p.fraction.is_some_and(|f| f >= 1.0))
                {
                    last_progress = Some(Instant::now());
                    s.progress(&p);
                }
            }
            tracing::debug!(target: "tools", job, "{name}: {}", l.text);
            on_line(l);
        };
        let res = self.run_inner(start, &mut both);
        let elapsed = start.elapsed();
        let (code, outcome) = match &res {
            Ok(o) if o.success() => (o.status.code(), RunOutcome::Ok),
            Ok(o) => (o.status.code(), RunOutcome::Failed),
            Err(ProcessError::Cancelled { .. }) => (None, RunOutcome::Cancelled),
            Err(ProcessError::TimedOut { .. }) => (None, RunOutcome::TimedOut),
            Err(ProcessError::Idle { .. }) => (None, RunOutcome::Idle),
            Err(ProcessError::Spawn { .. }) => (None, RunOutcome::SpawnError),
            Err(_) => (None, RunOutcome::Failed),
        };
        if let (Some(s), Some(r)) = (&sink, run) {
            s.run_finished(r, code, outcome, elapsed);
        }
        let secs = elapsed.as_secs_f64();
        let exit = code.map_or_else(|| outcome.name().to_string(), |c| c.to_string());
        match &res {
            Ok(o) if o.success() => {
                tracing::info!(target: "tools", job, "{name} exit {exit} in {secs:.1} s: {command}")
            }
            Ok(o) => tracing::warn!(
                target: "tools",
                job,
                "{name} exit {exit} in {secs:.1} s: {command}\n{}",
                tail_lines(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }, 12)
            ),
            Err(e) => tracing::warn!(target: "tools", job, "{name} {exit} after {secs:.1} s: {e}"),
        }
        res
    }

    fn run_inner(
        &self,
        start: Instant,
        on_line: &mut dyn FnMut(OutputLine<'_>),
    ) -> Result<ProcessOutput, ProcessError> {
        let mut cmd = Command::new(&self.program);
        cmd.args(self.resolved_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(d) = &self.cwd {
            cmd.current_dir(d);
        }
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        no_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| ProcessError::Spawn {
            program: self.program.clone(),
            source: e,
        })?;

        let (tx, rx) = mpsc::channel::<(OutputStream, Option<Vec<u8>>)>();
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(spawn_reader(out, OutputStream::Stdout, tx.clone()));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(spawn_reader(err, OutputStream::Stderr, tx.clone()));
        }
        drop(tx);

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut pend_out = Vec::new();
        let mut pend_err = Vec::new();
        let mut open_streams = readers.len();
        let mut last_activity = Instant::now();
        let tick = Duration::from_millis(50);

        let fail = |child: &mut Child, e: ProcessError| -> Result<ProcessOutput, ProcessError> {
            kill(child);
            Err(e)
        };

        let status = loop {
            if let Some(c) = &self.cancel
                && c.is_cancelled()
            {
                return fail(
                    &mut child,
                    ProcessError::Cancelled {
                        command: self.display(),
                    },
                );
            }
            if let Some(t) = self.timeout
                && start.elapsed() > t
            {
                return fail(
                    &mut child,
                    ProcessError::TimedOut {
                        command: self.display(),
                        after: t,
                    },
                );
            }
            if let Some(t) = self.idle_timeout
                && last_activity.elapsed() > t
            {
                return fail(
                    &mut child,
                    ProcessError::Idle {
                        command: self.display(),
                        after: t,
                    },
                );
            }

            if open_streams > 0 {
                match rx.recv_timeout(tick) {
                    Ok((stream, Some(chunk))) => {
                        last_activity = Instant::now();
                        let (all, pend) = match stream {
                            OutputStream::Stdout => (&mut stdout, &mut pend_out),
                            OutputStream::Stderr => (&mut stderr, &mut pend_err),
                        };
                        all.extend_from_slice(&chunk);
                        pend.extend_from_slice(&chunk);
                        emit_lines(pend, stream, false, on_line);
                    }
                    Ok((_, None)) => open_streams -= 1,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => open_streams = 0,
                }
            } else {
                match child.try_wait() {
                    Ok(Some(st)) => break st,
                    Ok(None) => std::thread::sleep(tick),
                    Err(e) => {
                        return fail(
                            &mut child,
                            ProcessError::Io {
                                command: self.display(),
                                source: e,
                            },
                        );
                    }
                }
            }
        };
        emit_lines(&mut pend_out, OutputStream::Stdout, true, on_line);
        emit_lines(&mut pend_err, OutputStream::Stderr, true, on_line);
        for r in readers {
            let _ = r.join();
        }
        Ok(ProcessOutput {
            status,
            stdout,
            stderr,
            elapsed: start.elapsed(),
        })
    }
}

/// Starts `cmd` without a console window on Windows (a no-op elsewhere).
///
/// The GUI is a windows-subsystem app: without `CREATE_NO_WINDOW` every
/// console tool (ffmpeg, eac3to, mkvmerge, whisper, cmd.exe, …) pops up its
/// own empty console window. The flag gives the child a hidden console,
/// which its own children (deew's ffmpeg, DEE, dee_shim) inherit; never
/// combine it with `DETACHED_PROCESS` or `CREATE_NEW_CONSOLE`, which would
/// leave the grandchildren to open windows of their own. Every spawn in
/// the app goes through this (see the `every_spawn_hides_its_console`
/// test).
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_reader<R: Read + Send + 'static>(
    mut r: R,
    stream: OutputStream,
    tx: mpsc::Sender<(OutputStream, Option<Vec<u8>>)>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send((stream, Some(buf[..n].to_vec()))).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send((stream, None));
    })
}

fn emit_lines(
    pend: &mut Vec<u8>,
    stream: OutputStream,
    flush: bool,
    on_line: &mut dyn FnMut(OutputLine<'_>),
) {
    let mut start = 0;
    for i in 0..pend.len() {
        if pend[i] == b'\n' || pend[i] == b'\r' {
            if i > start {
                let text = String::from_utf8_lossy(&pend[start..i]);
                on_line(OutputLine {
                    stream,
                    text: &text,
                });
            }
            start = i + 1;
        }
    }
    if flush && start < pend.len() {
        let text = String::from_utf8_lossy(&pend[start..]);
        on_line(OutputLine {
            stream,
            text: &text,
        });
        start = pend.len();
    }
    pend.drain(..start);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every spawn in the app's code hides its console: each
    /// `std::process::Command::new` outside tests is followed by
    /// `no_window`, and nothing asks for a detached process or a new
    /// console (which would give deew's own children windows).
    #[test]
    fn every_spawn_hides_its_console() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        let mut stack = vec![crates];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if p.is_dir() {
                    if !["tests", "target", "testkit", "node_modules"].contains(&name.as_str()) {
                        stack.push(p);
                    }
                } else if name.ends_with(".rs") {
                    files.push(p);
                }
            }
        }
        assert!(files.len() > 50, "{} files", files.len());
        let mut bad = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            // Unit tests at the end of a file may spawn freely.
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            let lines: Vec<&str> = code.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let spawn = l
                    .match_indices("Command::new(")
                    .any(|(k, _)| !l[..k].ends_with("Tool") && !l.trim_start().starts_with("//"));
                if spawn
                    && !lines[i..(i + 15).min(lines.len())]
                        .iter()
                        .any(|x| x.contains("no_window("))
                {
                    bad.push(format!("{}:{}: {}", f.display(), i + 1, l.trim()));
                }
                for flag in ["DETACHED_PROCESS", "CREATE_NEW_CONSOLE"] {
                    if l.contains(flag) && !l.trim_start().starts_with("//") {
                        bad.push(format!("{}:{}: {flag}", f.display(), i + 1));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "spawns that may open a console window:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn path_args_are_passed_as_given() {
        let c = ToolCommand::new("C:\\tools\\ffmpeg.exe")
            .arg("-i")
            .path_arg("C:\\media\\show\\a b's.mkv")
            .prefixed_path_arg("1:", "C:/out/o.aac");
        assert_eq!(
            c.resolved_args(),
            ["-i", "C:\\media\\show\\a b's.mkv", "1:C:/out/o.aac"].map(OsString::from)
        );
    }

    #[cfg(unix)]
    #[test]
    fn captures_output_and_splits_cr_lines() {
        let mut lines = Vec::new();
        let out = ToolCommand::new("/bin/sh")
            .args(["-c", "printf 'a\\rb\\nc' ; printf 'e1\\ne2' >&2; exit 3"])
            .run_with(&mut |l| lines.push((l.stream, l.text.to_string())))
            .unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(out.stdout, b"a\rb\nc");
        let so: Vec<_> = lines
            .iter()
            .filter(|(s, _)| *s == OutputStream::Stdout)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(so, ["a", "b", "c"]);
        assert_eq!(out.stderr_tail(1), "e2");
        let err = ToolCommand::new("/bin/sh")
            .args(["-c", "echo boom >&2; exit 1"])
            .run_checked()
            .unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn timeout_and_idle_and_cancel_kill_the_child() {
        let t = Instant::now();
        let e = ToolCommand::new("/bin/sleep")
            .arg("10")
            .timeout(Duration::from_millis(300))
            .run()
            .unwrap_err();
        assert!(matches!(e, ProcessError::TimedOut { .. }), "{e}");
        let e = ToolCommand::new("/bin/sh")
            .args(["-c", "echo hi; sleep 10"])
            .idle_timeout(Duration::from_millis(300))
            .run()
            .unwrap_err();
        assert!(matches!(e, ProcessError::Idle { .. }), "{e}");
        let tok = CancelToken::new();
        let t2 = tok.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            t2.cancel();
        });
        let e = ToolCommand::new("/bin/sleep")
            .arg("10")
            .cancel_token(tok)
            .run()
            .unwrap_err();
        assert!(matches!(e, ProcessError::Cancelled { .. }), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[derive(Default)]
    struct Rec(std::sync::Mutex<Vec<String>>);
    #[cfg(unix)]
    impl RunSink for Rec {
        fn job(&self) -> Option<i64> {
            Some(7)
        }
        fn run_started(&self, program: &str, command: &str) -> u64 {
            let mut v = self.0.lock().unwrap();
            v.push(format!("start {program} {command}"));
            v.len() as u64
        }
        fn run_line(&self, run: u64, stream: OutputStream, text: &str) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{run} {stream:?} {text}"));
        }
        fn run_finished(&self, run: u64, code: Option<i32>, outcome: RunOutcome, _: Duration) {
            self.0
                .lock()
                .unwrap()
                .push(format!("end {run} {code:?} {}", outcome.name()));
        }
    }

    /// A run reaches the job's sink with its lines, exit code and outcome;
    /// a spawn error too.
    #[cfg(unix)]
    #[test]
    fn tool_runs_are_logged_and_reach_the_sink() {
        let rec = Arc::new(Rec::default());
        let tok = CancelToken::new().with_sink(rec.clone());
        let out = ToolCommand::new("/bin/sh")
            .args(["-c", "echo one; echo two >&2; exit 3"])
            .cancel_token(tok.clone())
            .run()
            .unwrap();
        assert_eq!(out.status.code(), Some(3));
        let v = rec.0.lock().unwrap().clone();
        assert!(v[0].starts_with("start sh /bin/sh -c"), "{v:?}");
        assert!(v.contains(&"1 Stdout one".to_string()), "{v:?}");
        assert!(v.contains(&"1 Stderr two".to_string()), "{v:?}");
        assert_eq!(v.last().unwrap(), "end 1 Some(3) failed");
        let _ = ToolCommand::new("/nonexistent/tool")
            .cancel_token(tok)
            .run();
        let v = rec.0.lock().unwrap().clone();
        assert_eq!(v.last().unwrap(), "end 5 None spawn_error");
    }

    #[test]
    fn spawn_error_names_program() {
        let e = ToolCommand::new("/nonexistent/tool").run().unwrap_err();
        assert!(e.to_string().contains("/nonexistent/tool"));
    }
}
