//! Check existing MKV files against the utp rules without a project:
//! the validator of `dubfit validate` per file, the season checks
//! across several files, every finding with its plain sentence, grouped per
//! track, and MediaInfo per file. Read only.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult};
use crate::steps::finding_plain;
use crate::types::ReleaseCheckReq;

/// A validator finding with the sentence that says what to change.
#[derive(Debug, Clone, Serialize)]
pub struct PlainFinding {
    #[serde(flatten)]
    pub finding: mux::Finding,
    pub plain: String,
}

impl From<&mux::Finding> for PlainFinding {
    fn from(f: &mux::Finding) -> Self {
        PlainFinding {
            finding: f.clone(),
            plain: finding_plain(&f.message),
        }
    }
}

/// One track of a checked file with the findings that concern it.
#[derive(Debug, Clone, Serialize)]
pub struct CheckedTrack {
    pub id: u32,
    /// `video`, `audio`, `subtitles`, …
    pub kind: String,
    pub codec: String,
    pub lang: String,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub commentary: bool,
    pub findings: Vec<PlainFinding>,
}

/// One checked file.
#[derive(Debug, Clone, Serialize)]
pub struct CheckedFile {
    /// As the validator names it (the path as given).
    pub file: String,
    pub path: PathBuf,
    pub file_name: String,
    /// The release name read from the file name.
    pub release_name: Option<String>,
    /// Why the file name isn't a release name.
    pub name_error: Option<String>,
    pub passes: bool,
    pub errors: usize,
    pub warnings: usize,
    /// Every finding in the validator's order.
    pub findings: Vec<PlainFinding>,
    pub tracks: Vec<CheckedTrack>,
    /// The findings of no track.
    pub general: Vec<PlainFinding>,
    /// MediaInfo's version, summary, cross-checks, video facts and text.
    pub mediainfo: Option<Value>,
    /// Why there is no MediaInfo (when it was asked for).
    pub mediainfo_note: Option<String>,
}

impl CheckedFile {
    /// The validator's report (what `dubfit validate` prints).
    pub fn report(&self) -> mux::Report {
        mux::Report {
            file: self.file.clone(),
            findings: self.findings.iter().map(|f| f.finding.clone()).collect(),
        }
    }
}

/// The reply of `release_check`.
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseCheck {
    pub files: Vec<CheckedFile>,
    /// Checks across the files (several files only).
    pub season: Vec<PlainFinding>,
    /// No file and no season check has an error.
    pub passes: bool,
}

impl ReleaseCheck {
    /// The text `dubfit validate` prints: each file's report, then the
    /// season lines.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        for f in &self.files {
            s.push_str(&f.report().describe());
        }
        for f in &self.season {
            let f = &f.finding;
            s.push_str(&format!(
                "season [{:?}] {}: {}\n",
                f.severity, f.rule, f.message
            ));
        }
        s
    }
}

fn kind_word(k: mux::mkv::TrackKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{k:?}").to_lowercase())
}

/// MediaInfo of a file: version, summary, the cross-check against the file
/// and its release name, the video facts and the English text.
pub(crate) fn mediainfo_json(
    tools: &tools::Tools,
    file: &Path,
    mkv: Option<&mux::MkvFile>,
) -> ApiResult<Value> {
    if !tools.is_available(tools::ToolId::Mediainfo) {
        return Err(ApiError::NotAvailable {
            what: "MediaInfo".into(),
            until: "MediaInfo is set up in Settings → Tools".into(),
        });
    }
    let fail = |e: mux::MuxError| ApiError::Failed(e.to_string());
    let (info, _) = mux::mediainfo::run_json(tools, file).map_err(fail)?;
    let text = mux::mediainfo::run_text(tools, file).map_err(fail)?;
    let file_name = file
        .file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    let release = mux::ReleaseName::parse_file_name(&file_name).ok();
    let checks = match mkv {
        Some(m) => mux::mediainfo::cross_check(&info, m, release.as_ref()),
        None => mux::identify(tools, file)
            .map(|m| mux::mediainfo::cross_check(&info, &m, release.as_ref()))
            .unwrap_or_default(),
    };
    Ok(json!({
        "version": info.version,
        "summary": mux::mediainfo::summary(&info, &checks),
        "checks": checks.iter().map(|f| json!({
            "severity": f.severity, "rule": f.rule, "text": f.message, "track": f.track,
        })).collect::<Vec<_>>(),
        "video": mux::mediainfo::video_facts(&info),
        "text": text,
    }))
}

