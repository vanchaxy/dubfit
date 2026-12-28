//! The app log: one log for the GUI, the CLI and the MCP server.
//!
//! * **Events** come from `tracing` (`tracing::info!(target: "tools", …)`).
//!   [`init`] installs a minimal subscriber (events only; spans are
//!   accepted and ignored) and a panic hook that logs the panic with a
//!   backtrace.
//! * **Areas** are the event targets: `tools`, `jobs`, `mcp`, `playback`,
//!   `mpv`, `project`, `ui-bridge` (anything else is `app`).
//! * **Levels** error … trace; the current level is a global that
//!   [`set_level`] changes at once (the callsite cache is rebuilt).
//! * **Where:** every line goes to the in-memory ring (the newest
//!   [`RING`] lines, for the Logs tab and `log_recent`) and to this
//!   process's file in `<data>/logs/` (one per process start, rolled over
//!   at [`FILE_CAP`]; [`trim`] keeps [`KEEP_DAYS`] days and
//!   [`FOLDER_CAP`] bytes).
//! * **Secrets** never reach a line: fields whose name looks like a key
//!   (token, key, secret, password, authorization) are `<redacted>`, and
//!   every string passed to [`register_secret`] (the MCP token) is masked.

pub mod report;
mod settings;
mod time;

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};

pub use settings::{AdClassifierSettings, AppSettings};
pub use time::{format_utc, now_ms, parse_utc};

/// Lines kept in memory.
pub const RING: usize = 5000;
/// A log file rolls over to the next part at this size.
pub const FILE_CAP: u64 = 10 * 1024 * 1024;
/// The log folder is trimmed to this many bytes at start.
pub const FOLDER_CAP: u64 = 100 * 1024 * 1024;
/// Log files older than this are deleted at start.
pub const KEEP_DAYS: u64 = 14;
/// The areas, in the order the Logs tab shows them.
pub const AREAS: [&str; 7] = [
    "tools",
    "jobs",
    "mcp",
    "playback",
    "mpv",
    "project",
    "ui-bridge",
];

/// A log level, most severe first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl Level {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "error" => Level::Error,
            "warn" | "warning" => Level::Warn,
            "info" => Level::Info,
            "debug" => Level::Debug,
            "trace" => Level::Trace,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        }
    }

    fn of(l: &tracing::Level) -> Self {
        match *l {
            tracing::Level::ERROR => Level::Error,
            tracing::Level::WARN => Level::Warn,
            tracing::Level::INFO => Level::Info,
            tracing::Level::DEBUG => Level::Debug,
            _ => Level::Trace,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Level::Error,
            2 => Level::Warn,
            3 => Level::Info,
            4 => Level::Debug,
            _ => Level::Trace,
        }
    }
}

/// One log line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// Sequence number in this process (0 for lines read from files).
    pub seq: u64,
    pub ts_ms: i64,
    pub level: Level,
    pub area: String,
    pub message: String,
    /// The job the line belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<i64>,
}

impl Line {
    /// The file form: `2026-11-28T00:14:02.118Z INFO  tools [job 12] message`
    /// (continuation lines indented by four spaces).
    pub fn to_file_line(&self) -> String {
        let mut s = format!(
            "{} {:<5} {}",
            format_utc(self.ts_ms),
            self.level.name().to_ascii_uppercase(),
            self.area
        );
        if let Some(j) = self.job {
            let _ = write!(s, " [job {j}]");
        }
        s.push(' ');
        s.push_str(&self.message.replace('\n', "\n    "));
        s
    }

