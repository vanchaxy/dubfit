//! MediaInfo in the workflow: the base video's facts for naming (cached
//! per file in the project cache), the post-mux run on the written file
//! (title bitrates from the statistics tags, the MediaInfo summary and
//! its cross-check) and the `mediainfo` view.

use std::path::Path;

use anyhow::Result;
use mux::mediainfo::{self as mi, MediaInfo, Retitled, Summary, VideoFacts};
use mux::{Finding, MkvFile, ReleaseName, Severity};
use serde::{Deserialize, Serialize};
use tools::ToolId;

use crate::pipeline::Session;

/// What the mux run adds to its report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AfterMux {
    /// Audio titles rewritten from the statistics tags.
    pub retitled: Vec<Retitled>,
    pub summary: Option<Summary>,
    pub checks: Vec<Finding>,
    /// MediaInfo missing or failing (the mux itself stands).
    pub error: Option<String>,
}

/// "MediaInfo not found" in words (the view and the report).
pub const MISSING: &str = "MediaInfo not found: the cross-check and the MediaInfo text need it. Set it up in Settings → Tools.";

impl Session {
    /// MediaInfo's view of a file, cached by name, size and time.
    pub fn mediainfo_cached(&self, path: &Path) -> Option<MediaInfo> {
        if !self.tools.is_available(ToolId::Mediainfo) {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let stem: String = path
            .file_name()?
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .take(80)
            .collect();
        let key = format!("{stem}-{}-{mtime}.json", meta.len());
        if let Some(p) = self.cache.get("mediainfo", &key)
            && let Ok(raw) = std::fs::read_to_string(&p)
            && let Ok(m) = mi::parse_json(&raw)
        {
            return Some(m);
        }
        let (m, raw) = mi::run_json(&self.tools, path).ok()?;
        if let Ok(p) = self.cache.path("mediainfo", &key) {
            let _ = std::fs::write(p, raw);
        }
        Some(m)
    }

    /// The base video's facts for naming (none without MediaInfo).
    pub fn video_facts_of(&self, path: &Path) -> Option<VideoFacts> {
        self.mediainfo_cached(path)
            .as_ref()
            .and_then(mi::video_facts)
    }

    /// After mkvmerge and the statistics tags: rewrite the audio titles'
    /// bitrates from the tags, then read the file with MediaInfo and
    /// cross-check it. Returns the file as mkvmerge now reads it.
    pub fn after_mux(
        &self,
        out: &Path,
        file: MkvFile,
        release: Option<&ReleaseName>,
    ) -> Result<(MkvFile, AfterMux)> {
        let mut a = AfterMux {
            retitled: mi::retitles(&file),
            ..Default::default()
        };
        let file = if a.retitled.is_empty() {
            file
        } else {
            mi::apply_retitles(&self.tools, out, &a.retitled)?;
            mux::identify(&self.tools, out)?
        };
        if !self.tools.is_available(ToolId::Mediainfo) {
            a.error = Some(MISSING.into());
            return Ok((file, a));
        }
        match mi::run_json(&self.tools, out) {
            Ok((m, _)) => {
                a.checks = mi::cross_check(&m, &file, release);
                a.summary = Some(mi::summary(&m, &a.checks));
            }
            Err(e) => a.error = Some(format!("MediaInfo failed on the muxed file: {e}")),
        }
        Ok((file, a))
    }
}

impl AfterMux {
    /// The findings it adds to the validator's report: the cross-check,
    /// and the retitle line as info.
    pub fn findings(&self) -> Vec<Finding> {
        let mut v = self.checks.clone();
        if let Some(w) = mi::retitle_words(&self.retitled) {
            v.push(Finding {
                severity: Severity::Info,
                rule: "pages/40".into(),
                track: None,
                message: w,
            });
        }
        v
    }
}
