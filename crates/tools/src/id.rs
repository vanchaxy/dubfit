//! Tool identities and the fixed on-disk layout.

use std::fmt;

use serde::{Deserialize, Serialize};

/// One external executable (or library) the app uses.
///
/// Several tools can share a package folder (`ffmpeg` holds ffmpeg and
/// ffprobe; `mkvtoolnix` holds mkvmerge, mkvextract and mkvpropedit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolId {
    Ffmpeg,
    Ffprobe,
    Eac3to,
    Mkvmerge,
    Mkvextract,
    Mkvpropedit,
    Mediainfo,
    Deew,
    Dee,
    DeeShim,
    Libmpv,
    Qaac,
    Whisper,
    /// SoX 14.4.2: `tempo` (WSOLA) for the speed/tempo split.
    Sox,
    /// truehdd (TrueHD Atmos decoding; deew uses it for Atmos sources).
    Truehdd,
}

/// Whether a missing tool blocks every job or only the features using it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requirement {
    Required,
    Optional,
}

/// How a tool's version is probed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionProbe {
    /// Run the executable with these arguments and parse the output.
    Args(&'static [&'static str]),
    /// No probe (a DLL, or a tool without a version switch).
    None,
}

impl ToolId {
    pub const ALL: [ToolId; 15] = [
        ToolId::Ffmpeg,
        ToolId::Ffprobe,
        ToolId::Eac3to,
        ToolId::Mkvmerge,
        ToolId::Mkvextract,
        ToolId::Mkvpropedit,
        ToolId::Mediainfo,
        ToolId::Deew,
        ToolId::Dee,
        ToolId::DeeShim,
        ToolId::Libmpv,
        ToolId::Qaac,
        ToolId::Whisper,
        ToolId::Sox,
        ToolId::Truehdd,
    ];