    /// Parses [`Line::to_file_line`] output (the first line of an entry).
    pub fn parse_file_line(l: &str) -> Option<Line> {
        let mut it = l.splitn(3, ' ');
        let ts = parse_utc(it.next()?)?;
        let level = Level::parse(it.next()?)?;
        let rest = it.next()?.trim_start();
        let (area, mut msg) = rest.split_once(' ').unwrap_or((rest, ""));
        let mut job = None;
        if let Some(r) = msg.strip_prefix("[job ")
            && let Some((n, m)) = r.split_once("] ")
            && let Ok(n) = n.parse()
        {
            job = Some(n);
            msg = m;
        }
        Some(Line {
            seq: 0,
            ts_ms: ts,
            level,
            area: area.to_string(),
            message: msg.to_string(),
            job,
        })
    }
}

/// Which lines to return.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Filter {
    /// That level and above (default: everything kept).
    pub level: Option<Level>,
    /// Only these areas (empty: all).
    #[serde(default)]
    pub areas: Vec<String>,
    /// Case-insensitive substring of the message.
    pub search: Option<String>,
    pub job: Option<i64>,
    /// Only lines after this sequence number.
    pub after: Option<u64>,
    /// At most this many (the newest); 0 = 200.
    #[serde(default)]
    pub limit: usize,
}

impl Filter {
    pub fn matches(&self, l: &Line) -> bool {
        if self.level.is_some_and(|v| l.level > v) {
            return false;
        }
        if !self.areas.is_empty() && !self.areas.iter().any(|a| area_matches(a, &l.area)) {
            return false;
        }
        if self.job.is_some_and(|j| l.job != Some(j)) {
            return false;
        }
        if self.after.is_some_and(|a| l.seq <= a) {
            return false;
        }
        if let Some(q) = self.search.as_deref().filter(|q| !q.is_empty())
            && !l.message.to_lowercase().contains(&q.to_lowercase())
        {
            return false;
        }
        true
    }

    fn cap(&self) -> usize {
        if self.limit == 0 { 200 } else { self.limit }
    }
}

/// `tasks` = `jobs`, `interface` = `ui-bridge`, `mcp` in any case, and
/// `playback` covers `mpv` (the names the Logs tab shows).
fn area_matches(want: &str, area: &str) -> bool {
    let w = want.to_ascii_lowercase();
    let w = match w.as_str() {
        "tasks" => "jobs",
        "interface" => "ui-bridge",
        x => x,
    };
    w == area || (w == "playback" && area == "mpv")
}

/// The area of a tracing target.
pub fn area_of(target: &str) -> &'static str {
    let head = target.split("::").next().unwrap_or(target);
    match head {
        "tools" => "tools",
        "jobs" => "jobs",
        "mcp" => "mcp",
        "playback" => "playback",
        "mpv" => "mpv",
        "project" | "dubfit_core" => "project",
        "ui-bridge" | "ui_bridge" | "dubfit_desktop" | "desktop" => "ui-bridge",
        _ => "app",
    }
}

// ------------------------------------------------------------ global state

static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);
static SEQ: AtomicU64 = AtomicU64::new(1);
static SPAN: AtomicU64 = AtomicU64::new(1);

struct FileSink {
    dir: PathBuf,
    base: String,
    part: u32,
    file: File,
    size: u64,
}

impl FileSink {
    fn open(dir: &Path, process: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let base = format!(
            "{process}-{}-{}",
            time::file_stamp(now_ms()),
            std::process::id()
        );
        let path = dir.join(format!("{base}.log"));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            dir: dir.to_owned(),
            base,
            part: 1,
            file,
            size,
        })
    }

    fn path(&self) -> PathBuf {
        if self.part == 1 {
            self.dir.join(format!("{}.log", self.base))
        } else {
            self.dir.join(format!("{}.{}.log", self.base, self.part))
        }
    }

    fn write(&mut self, line: &str) {
        if self.size > FILE_CAP {
            self.part += 1;
            if let Ok(f) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.path())
            {
                self.file = f;
                self.size = 0;
            }
        }
        let n = line.len() as u64 + 1;
        if writeln!(self.file, "{line}").is_ok() {
            self.size += n;
        }
    }
}

#[derive(Default)]
struct Sinks {
    ring: VecDeque<Line>,
    file: Option<FileSink>,
}

