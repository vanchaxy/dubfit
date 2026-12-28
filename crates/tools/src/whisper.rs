//! The faster-whisper(-xxl) driver (subtitle sync method 4).
//!
//! Whisper is used for **timing and classification only**, never to make
//! subtitles: word timestamps + VAD give a speech activity timeline of the
//! reference audio ([`run`] keeps only the times), and ad detection
//! reads the text of short candidate spans through [`run_raw`] to classify
//! them. Whisper's own output files are always deleted after reading.
//!
//! The command is
//! `faster-whisper-xxl IN --model M --model_dir <exe dir>/_models
//!  --language L --output_format json --output_dir DIR --word_timestamps True
//!  --vad_filter True --beep_off --print_progress`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{ToolCommand, ToolId, Tools};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhisperOptions {
    /// Model name (`medium`, `large-v3`, …).
    pub model: String,
    /// Model folder; default: `_models` next to the executable.
    pub model_dir: Option<PathBuf>,
    /// Whisper language code (`ja`, `en`, `uk`); `None` = detect.
    pub language: Option<String>,
    /// `cuda`, `cpu`; `None` = whisper's default (CUDA when present).
    pub device: Option<String>,
    /// `--compute_type` (`int8_float16`, …); `None` = auto.
    pub compute_type: Option<String>,
    /// Extra flags (e.g. `--ff_vocal_extract mdx_kim2
    /// --vad_method pyannote_v3 --sentence` for ad transcripts).
    #[serde(default)]
    pub extra_args: Vec<String>,
    /// Words to expect (`--initial_prompt`, carried into every window by
    /// whisper's default `--reprompt`): the episode's rare words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

impl Default for WhisperOptions {
    fn default() -> Self {
        Self {
            model: "medium".into(),
            model_dir: None,
            language: None,
            device: None,
            compute_type: None,
            extra_args: Vec::new(),
            prompt: None,
        }
    }
}

impl WhisperOptions {
    /// A stable key of everything that changes the timings (for caches).
    pub fn cache_key(&self) -> String {
        let mut k = format!(
            "{}-{}-{}-{}",
            self.model,
            self.language.as_deref().unwrap_or("auto"),
            self.device.as_deref().unwrap_or("dev"),
            self.compute_type.as_deref().unwrap_or("auto")
        );
        if !self.extra_args.is_empty() || self.prompt.is_some() {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.extra_args.hash(&mut h);
            self.prompt.hash(&mut h);
            let _ = write!(k, "-x{:08x}", h.finish() as u32);
        }
        k
    }
}

/// One speech segment with its word timings (seconds from the start of the
/// decoded input).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechSegment {
    pub start: f64,
    pub end: f64,
    pub words: Vec<(f64, f64)>,
}

/// The speech timeline: timings only.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SpeechTimeline {
    pub segments: Vec<SpeechSegment>,
    pub language: Option<String>,
    pub model: String,
    /// Wall-clock seconds whisper took (0 when read from a cache).
    #[serde(default)]
    pub run_secs: f64,
    /// A non-zero exit after a complete run.
    #[serde(default)]
    pub exit_note: Option<String>,
}

impl SpeechTimeline {
    pub fn word_count(&self) -> usize {
        self.segments.iter().map(|s| s.words.len()).sum()
    }

