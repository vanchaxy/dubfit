//! User settings for tool resolution (Settings → Tools).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ToolId;

/// The gitignored dev config at the workspace root ([`ToolSettings::dev`]).
pub const DEV_TOOLS_FILE: &str = "dev-tools.toml";

/// Per-tool override paths and the bundled tools folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolSettings {
    /// Override per tool: an executable file, or a folder that contains it
    /// (directly or in `bin\`). An override that does not exist makes the
    /// tool *missing*; it never falls back silently.
    pub overrides: BTreeMap<ToolId, PathBuf>,
    /// The bundled `tools\` folder. `None` means `tools\` next to the
    /// running executable.
    pub tools_dir: Option<PathBuf>,
}

impl ToolSettings {
    pub fn with_override(mut self, tool: ToolId, path: impl Into<PathBuf>) -> Self {
        self.overrides.insert(tool, path.into());
        self
    }

    /// Overrides for a folder of tools the user already has, each in its
    /// upstream folder layout (`ffmpeg\bin\ffmpeg.exe`,
    /// `mkvtoolnix\mkvmerge.exe`, `eac3to\`, `mediainfo\MediaInfo.exe`,
    /// `qaac\x64\qaac64.exe`, `whisper\faster-whisper-xxl.exe`,
    /// `subtitle-edit\libmpv-2.dll`). Only files that exist are added.
    pub fn video_tools_layout(root: &Path) -> Self {
        let rel: &[(ToolId, &str)] = &[
            (ToolId::Ffmpeg, "ffmpeg/bin/ffmpeg.exe"),
            (ToolId::Ffprobe, "ffmpeg/bin/ffprobe.exe"),
            (ToolId::Eac3to, "eac3to/eac3to.exe"),
            (ToolId::Mkvmerge, "mkvtoolnix/mkvmerge.exe"),
            (ToolId::Mkvextract, "mkvtoolnix/mkvextract.exe"),
            (ToolId::Mkvpropedit, "mkvtoolnix/mkvpropedit.exe"),
            (ToolId::Mediainfo, "mediainfo/MediaInfo.exe"),
            (ToolId::Deew, "deew/deew.exe"),
            (ToolId::Dee, "dee/dee_ddp_encoder.exe"),
            (ToolId::DeeShim, "dee_shim/dee_shim.exe"),
            (ToolId::Truehdd, "truehdd/truehdd.exe"),
            (ToolId::Qaac, "qaac/x64/qaac64.exe"),
            (ToolId::Sox, "sox/sox.exe"),
            (ToolId::Whisper, "whisper/faster-whisper-xxl.exe"),
            (ToolId::Libmpv, "subtitle-edit/libmpv-2.dll"),
        ];
        let mut s = ToolSettings::default();
        for (t, r) in rel {
            let p = root.join(r);
            if p.is_file() {
                s.overrides.insert(*t, p);
            }
        }
        s
    }

    /// Dev / test tool settings for a source checkout at `workspace_root`:
    ///
    /// 1. `$DUBFIT_TOOLS_DIR`: a folder laid out like the bundled
    ///    `tools\<name>\` becomes `tools_dir`;
    /// 2. else `<workspace_root>/dev-tools.toml` (gitignored), in the same
    ///    format as [`ToolSettings::to_toml`]: `tools_dir = "…"` and/or an
    ///    `[overrides]` table. Relative paths are resolved against
    ///    `workspace_root`.
    ///
    /// `None` when neither is set. A malformed `dev-tools.toml` is an error.
    pub fn dev(workspace_root: &Path) -> Result<Option<Self>, String> {
        if let Some(d) = std::env::var_os(crate::TOOLS_DIR_ENV).filter(|d| !d.is_empty()) {
            return Ok(Some(ToolSettings {
                tools_dir: Some(PathBuf::from(d)),
                ..Default::default()
            }));
        }
        let file = workspace_root.join(DEV_TOOLS_FILE);
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let mut s = Self::from_toml(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        let abs = |p: &mut PathBuf| {
            if p.is_relative() {
                *p = workspace_root.join(&*p);
            }
        };
        if let Some(d) = s.tools_dir.as_mut() {
            abs(d);
        }
        s.overrides.values_mut().for_each(abs);
        Ok(Some(s))
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_toml(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_round_trip() {
        let s = ToolSettings::default()
            .with_override(ToolId::Ffmpeg, "/x/ffmpeg.exe")
            .with_override(ToolId::DeeShim, "/y");
        let t = s.to_toml();
        assert!(t.contains("dee_shim"), "{t}");
        assert_eq!(ToolSettings::from_toml(&t).unwrap(), s);
        assert_eq!(
            ToolSettings::from_toml("").unwrap(),
            ToolSettings::default()
        );
    }

    #[test]
    fn dev_tools_file_resolves_relative_paths() {
        if std::env::var_os(crate::TOOLS_DIR_ENV).is_some() {
            return; // the environment wins over the file
        }
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(ToolSettings::dev(tmp.path()).unwrap(), None);
        std::fs::write(
            tmp.path().join(DEV_TOOLS_FILE),
            "tools_dir = \"local/tools\"\n[overrides]\nffmpeg = \"/opt/ff/ffmpeg\"\n",
        )
        .unwrap();
        let s = ToolSettings::dev(tmp.path()).unwrap().unwrap();
        assert_eq!(s.tools_dir, Some(tmp.path().join("local/tools")));
        assert_eq!(
            s.overrides[&ToolId::Ffmpeg],
            PathBuf::from("/opt/ff/ffmpeg")
        );
        std::fs::write(tmp.path().join(DEV_TOOLS_FILE), "tools_dir = 3").unwrap();
        assert!(ToolSettings::dev(tmp.path()).is_err());
    }
}