    /// Stable name (also the serde name).
    pub fn name(self) -> &'static str {
        match self {
            ToolId::Ffmpeg => "ffmpeg",
            ToolId::Ffprobe => "ffprobe",
            ToolId::Eac3to => "eac3to",
            ToolId::Mkvmerge => "mkvmerge",
            ToolId::Mkvextract => "mkvextract",
            ToolId::Mkvpropedit => "mkvpropedit",
            ToolId::Mediainfo => "mediainfo",
            ToolId::Deew => "deew",
            ToolId::Dee => "dee",
            ToolId::DeeShim => "dee_shim",
            ToolId::Libmpv => "libmpv",
            ToolId::Qaac => "qaac",
            ToolId::Whisper => "whisper",
            ToolId::Sox => "sox",
            ToolId::Truehdd => "truehdd",
        }
    }

    pub fn from_name(name: &str) -> Option<ToolId> {
        ToolId::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Package folder under `tools\` (and the `name` in `tools.lock.toml`).
    pub fn package(self) -> &'static str {
        match self {
            ToolId::Ffmpeg | ToolId::Ffprobe => "ffmpeg",
            ToolId::Eac3to => "eac3to",
            ToolId::Mkvmerge | ToolId::Mkvextract | ToolId::Mkvpropedit => "mkvtoolnix",
            ToolId::Mediainfo => "mediainfo",
            ToolId::Deew => "deew",
            ToolId::Dee => "dee",
            ToolId::DeeShim => "dee_shim",
            ToolId::Libmpv => "mpv",
            ToolId::Qaac => "qaac",
            ToolId::Whisper => "whisper",
            ToolId::Sox => "sox",
            ToolId::Truehdd => "truehdd",
        }
    }

    /// File name inside the package folder (Windows name).
    pub fn file_name(self) -> &'static str {
        match self {
            ToolId::Ffmpeg => "ffmpeg.exe",
            ToolId::Ffprobe => "ffprobe.exe",
            ToolId::Eac3to => "eac3to.exe",
            ToolId::Mkvmerge => "mkvmerge.exe",
            ToolId::Mkvextract => "mkvextract.exe",
            ToolId::Mkvpropedit => "mkvpropedit.exe",
            ToolId::Mediainfo => "MediaInfo.exe",
            ToolId::Deew => "deew.exe",
            // DEE 6.7 has no `dee.exe`: one CLI per codec. The folder is
            // resolved by its DD/DD+ encoder; deew finds the others
            // (`dee_dthd_encoder.exe`, …) in the same folder.
            ToolId::Dee => "dee_ddp_encoder.exe",
            ToolId::DeeShim => "dee_shim.exe",
            ToolId::Libmpv => "libmpv-2.dll",
            ToolId::Qaac => "qaac64.exe",
            ToolId::Whisper => "faster-whisper-xxl.exe",
            ToolId::Sox => "sox.exe",
            ToolId::Truehdd => "truehdd.exe",
        }
    }

    /// File names tried inside a folder. On Windows only the `.exe` name; on
    /// other platforms (tests of the core crates) a native binary without the
    /// suffix comes first.
    pub fn candidate_file_names(self) -> Vec<String> {
        let win = self.file_name();
        let mut out = Vec::new();
        if !cfg!(windows)
            && let Some(stem) = win.strip_suffix(".exe")
        {
            out.push(stem.to_string());
        }
        out.push(win.to_string());
        out
    }

    pub fn requirement(self) -> Requirement {
        match self {
            ToolId::Ffmpeg
            | ToolId::Ffprobe
            | ToolId::Eac3to
            | ToolId::Mkvmerge
            | ToolId::Mkvextract
            | ToolId::Mkvpropedit
            | ToolId::Deew
            | ToolId::Dee => Requirement::Required,
            ToolId::Mediainfo
            | ToolId::DeeShim
            | ToolId::Libmpv
            | ToolId::Qaac
            | ToolId::Whisper
            | ToolId::Sox
            | ToolId::Truehdd => Requirement::Optional,
        }
    }

    pub fn version_probe(self) -> VersionProbe {
        match self {
            ToolId::Ffmpeg | ToolId::Ffprobe => VersionProbe::Args(&["-version"]),
            ToolId::Mkvmerge | ToolId::Mkvextract | ToolId::Mkvpropedit => {
                VersionProbe::Args(&["--version"])
            }
            // eac3to prints its banner ("eac3to v3.61 ...") and usage when
            // run without arguments.
            ToolId::Eac3to => VersionProbe::Args(&[]),
            ToolId::Mediainfo => VersionProbe::Args(&["--Version"]),
            ToolId::Deew | ToolId::DeeShim | ToolId::Truehdd => VersionProbe::Args(&["--version"]),
            // `--help` prints "… Dolby Encoding Engine version 6.7.0+…".
            ToolId::Dee => VersionProbe::Args(&["--help"]),
            // faster-whisper-xxl takes about a minute to print `--version`
            // (it loads its whole runtime first), so it is not probed.
            ToolId::Whisper => VersionProbe::None,
            ToolId::Qaac => VersionProbe::Args(&["--check"]),
            ToolId::Sox => VersionProbe::Args(&["--version"]),
            ToolId::Libmpv => VersionProbe::None,
        }
    }
}

impl fmt::Display for ToolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in ToolId::ALL {
            assert_eq!(ToolId::from_name(t.name()), Some(t));
            let json = toml::Value::try_from(std::collections::BTreeMap::from([(t, 1)]));
            assert!(json.is_ok());
        }
    }

    #[test]
    fn candidates_end_with_windows_name() {
        let c = ToolId::Ffmpeg.candidate_file_names();
        assert_eq!(c.last().unwrap(), "ffmpeg.exe");
        if !cfg!(windows) {
            assert_eq!(c[0], "ffmpeg");
        }
        assert_eq!(ToolId::Libmpv.candidate_file_names(), ["libmpv-2.dll"]);
    }
}