fn sinks() -> &'static Mutex<Sinks> {
    static S: OnceLock<Mutex<Sinks>> = OnceLock::new();
    S.get_or_init(Mutex::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn secrets() -> &'static RwLock<Vec<String>> {
    static S: OnceLock<RwLock<Vec<String>>> = OnceLock::new();
    S.get_or_init(RwLock::default)
}

/// Masks `s` in every later line (the MCP token). Strings shorter than 8
/// characters are ignored.
pub fn register_secret(s: &str) {
    let s = s.trim();
    if s.len() < 8 {
        return;
    }
    let mut v = secrets().write().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|x| x == s) {
        v.push(s.to_string());
    }
}

/// `s` with every registered secret replaced by `<redacted>`.
pub fn mask(s: &str) -> String {
    let v = secrets().read().unwrap_or_else(|e| e.into_inner());
    let mut out = s.to_string();
    for x in v.iter() {
        if out.contains(x.as_str()) {
            out = out.replace(x.as_str(), "<redacted>");
        }
    }
    out
}

/// True for a field or argument name that holds a secret.
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "token",
        "key",
        "secret",
        "password",
        "passwd",
        "authorization",
        "bearer",
    ]
    .iter()
    .any(|k| n.contains(k))
}

// ------------------------------------------------------------ subscriber

struct AppSubscriber;

#[derive(Default)]
struct Fields {
    message: String,
    extra: String,
    job: Option<i64>,
}

impl Visit for Fields {
    fn record_i64(&mut self, f: &Field, v: i64) {
        if f.name() == "job" {
            self.job = Some(v);
        } else {
            self.record_debug(f, &v);
        }
    }

    fn record_u64(&mut self, f: &Field, v: u64) {
        if f.name() == "job" {
            self.job = i64::try_from(v).ok();
        } else {
            self.record_debug(f, &v);
        }
    }

    fn record_str(&mut self, f: &Field, v: &str) {
        if f.name() == "message" {
            self.message.push_str(v);
        } else if is_secret_name(f.name()) {
            let _ = write!(self.extra, " {}=<redacted>", f.name());
        } else {
            let _ = write!(self.extra, " {}={v}", f.name());
        }
    }

    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        match f.name() {
            "message" => {
                let _ = write!(self.message, "{v:?}");
            }
            // `job = Some(3)` / `None` from an Option<i64>.
            "job" => {
                let t = format!("{v:?}");
                let t = t.trim_start_matches("Some(").trim_end_matches(')');
                self.job = t.parse().ok();
            }
            n if is_secret_name(n) => {
                let _ = write!(self.extra, " {n}=<redacted>");
            }
            n => {
                let _ = write!(self.extra, " {n}={v:?}");
            }
        }
    }
}

impl Subscriber for AppSubscriber {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn enabled(&self, m: &Metadata<'_>) -> bool {
        Level::of(m.level()) <= level()
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        use tracing::level_filters::LevelFilter as F;
        Some(match level() {
            Level::Error => F::ERROR,
            Level::Warn => F::WARN,
            Level::Info => F::INFO,
            Level::Debug => F::DEBUG,
            Level::Trace => F::TRACE,
        })
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(SPAN.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, e: &Event<'_>) {
        let mut f = Fields::default();
        e.record(&mut f);
        let meta = e.metadata();
        push(Line {
            seq: 0,
            ts_ms: now_ms(),
            level: Level::of(meta.level()),
            area: area_of(meta.target()).to_string(),
            message: format!("{}{}", f.message, f.extra),
            job: f.job,
        });
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// Adds a line (masked, numbered) to the ring and the file.
fn push(mut l: Line) {
    l.message = mask(&l.message);
    l.seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut s = lock(sinks());
    if let Some(f) = s.file.as_mut() {
        f.write(&l.to_file_line());
    }
    if s.ring.len() >= RING {
        s.ring.pop_front();
    }
    s.ring.push_back(l);
}

// ------------------------------------------------------------ public api

/// The app's data folder: `$DUBFIT_DATA_DIR`, else the folder of
/// `$DUBFIT_CONFIG`, else `%APPDATA%\dubfit`, `$XDG_CONFIG_HOME/dubfit` or
/// `~/.config/dubfit` (where `config.toml` lives).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = data_override()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return Some(d);
    }
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(d) = env("DUBFIT_DATA_DIR") {
        return Some(d);
    }
    if let Some(c) = env("DUBFIT_CONFIG") {
        return c.parent().map(Path::to_path_buf);
    }
    env("APPDATA")
        .or_else(|| env("XDG_CONFIG_HOME"))
        .or_else(|| env("HOME").map(|h| h.join(".config")))
        .map(|d| d.join("dubfit"))
}

fn data_override() -> &'static RwLock<Option<PathBuf>> {
    static D: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
    D.get_or_init(RwLock::default)
}

