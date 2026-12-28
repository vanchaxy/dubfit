//! App-wide settings shared by the GUI, the CLI and the MCP server
//! (`<data>/app.json`): the log level, the ad corpus and the MCP session
//! log switches, and the ad classifier's endpoint (never its key).

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// `error`, `warn`, `info` (default), `debug`, `trace`.
    pub log_level: String,
    /// Keep the ad-text corpus (on by default).
    pub ads_corpus: bool,
    /// Record every MCP call per project (on by default).
    pub mcp_session_log: bool,
    /// The in-app LLM ad classifier (off by default). Its API key is never
    /// here: it lives in the OS secret store.
    pub ad_classifier: AdClassifierSettings,
}

/// Settings → Defaults → Ad classifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdClassifierSettings {
    /// `off`, `preset` or `custom`.
    pub mode: String,
    /// Preset id (`openai`, `gemini`, `openrouter`, `anthropic`, `ollama`,
    /// `lmstudio`).
    pub preset: String,
    /// The custom OpenAI-compatible base URL.
    pub base_url: String,
    /// Model name (empty: the preset's default).
    pub model: String,
}

impl Default for AdClassifierSettings {
    fn default() -> Self {
        Self {
            mode: "off".into(),
            preset: "openai".into(),
            base_url: String::new(),
            model: String::new(),
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
            ads_corpus: true,
            mcp_session_log: true,
            ad_classifier: AdClassifierSettings::default(),
        }
    }
}

type Cache = Option<(PathBuf, Option<SystemTime>, AppSettings)>;

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(Mutex::default)
}

impl AppSettings {
    /// `<data>/app.json`.
    pub fn path() -> Option<PathBuf> {
        crate::data_dir().map(|d| d.join("app.json"))
    }

    /// The saved settings (defaults when missing or unreadable); re-read
    /// when the file changed, so another process's change is seen.
    pub fn load() -> Self {
        let Some(p) = Self::path() else {
            return Self::default();
        };
        let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cp, ct, s)) = c.as_ref()
            && *cp == p
            && *ct == mtime
        {
            return s.clone();
        }
        let s: Self = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        *c = Some((p, mtime, s.clone()));
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("no app data folder"))?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(
            &p,
            serde_json::to_string_pretty(self).map_err(std::io::Error::other)?,
        )?;
        let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((p, mtime, self.clone()));
        Ok(())
    }
}
