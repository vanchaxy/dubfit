//! Tool version numbers parsed from `-version`/`--version` banners.

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

/// A dotted version number (`3.61`, `8.1.1`, `98.0`). Compares
/// numerically per component (`4.03` == `4.3` > `3.63`) and displays as
/// written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Version {
    pub parts: Vec<u32>,
    pub text: String,
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Version {
    pub fn new(parts: &[u32]) -> Self {
        let s: Vec<String> = parts.iter().map(u32::to_string).collect();
        Version {
            parts: parts.to_vec(),
            text: s.join("."),
        }
    }

    /// Parses `"3.61"`, `"v98.0"`, `"8.1.1-full_build"` (trailing text is
    /// ignored). Needs at least one dot.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        let end = s
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(s.len());
        let core = s[..end].trim_end_matches('.');
        if !core.contains('.') || !core.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let parts: Option<Vec<u32>> = core.split('.').map(|p| p.parse().ok()).collect();
        parts.map(|parts| Version {
            parts,
            text: core.to_string(),
        })
    }

    /// The first token of `text` that parses as a version (banner lines
    /// such as `ffmpeg version 8.1.1-full_build-www.gyan.dev`,
    /// `mkvmerge v98.0 ('Chonks') 64-bit`, `MediaInfoLib - v26.01`).
    pub fn find_in(text: &str) -> Option<Version> {
        text.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
            .find_map(Version::parse)
    }

    pub fn at_least(&self, parts: &[u32]) -> bool {
        *self >= Version::new(parts)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.parts.len().max(other.parts.len());
        for i in 0..n {
            let a = self.parts.get(i).copied().unwrap_or(0);
            let b = other.parts.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_banners() {
        let v = |s| Version::find_in(s).map(|v| v.to_string());
        assert_eq!(
            v("ffprobe version 8.1.1-full_build-www.gyan.dev Copyright (c) 2007-2026").as_deref(),
            Some("8.1.1")
        );
        assert_eq!(
            v("mkvmerge v98.0 ('Chonks') 64-bit").as_deref(),
            Some("98.0")
        );
        assert_eq!(
            v("eac3to v3.61 freeware by madshi.net, assisted by DG Tools").as_deref(),
            Some("3.61")
        );
        assert_eq!(
            v("MediaInfo Command line, \nMediaInfoLib - v26.01").as_deref(),
            Some("26.01")
        );
        assert_eq!(
            v("ffmpeg version 6.1.1-3ubuntu5 Copyright").as_deref(),
            Some("6.1.1")
        );
        assert_eq!(
            v("ffmpeg version 2026-11-19-git-01ca75d350 Copyright (c) 2007-2026"),
            None
        );
        assert_eq!(v("deew 5.5.3").as_deref(), Some("5.5.3"));
    }

    #[test]
    fn ordering() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("3.61") < v("3.63"));
        assert!(v("4.03") > v("3.63"));
        assert!(v("4.3") == v("4.3.0"));
        assert!(v("3.61").at_least(&[3, 29]));
        assert!(!v("3.61").at_least(&[4, 3]));
    }
}