/// Uses `dir` as the data folder in this process (tests; the GUI's
/// `--data-dir`).
pub fn set_data_dir(dir: Option<PathBuf>) {
    *data_override().write().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// `<data>/logs`.
pub fn log_dir() -> Option<PathBuf> {
    data_dir().map(|d| d.join("logs"))
}

/// The current level.
pub fn level() -> Level {
    Level::from_u8(LEVEL.load(Ordering::Relaxed))
}

/// Changes the level at once (no restart).
pub fn set_level(l: Level) {
    LEVEL.store(l as u8, Ordering::Relaxed);
    tracing::callsite::rebuild_interest_cache();
}

/// Starts the app log for `process` (`gui`, `cli`) in [`log_dir`], at the
/// saved level; trims old files. Safe to call more than once (later calls
/// only change the folder).
pub fn init(process: &str) -> Option<PathBuf> {
    let dir = log_dir()?;
    init_at(&dir, process).ok()?;
    if let Some(l) = Level::parse(&AppSettings::load().log_level) {
        set_level(l);
    }
    Some(dir)
}

/// [`init`] with an explicit folder (tests; the level stays as it is).
pub fn init_at(dir: &Path, process: &str) -> std::io::Result<()> {
    install();
    let _ = trim(dir);
    let f = FileSink::open(dir, process)?;
    lock(sinks()).file = Some(f);
    Ok(())
}

/// Installs the subscriber and the panic hook (once per process). Lines
/// then reach the ring even without a file.
pub fn install() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let _ = tracing::subscriber::set_global_default(AppSubscriber);
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let bt = std::backtrace::Backtrace::force_capture();
            let at = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            tracing::error!(target: "app", "panic{at}: {msg}\n{bt}");
            prev(info);
        }));
    });
}

/// The file this process writes, if any.
pub fn current_file() -> Option<PathBuf> {
    lock(sinks()).file.as_ref().map(FileSink::path)
}

/// The newest lines of this process matching `f`, oldest first.
pub fn recent(f: &Filter) -> Vec<Line> {
    let s = lock(sinks());
    let mut out: Vec<Line> = s
        .ring
        .iter()
        .rev()
        .filter(|l| f.matches(l))
        .take(f.cap())
        .cloned()
        .collect();
    out.reverse();
    out
}

/// The newest sequence number handed out.
pub fn last_seq() -> u64 {
    SEQ.load(Ordering::Relaxed).saturating_sub(1)
}

/// The log files in `dir`, newest first.
pub fn files(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime, u64)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let m = e.metadata().ok()?;
            (m.is_file() && p.extension().is_some_and(|x| x == "log"))
                .then(|| (p, m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()))
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
    v
}

/// Size and count of the log folder.
pub fn folder_size(dir: &Path) -> (u64, usize) {
    let f = files(dir);
    (f.iter().map(|x| x.2).sum(), f.len())
}