/// [`Api::release_check`] with the given tools (the CLI passes its own).
pub fn release_check_with(tools: &tools::Tools, r: &ReleaseCheckReq) -> ApiResult<ReleaseCheck> {
    if r.files.is_empty() {
        return Err(ApiError::Invalid("no file to check".into()));
    }
    let mut files = Vec::new();
    let mut season = Vec::new();
    for path in &r.files {
        if !path.is_file() {
            return Err(ApiError::NotFound(format!(
                "{}: no such file",
                path.display()
            )));
        }
        let m = mux::identify(tools, path)
            .map_err(|e| ApiError::Failed(format!("{}: {e}", path.display())))?;
        let file_name = path
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parsed = mux::ReleaseName::parse_file_name(&file_name);
        let name_error = parsed.as_ref().err().map(|e| e.to_string());
        let rel = parsed.ok().map(|mut x| {
            if let Some(n) = &r.name {
                x.name = n.clone();
            }
            x
        });
        let ctx = mux::RulesContext {
            original_lang: r.original_lang.clone(),
            release: rel.clone(),
            fitted_audio: vec![],
            is_remux: rel.as_ref().is_some_and(|x| x.kind.contains("Remux")),
        };
        let mut rep = mux::validate(&m, &ctx);
        if rel.is_none() {
            rep.findings.push(mux::Finding {
                severity: mux::Severity::Error,
                rule: "pages/33".into(),
                track: None,
                message: "the file name does not parse as a release name".into(),
            });
        }
        let findings: Vec<PlainFinding> = rep.findings.iter().map(PlainFinding::from).collect();
        let tracks = m
            .tracks
            .iter()
            .map(|t| CheckedTrack {
                id: t.id,
                kind: kind_word(t.kind),
                codec: t.codec.clone(),
                lang: t.lang.clone(),
                name: t.name.clone(),
                default: t.default,
                forced: t.forced,
                commentary: t.commentary,
                findings: findings
                    .iter()
                    .filter(|f| f.finding.track == Some(t.id))
                    .cloned()
                    .collect(),
            })
            .collect::<Vec<_>>();
        let general = findings
            .iter()
            .filter(|f| {
                f.finding
                    .track
                    .is_none_or(|id| !m.tracks.iter().any(|t| t.id == id))
            })
            .cloned()
            .collect();
        let (mediainfo, mediainfo_note) = if r.mediainfo {
            match mediainfo_json(tools, path, Some(&m)) {
                Ok(v) => (Some(v), None),
                Err(e) => (None, Some(e.to_string())),
            }
        } else {
            (None, None)
        };
        let count = |s: mux::Severity| rep.findings.iter().filter(|f| f.severity == s).count();
        files.push(CheckedFile {
            file: rep.file.clone(),
            path: path.clone(),
            file_name,
            release_name: rel.as_ref().map(|x| x.release()),
            name_error,
            passes: rep.passes(),
            errors: count(mux::Severity::Error),
            warnings: count(mux::Severity::Warn),
            findings,
            tracks,
            general,
            mediainfo,
            mediainfo_note,
        });
        season.push((m, rel));
    }
    let season: Vec<PlainFinding> = if season.len() > 1 {
        mux::validate_season(&season)
            .iter()
            .map(PlainFinding::from)
            .collect()
    } else {
        vec![]
    };
    let passes = files.iter().all(|f| f.passes)
        && !season
            .iter()
            .any(|f| f.finding.severity == mux::Severity::Error);
    Ok(ReleaseCheck {
        files,
        season,
        passes,
    })
}

impl Api {
    /// The rule check of any MKV files, without a project, with the app's
    /// tools. Read only.
    pub fn release_check(&self, r: &ReleaseCheckReq) -> ApiResult<ReleaseCheck> {
        release_check_with(&self.install_tools(), r)
    }
}
