//! App preferences (`desktop.json` beside the user config `config.toml`):
//! the MCP server on/off, Claude's self-approval toggle, the audio output
//! device and the video preview switch. The MCP port and token stay in
//! `config.toml` (`mcp::config`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Let Claude (MCP) approve its own gated requests (off by default).
    pub allow_mcp_approve: bool,
    /// Don't start the MCP server with the app (default: it starts).
    pub mcp_disabled: bool,
    /// Output device name; `None` = the system default.
    pub audio_device: Option<String>,
    /// Hide the video preview in the editor.
    pub video_off: bool,
    /// The video window on top of the page (the older way: web menus that
    /// open over it are hidden). Default: under the page, which shows
    /// through a transparent hole, so menus and dialogs draw above it.
    pub video_on_top: bool,
}

impl Prefs {
    /// `desktop.json` beside `mcp::config::config_path()`, or
    /// `$DUBFIT_GUI_CONFIG`.
    pub fn default_path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("DUBFIT_GUI_CONFIG").filter(|v| !v.is_empty()) {
            return Some(p.into());
        }
        mcp::config::config_path()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("desktop.json")))
    }

    /// The saved prefs; defaults when missing or unreadable.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let s = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("desktop.json");
        assert_eq!(Prefs::load(&path), Prefs::default());
        let p = Prefs {
            allow_mcp_approve: true,
            audio_device: Some("Speakers".into()),
            ..Default::default()
        };
        p.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), p);
        std::fs::write(&path, "{\"video_off\": true, \"unknown\": 1}").unwrap();
        assert!(Prefs::load(&path).video_off);
    }
}