/// Deletes log files older than [`KEEP_DAYS`], then the oldest until the
/// folder holds at most [`FOLDER_CAP`] bytes. Returns how many went.
pub fn trim(dir: &Path) -> std::io::Result<usize> {
    trim_with(dir, KEEP_DAYS, FOLDER_CAP)
}

fn trim_with(dir: &Path, days: u64, cap: u64) -> std::io::Result<usize> {
    let now = std::time::SystemTime::now();
    let max_age = std::time::Duration::from_secs(days * 86_400);
    let mut n = 0;
    let mut total = 0u64;
    let current = current_file();
    for (p, t, len) in files(dir) {
        let old = now.duration_since(t).unwrap_or_default() > max_age;
        if Some(&p) != current.as_ref() && (old || total + len > cap) {
            if std::fs::remove_file(&p).is_ok() {
                n += 1;
            }
        } else {
            total += len;
        }
    }
    Ok(n)
}

/// Lines from the newest log files in `dir` (other processes too),
/// matching `f`, oldest first.
pub fn read_files(dir: &Path, f: &Filter) -> Vec<Line> {
    let cap = f.cap();
    let mut f2 = f.clone();
    f2.after = None;
    let mut out: Vec<Line> = Vec::new();
    for (p, _, _) in files(dir) {
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let mut lines: Vec<Line> = Vec::new();
        for raw in text.lines() {
            if let Some(rest) = raw.strip_prefix("    ")
                && let Some(last) = lines.last_mut()
            {
                last.message.push('\n');
                last.message.push_str(rest);
                continue;
            }
            if let Some(l) = Line::parse_file_line(raw) {
                lines.push(l);
            }
        }
        for l in lines.into_iter().rev().filter(|l| f2.matches(l)) {
            out.push(l);
            if out.len() >= cap {
                break;
            }
        }
        if out.len() >= cap {
            break;
        }
    }
    out.reverse();
    out.sort_by_key(|l| l.ts_ms);
    out
}

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(search: &str) -> Filter {
        Filter {
            search: Some(search.into()),
            limit: 100,
            ..Default::default()
        }
    }

    #[test]
    fn lines_reach_the_file_and_the_ring_with_levels_and_areas() {
        let _g = test_lock();
        let d = tempfile::tempdir().unwrap();
        init_at(d.path(), "test").unwrap();
        set_level(Level::Info);
        tracing::info!(target: "tools", job = 12i64, "ffmpeg exit 0 in 3.1 s alpha-1");
        tracing::warn!(target: "dubfit_core::api", "project warning alpha-1");
        tracing::debug!(target: "tools", "hidden at info alpha-1");
        tracing::info!(target: "mcp", job = Some(4i64), "multi\nline alpha-1");
        let v = recent(&only("alpha-1"));
        assert_eq!(v.len(), 3, "{v:?}");
        assert_eq!(v[0].area, "tools");
        assert_eq!(v[0].job, Some(12));
        assert_eq!(v[1].area, "project");
        assert_eq!(v[1].level, Level::Warn);
        assert_eq!(v[2].job, Some(4));
        assert!(v[0].seq < v[1].seq);
        // Filters: level, area aliases, job, after.
        let mut f = only("alpha-1");
        f.level = Some(Level::Warn);
        assert_eq!(recent(&f).len(), 1);
        let mut f = only("alpha-1");
        f.areas = vec!["MCP".into(), "tasks".into()];
        assert_eq!(recent(&f).len(), 1);
        let mut f = only("alpha-1");
        f.job = Some(12);
        assert_eq!(recent(&f).len(), 1);
        let mut f = only("alpha-1");
        f.after = Some(v[1].seq);
        assert_eq!(recent(&f).len(), 1);
        // The file holds the same lines and reads back.
        let text = std::fs::read_to_string(current_file().unwrap()).unwrap();
        assert!(
            text.contains(" INFO  tools [job 12] ffmpeg exit 0"),
            "{text}"
        );
        assert!(text.contains("multi\n    line alpha-1"), "{text}");
        let back = read_files(d.path(), &only("alpha-1"));
        assert_eq!(back.len(), 3, "{back:?}");
        assert_eq!(back[2].message, "multi\nline alpha-1");
        assert_eq!(back[0].job, Some(12));
    }

    #[test]
    fn level_changes_apply_at_once() {
        let _g = test_lock();
        install();
        set_level(Level::Info);
        tracing::debug!(target: "jobs", "beta-2 before");
        set_level(Level::Debug);
        tracing::debug!(target: "jobs", "beta-2 after");
        set_level(Level::Error);
        tracing::warn!(target: "jobs", "beta-2 warn at error");
        set_level(Level::Info);
        let v = recent(&only("beta-2"));
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].message.ends_with("after"));
    }

    #[test]
    fn secrets_are_never_written() {
        let _g = test_lock();
        install();
        set_level(Level::Info);
        let tok = "0123456789abcdef0123456789abcdef";
        register_secret(tok);
        tracing::info!(target: "mcp", token = tok, api_key = "sk-xyz", "gamma-3 call with {tok}");
        let v = recent(&only("gamma-3"));
        assert_eq!(v.len(), 1);
        let m = &v[0].message;
        assert!(!m.contains(tok) && !m.contains("sk-xyz"), "{m}");
        assert!(
            m.contains("token=<redacted>") && m.contains("api_key=<redacted>"),
            "{m}"
        );
        assert!(is_secret_name("Authorization") && !is_secret_name("track"));
    }

    #[test]
    fn old_and_oversized_files_are_trimmed() {
        let _g = test_lock();
        let d = tempfile::tempdir().unwrap();
        for (i, n) in [3000u64, 3000, 3000].iter().enumerate() {
            std::fs::write(
                d.path().join(format!("cli-{i}.log")),
                vec![b'x'; *n as usize],
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::write(d.path().join("notes.txt"), "keep").unwrap();
        // 7000 bytes allowed: the oldest file goes.
        assert_eq!(trim_with(d.path(), 14, 7000).unwrap(), 1);
        assert!(!d.path().join("cli-0.log").exists());
        assert!(d.path().join("cli-2.log").exists() && d.path().join("notes.txt").exists());
        // Age: everything older than 0 days goes.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(trim_with(d.path(), 0, u64::MAX).unwrap(), 2);
        assert_eq!(folder_size(d.path()).1, 0);
    }

    #[test]
    fn panics_are_logged_with_a_backtrace() {
        let _g = test_lock();
        install();
        set_level(Level::Info);
        let r = std::panic::catch_unwind(|| panic!("delta-4 boom"));
        assert!(r.is_err());
        let v = recent(&only("delta-4"));
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].level, Level::Error);
        assert!(v[0].message.contains("panic at "), "{}", v[0].message);
        assert!(v[0].message.lines().count() > 2, "a backtrace follows");
    }

    #[test]
    fn file_lines_round_trip() {
        let l = Line {
            seq: 9,
            ts_ms: 1_795_000_000_123,
            level: Level::Warn,
            area: "ui-bridge".into(),
            message: "x [y] z".into(),
            job: None,
        };
        let back = Line::parse_file_line(&l.to_file_line()).unwrap();
        assert_eq!(back, Line { seq: 0, ..l });
    }

    /// GUI paths log through tracing, never `eprintln!` (the GUI has no
    /// console).
    #[test]
    fn no_stray_eprintln_in_gui_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut bad = Vec::new();
        for c in ["core", "desktop", "playback", "jobs", "mcp"] {
            let mut stack = vec![root.join(c).join("src")];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        let t = std::fs::read_to_string(&p).unwrap();
                        let code = t.split("#[cfg(test)]\nmod tests").next().unwrap();
                        for (i, l) in code.lines().enumerate() {
                            if l.contains("eprintln!(") && !l.trim_start().starts_with("//") {
                                bad.push(format!("{}:{}", p.display(), i + 1));
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "eprintln! in GUI paths: {bad:?}");
    }
}