    /// Speech activity intervals: word spans (segment spans when a segment
    /// has no words), merged across gaps shorter than `merge_gap`.
    pub fn intervals(&self, merge_gap: f64) -> Vec<(f64, f64)> {
        let mut v: Vec<(f64, f64)> = Vec::new();
        for s in &self.segments {
            if s.words.is_empty() {
                v.push((s.start, s.end));
            } else {
                v.extend(s.words.iter().copied());
            }
        }
        v.retain(|w| w.1 > w.0);
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, f64)> = Vec::new();
        for w in v {
            match out.last_mut() {
                Some(l) if w.0 - l.1 <= merge_gap => l.1 = l.1.max(w.1),
                _ => out.push(w),
            }
        }
        out
    }

    /// Total speech seconds.
    pub fn speech_secs(&self) -> f64 {
        self.intervals(0.0).iter().map(|(a, b)| b - a).sum()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WhisperError {
    #[error(transparent)]
    Tool(#[from] crate::ToolError),
    #[error(transparent)]
    Process(#[from] crate::ProcessError),
    #[error("whisper output: {0}")]
    Output(String),
}

/// ISO 639-2 (`jpn`) → whisper's code (`ja`).
pub fn lang_code(iso: &str) -> Option<&'static str> {
    Some(match iso.to_ascii_lowercase().as_str() {
        "jpn" | "ja" => "ja",
        "eng" | "en" => "en",
        "ukr" | "uk" => "uk",
        "rus" | "ru" => "ru",
        "kor" | "ko" => "ko",
        "chi" | "zho" | "zh" => "zh",
        "fre" | "fra" | "fr" => "fr",
        "ger" | "deu" | "de" => "de",
        "spa" | "es" => "es",
        "ita" | "it" => "it",
        "pol" | "pl" => "pl",
        "por" | "pt" => "pt",
        "tur" | "tr" => "tr",
        "hin" | "hi" => "hi",
        _ => return None,
    })
}

/// The `_models` folder next to the executable.
pub fn default_model_dir(exe: &Path) -> Option<PathBuf> {
    exe.parent().map(|d| d.join("_models"))
}

/// The command for `input` (any media file whisper's ffmpeg reads; a 16 kHz
/// mono WAV is best).
pub fn command(
    tools: &Tools,
    input: &Path,
    out_dir: &Path,
    o: &WhisperOptions,
) -> Result<ToolCommand, WhisperError> {
    let exe = tools.path(ToolId::Whisper)?;
    let model_dir = o.model_dir.clone().or_else(|| default_model_dir(&exe));
    let mut c = tools
        .command(ToolId::Whisper)?
        .path_arg(input)
        .args(["--model", &o.model]);
    if let Some(d) = model_dir {
        c = c.arg("--model_dir").path_arg(d);
    }
    if let Some(l) = &o.language {
        c = c.args(["--language", l]);
    }
    if let Some(d) = &o.device {
        c = c.args(["--device", d]);
    }
    if let Some(ct) = &o.compute_type {
        c = c.args(["--compute_type", ct]);
    }
    for a in &o.extra_args {
        c = c.arg(a);
    }
    if let Some(p) = o.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
        c = c.args(["--initial_prompt", p]);
    }
    Ok(c.args(["--output_format", "json"])
        .arg("--output_dir")
        .path_arg(out_dir)
        .args([
            "--word_timestamps",
            "True",
            "--vad_filter",
            "True",
            "--beep_off",
            "--print_progress",
        ])
        .current_dir(out_dir)
        .timeout(Duration::from_secs(4 * 3600))
        .idle_timeout(Duration::from_secs(30 * 60)))
}

fn num(v: &serde_json::Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Reads the timings of whisper's JSON output (text is ignored).
pub fn parse_json(json: &str, model: &str) -> Result<SpeechTimeline, WhisperError> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| WhisperError::Output(e.to_string()))?;
    let segs = v
        .get("segments")
        .and_then(|s| s.as_array())
        .ok_or_else(|| WhisperError::Output("no `segments` array".into()))?;
    let mut out = Vec::new();
    for s in segs {
        let (Some(a), Some(b)) = (s.get("start").and_then(num), s.get("end").and_then(num)) else {
            continue;
        };
        let words = s
            .get("words")
            .and_then(|w| w.as_array())
            .map(|ws| {
                ws.iter()
                    .filter_map(|w| {
                        Some((w.get("start").and_then(num)?, w.get("end").and_then(num)?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(SpeechSegment {
            start: a,
            end: b,
            words,
        });
    }
    Ok(SpeechTimeline {
        segments: out,
        language: v
            .get("language")
            .and_then(|l| l.as_str())
            .map(str::to_string),
        model: model.into(),
        run_secs: 0.0,
        exit_note: None,
    })
}

/// The raw result of one whisper run.
#[derive(Debug, Clone)]
pub struct RawRun {
    /// whisper's JSON output (segments with text and words).
    pub json: serde_json::Value,
    pub run_secs: f64,
    /// A non-zero exit after a complete run.
    pub exit_note: Option<String>,
}

/// One whisper run at a time in this process: parallel jobs (ad detection
/// on several tracks, speech timelines) would each download the model when
/// it is missing and fight over the GPU.
static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Whether another whisper run holds the gate right now (for a "waiting"
/// progress line).
pub fn busy() -> bool {
    GATE.try_lock().is_err()
}

/// faster-whisper-xxl's crash at its own teardown after a complete run on
/// CUDA: 0xC0000409 (STATUS_STACK_BUFFER_OVERRUN). With complete output it
/// is no failure.
pub fn is_teardown_crash(code: Option<i32>) -> bool {
    code.is_some_and(|c| c as u32 == 0xC000_0409)
}

/// The Python exception's own line of a failed run ("RuntimeError: CUDA
/// failed with error out of memory"): the last line whose first word,
/// before a colon, ends in `Error` or `Exception`.
pub fn failure_line(text: &str) -> Option<String> {
    text.split(['\n', '\r'])
        .map(str::trim)
        .rev()
        .find(|l| {
            l.split_once(':').is_some_and(|(w, _)| {
                !w.contains(' ') && (w.ends_with("Error") || w.ends_with("Exception"))
            })
        })
        .map(str::to_string)
}

/// A CUDA out-of-memory failure: the GPU is used by another program.
pub fn is_gpu_busy(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("out of memory")
        && (l.contains("cuda") || l.contains("cublas") || l.contains("cudnn"))
}

/// How long a turn's lock file may go untouched before another process
/// takes it over (its holder crashed).
pub const LOCK_STALE: Duration = Duration::from_secs(180);
const LOCK_BEAT: Duration = Duration::from_secs(30);

/// Whisper's turn on this computer: a lock file that the GUI, the CLI, the
/// MCP server and tests share, kept fresh while the run lasts and removed
/// when it ends.
pub struct MachineTurn {
    path: std::path::PathBuf,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for MachineTurn {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Waits for whisper's turn in `dir` (calling `waiting` once when it has
/// to wait); `cancelled` stops the wait.
pub fn machine_turn(
    dir: &Path,
    cancelled: &dyn Fn() -> bool,
    waiting: &mut dyn FnMut(),
) -> Result<MachineTurn, WhisperError> {
    use std::io::Write;
    let path = dir.join("dubfit-whisper.lock");
    let _ = std::fs::create_dir_all(dir);
    let mut told = false;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (p2, s2) = (path.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(500));
                        let fresh = std::fs::metadata(&p2)
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|e| e < LOCK_BEAT);
                        if !fresh
                            && !s2.load(std::sync::atomic::Ordering::Relaxed)
                            && let Ok(f) = std::fs::OpenOptions::new().write(true).open(&p2)
                        {
                            let _ = f.set_modified(std::time::SystemTime::now());
                        }
                    }
                });
                return Ok(MachineTurn { path, stop });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|e| e > LOCK_STALE);
                if stale {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                if !told {
                    told = true;
                    waiting();
                }
                if cancelled() {
                    return Err(WhisperError::Output(
                        "cancelled while waiting for whisper".into(),
                    ));
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(e) => {
                // No shared folder: run without a machine-wide turn.
                tracing::warn!(target: "tools", "whisper lock {}: {e}", path.display());
                return Ok(MachineTurn {
                    path: dir.join("dubfit-whisper.unused"),
                    stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                });
            }
        }
    }
}

/// Runs whisper on `input` in `work_dir` and returns its JSON output.
/// Every file whisper wrote is deleted after reading; callers decide what
/// to keep (the speech timeline keeps timings only; ad detection keeps
/// the text of candidate spans in its own cache).
pub fn run_raw(
    tools: &Tools,
    input: &Path,
    work_dir: &Path,
    o: &WhisperOptions,
) -> Result<RawRun, WhisperError> {
    tools.path(ToolId::Whisper)?;
    // Waits for any other run; a panicked holder doesn't block the rest.
    let _turn = GATE.lock().unwrap_or_else(|e| e.into_inner());
    // And for whisper in another process on this computer: they share the
    // turn in the temporary folder.
    let cancelled = || tools.cancel_token().is_some_and(|t| t.is_cancelled());
    let _machine = machine_turn(&std::env::temp_dir(), &cancelled, &mut || {
        tracing::info!(target: "tools", "waiting for whisper in another Dub Fitter process");
    })?;
    std::fs::create_dir_all(work_dir)
        .map_err(|e| WhisperError::Output(format!("{}: {e}", work_dir.display())))?;
    let t0 = std::time::Instant::now();
    // faster-whisper-xxl can exit non-zero after a complete run on CUDA
    // (teardown); the JSON it wrote decides, the status is a note.
    let mut r = command(tools, input, work_dir, o).and_then(|c| Ok(c.run()?));
    // The GPU used by another program: once more after a pause.
    if let Ok(out) = &r
        && !out.success()
        && failure_line(&format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
        .is_some_and(|l| is_gpu_busy(&l))
        && !work_dir
            .join(format!(
                "{}.json",
                input
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ))
            .exists()
    {
        tracing::warn!(target: "tools", "whisper: the GPU ran out of memory; trying once more in 30 s");
        std::thread::sleep(Duration::from_secs(30));
        r = command(tools, input, work_dir, o).and_then(|c| Ok(c.run()?));
    }
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let json_path = work_dir.join(format!("{stem}.json"));
    let parsed = r.and_then(|out| {
        let json = std::fs::read_to_string(&json_path).map_err(|e| {
            let all = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let why = failure_line(&all);
            let hint = match &why {
                Some(l) if is_gpu_busy(l) => {
                    " — the GPU is busy (out of memory): close the program using it and run again"
                }
                _ => "",
            };
            WhisperError::Output(format!(
                "whisper failed ({}): {}{hint} ({}: {e}):\n{}",
                out.status,
                why.as_deref().unwrap_or("no JSON written"),
                json_path.display(),
                out.stderr_tail(20)
            ))
        })?;
        let v: serde_json::Value =
            serde_json::from_str(&json).map_err(|e| WhisperError::Output(e.to_string()))?;
        let note = if out.success() {
            None
        } else if is_teardown_crash(out.status.code()) {
            // Its own teardown after a complete run: logged only.
            tracing::info!(
                target: "tools",
                "whisper exited with {} at its teardown after writing complete output (known, harmless)",
                out.status
            );
            None
        } else {
            Some(format!(
                "whisper exited with {} after writing its output",
                out.status
            ))
        };
        Ok((v, note))
    });
    // Drop every file whisper wrote.
    if let Ok(rd) = std::fs::read_dir(work_dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&stem) && e.path() != input {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let (json, exit_note) = parsed?;
    Ok(RawRun {
        json,
        run_secs: t0.elapsed().as_secs_f64(),
        exit_note,
    })
}

/// Runs whisper on `input` in `work_dir` (created; whisper's own output is
/// deleted after parsing, so no transcript text stays on disk) and keeps
/// the timings only.
pub fn run(
    tools: &Tools,
    input: &Path,
    work_dir: &Path,
    o: &WhisperOptions,
) -> Result<SpeechTimeline, WhisperError> {
    let raw = run_raw(tools, input, work_dir, o)?;
    let mut tl = parse_json(&raw.json.to_string(), &o.model)?;
    tl.exit_note = raw.exit_note;
    tl.run_secs = raw.run_secs;
    Ok(tl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timings_only() {
        let j = r#"{"text":"x","language":"ja","segments":[
            {"id":0,"start":1.0,"end":3.2,"text":"secret","words":[
                {"start":1.0,"end":1.4,"word":"a","probability":0.9},
                {"start":1.5,"end":2.0,"word":"b"},
                {"start":2.9,"end":3.2,"word":"c"}]},
            {"id":1,"start":10.0,"end":11.0,"text":"y"}]}"#;
        let t = parse_json(j, "medium").unwrap();
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.word_count(), 3);
        assert_eq!(t.language.as_deref(), Some("ja"));
        assert_eq!(t.intervals(0.2), vec![(1.0, 2.0), (2.9, 3.2), (10.0, 11.0)]);
        assert!(!serde_json::to_string(&t).unwrap().contains("secret"));
        assert_eq!(lang_code("jpn"), Some("ja"));
    }

    #[test]
    fn command_line() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("faster-whisper-xxl");
        std::fs::write(&exe, b"").unwrap();
        let tools = Tools::new(crate::ToolSettings::default().with_override(ToolId::Whisper, &exe));
        let o = WhisperOptions {
            language: Some("ja".into()),
            ..Default::default()
        };
        let c = command(&tools, Path::new("/t/ref.wav"), Path::new("/t/w"), &o).unwrap();
        let d = c.display();
        assert!(d.contains("--model medium"), "{d}");
        assert!(d.contains("_models"), "{d}");
        assert!(d.contains("--output_format json"), "{d}");
        assert!(d.contains("--word_timestamps True"), "{d}");
        assert!(d.contains("--language ja"), "{d}");
    }

    /// The teardown crash with complete output is no failure.
    #[test]
    fn teardown_crash_is_not_a_failure() {
        assert!(is_teardown_crash(Some(0xC000_0409u32 as i32)));
        assert!(!is_teardown_crash(Some(9)));
        assert!(!is_teardown_crash(Some(1)));
        assert!(!is_teardown_crash(None));
    }

    #[test]
    fn failure_names_the_exception() {
        let tb = "Traceback (most recent call last):\n  File \"D:\\x\\__main__.py\", line 2324, in <module>\n  File \"x.py\", line 9, in f\nRuntimeError: CUDA failed with error out of memory\n";
        let l = failure_line(tb).unwrap();
        assert_eq!(l, "RuntimeError: CUDA failed with error out of memory");
        assert!(is_gpu_busy(&l));
        assert_eq!(
            failure_line(
                "x\nValueError: bad value\n 50% | 1/2 | 00:01<<00:01 | 1.0 audio seconds/s"
            )
            .as_deref(),
            Some("ValueError: bad value")
        );
        assert_eq!(failure_line("Note: all good"), None);
        assert!(!is_gpu_busy("ValueError: out of range"));
    }

    #[test]
    fn lock_file_turns() {
        let d = tempfile::tempdir().unwrap();
        let a = machine_turn(d.path(), &|| false, &mut || {}).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let p = d.path().to_path_buf();
        let h = std::thread::spawn(move || {
            let mut waited = false;
            let b = machine_turn(&p, &|| false, &mut || waited = true).unwrap();
            tx.send(waited).unwrap();
            drop(b);
        });
        std::thread::sleep(Duration::from_millis(1500));
        assert!(rx.try_recv().is_err(), "the second waits for the first");
        drop(a);
        assert!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            "it said it waited"
        );
        h.join().unwrap();
        // A stale lock (its holder crashed) is taken over.
        let lock = d.path().join("dubfit-whisper.lock");
        std::fs::write(&lock, "1").unwrap();
        let old = std::time::SystemTime::now() - LOCK_STALE - Duration::from_secs(5);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let c = machine_turn(d.path(), &|| false, &mut || {}).unwrap();
        drop(c);
        assert!(!lock.exists());
        // Cancelled while waiting.
        let _held = machine_turn(d.path(), &|| false, &mut || {}).unwrap();
        assert!(machine_turn(d.path(), &|| true, &mut || {}).is_err());
    }
}
