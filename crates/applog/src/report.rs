//! The debug report: a zip with the recent log files and `report.json`
//! (versions, settings, tool health), never media; folder paths hidden on
//! request.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// At most this many bytes of logs go into a report (newest first).
pub const REPORT_LOG_CAP: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportOptions {
    /// Log files modified in the last `days` days.
    pub days: u32,
    /// Replace every folder path by `<folder>` (the file name stays).
    pub hide_paths: bool,
}

impl Default for ReportOptions {
    fn default() -> Self {
        Self {
            days: 2,
            hide_paths: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportSummary {
    pub path: String,
    pub files: Vec<String>,
    pub bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("debug report: {0}")]
    Io(#[from] std::io::Error),
    #[error("debug report: {0}")]
    Zip(#[from] zip::result::ZipError),
}

/// Writes the report to `path`: the log files of `log_dir` from the last
/// `days` days and `report.json` (`info` plus the app settings and the
/// log level), every string masked and, with `hide_paths`, folder-free.
pub fn write(
    path: &Path,
    log_dir: Option<&Path>,
    opts: &ReportOptions,
    info: Value,
) -> Result<ReportSummary, ReportError> {
    let file = std::fs::File::create(path)?;
    let mut z = zip::ZipWriter::new(file);
    let o = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut names = Vec::new();
    let mut report = serde_json::json!({
        "app": info,
        "settings": crate::AppSettings::load(),
        "log_level": crate::level().name(),
        "created": crate::format_utc(crate::now_ms()),
        "options": opts,
    });
    clean_value(&mut report, opts.hide_paths);
    z.start_file("report.json", o)?;
    z.write_all(
        serde_json::to_string_pretty(&report)
            .unwrap_or_default()
            .as_bytes(),
    )?;
    names.push("report.json".to_string());
    if let Some(dir) = log_dir {
        let since = std::time::SystemTime::now()
            - std::time::Duration::from_secs(u64::from(opts.days.max(1)) * 86_400);
        let mut total = 0u64;
        for (p, t, len) in crate::files(dir) {
            if t < since || total + len > REPORT_LOG_CAP {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let text = clean(&text, opts.hide_paths);
            let name = format!(
                "logs/{}",
                p.file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            z.start_file(name.as_str(), o)?;
            z.write_all(text.as_bytes())?;
            total += len;
            names.push(name);
        }
    }
    z.finish()?;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(ReportSummary {
        path: path.display().to_string(),
        files: names,
        bytes,
    })
}

/// Zips `files` (by file name, flat) into `out`.
pub fn zip_files(out: &Path, files: &[std::path::PathBuf]) -> Result<(), ReportError> {
    let mut z = zip::ZipWriter::new(std::fs::File::create(out)?);
    let o = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for f in files {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        z.start_file(name.as_str(), o)?;
        z.write_all(&std::fs::read(f)?)?;
    }
    z.finish()?;
    Ok(())
}

fn clean(s: &str, hide: bool) -> String {
    let m = crate::mask(s);
    if hide { hide_paths(&m) } else { m }
}

fn clean_value(v: &mut Value, hide: bool) {
    match v {
        Value::String(s) => *s = clean(s, hide),
        Value::Array(a) => a.iter_mut().for_each(|x| clean_value(x, hide)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if crate::is_secret_name(k) && x.is_string() {
                    *x = Value::String("<redacted>".into());
                } else {
                    clean_value(x, hide);
                }
            }
        }
        _ => {}
    }
}

/// Replaces the folder of every absolute path in `s` by `<folder>`:
/// `D:\media\show\a.mkv` → `<folder>\a.mkv`, `/srv/media/x/y.wav` →
/// `<folder>/y.wav`, `\\server\share\f` → `<folder>\f`. A path inside
/// double quotes may contain spaces; elsewhere it ends at whitespace or
/// `"`, `'`, `,`, `;`, `)`, `]`. URLs are left alone.
pub fn hide_paths(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        let prev = if i == 0 { ' ' } else { c[i - 1] };
        let boundary = !(prev.is_alphanumeric()
            || prev == '_'
            || prev == ':'
            || prev == '/'
            || prev == '\\'
            || prev == '.');
        let drive = c[i].is_ascii_alphabetic()
            && c.get(i + 1) == Some(&':')
            && matches!(c.get(i + 2), Some('\\') | Some('/'))
            && boundary;
        let unc = c[i] == '\\'
            && c.get(i + 1) == Some(&'\\')
            && boundary
            && c.get(i + 2).is_some_and(|x| x.is_alphanumeric());
        let unix = c[i] == '/'
            && boundary
            && c.get(i + 1)
                .is_some_and(|x| x.is_alphanumeric() || *x == '.');
        if drive || unc || unix {
            let quoted = prev == '"';
            let mut j = i;
            while j < c.len() {
                let x = c[j];
                let stop = if quoted {
                    x == '"' || x == '\n'
                } else {
                    x.is_whitespace() || matches!(x, '"' | '\'' | ',' | ';' | ')' | ']')
                };
                if stop {
                    break;
                }
                j += 1;
            }
            let path: String = c[i..j].iter().collect();
            let seps = path.chars().filter(|x| *x == '/' || *x == '\\').count();
            let enough = if unix { seps >= 2 } else { seps >= 1 };
            if enough && let Some(k) = path.rfind(['/', '\\']) {
                let sep = &path[k..k + 1];
                let tail = &path[k + 1..];
                out.push_str("<folder>");
                out.push_str(sep);
                out.push_str(tail);
            } else {
                out.push_str(&path);
            }
            i = j;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_zips_recent_logs_and_hides_folders() {
        let _g = crate::test_lock();
        crate::install();
        crate::set_level(crate::Level::Info);
        let d = tempfile::tempdir().unwrap();
        let logs = d.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let tok = "fedcba9876543210fedcba9876543210";
        crate::register_secret(tok);
        std::fs::write(
            logs.join("gui-1.log"),
            format!(
                "2026-11-28T00:14:02.118Z INFO  tools ffmpeg -i D:\\media\\show\\a.mkv -o /srv/media/x/y.wav token {tok}\n"
            ),
        )
        .unwrap();
        let out = d.path().join("report.zip");
        let info = serde_json::json!({"version": "0.1.0", "tools": [{"path": "C:\\Tools\\ffmpeg\\ffmpeg.exe"}], "mcp_token": "abc"});
        let r = write(&out, Some(&logs), &ReportOptions::default(), info).unwrap();
        assert_eq!(r.files, ["report.json", "logs/gui-1.log"]);
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut z.by_name("logs/gui-1.log").unwrap(), &mut text)
            .unwrap();
        assert!(
            text.contains("<folder>\\a.mkv") && text.contains("<folder>/y.wav"),
            "{text}"
        );
        assert!(!text.contains(tok) && !text.contains("media"), "{text}");
        let mut rep = String::new();
        std::io::Read::read_to_string(&mut z.by_name("report.json").unwrap(), &mut rep).unwrap();
        assert!(rep.contains("<folder>\\\\ffmpeg.exe"), "{rep}");
        assert!(!rep.contains("abc") && !rep.contains("Tools"), "{rep}");
    }

    #[test]
    fn hides_folders_but_not_urls() {
        assert_eq!(
            hide_paths("open \"D:\\my media\\a b.mkv\" now"),
            "open \"<folder>\\a b.mkv\" now"
        );
        assert_eq!(
            hide_paths("\\\\nas.local\\Share\\audio\\x.wav"),
            "<folder>\\x.wav"
        );
        assert_eq!(
            hide_paths("see https://utp.to/pages/33 and /usr/bin/x,"),
            "see https://utp.to/pages/33 and <folder>/x,"
        );
        assert_eq!(hide_paths("ratio 25/24 at 1/2"), "ratio 25/24 at 1/2");
        assert_eq!(hide_paths("cwd=/tmp/a"), "cwd=<folder>/a");
    }
}
