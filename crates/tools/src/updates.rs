//! The update check: each GitHub package's latest release, against the
//! installed or pinned version. Runs only when the user asks.

use serde::{Deserialize, Serialize};

use crate::download::Fetcher;
use crate::lock::{LockEntry, Verify};
use crate::version::Version;

/// GitHub's REST API.
pub const GITHUB_API: &str = "https://api.github.com";

/// Release notes are cut to this many characters.
pub const NOTES_CHARS: usize = 600;

/// One package's update check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub package: String,
    /// The installed (receipt) version, else the pinned one.
    pub current: String,
    pub latest: Option<String>,
    pub newer: bool,
    pub published: Option<String>,
    pub notes: Option<String>,
    pub url: Option<String>,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// Newer and GitHub publishes the asset's SHA-256.
    pub installable: bool,
    /// Why it could not be checked or installed.
    pub error: Option<String>,
}

impl UpdateInfo {
    /// The table entry for installing this update: the checked asset's
    /// URL, size and SHA-256; the package root is found by its files.
    pub fn entry(&self, base: &LockEntry) -> Option<LockEntry> {
        if !self.installable {
            return None;
        }
        let mut e = base.clone();
        e.version = self.latest.clone()?;
        e.url = self.url.clone()?;
        e.sha256 = self.sha256.clone()?;
        e.sha256_source = Some(format!(
            "GitHub release asset digest ({} {})",
            base.github.as_deref().unwrap_or_default(),
            e.version
        ));
        e.sha1.clear();
        e.verify = Some(Verify::Sha256);
        e.size = self.size;
        e.strip_prefix.clear();
        Some(e)
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

/// `pattern` with `{version}` and `*` matches `name`.
pub fn asset_matches(pattern: &str, version: &str, name: &str) -> bool {
    let p = pattern.replace("{version}", version);
    let parts: Vec<&str> = p.split('*').collect();
    let mut rest = name;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(k) => rest = &rest[k + part.len()..],
                None => return false,
            }
        }
    }
    rest.is_empty()
}

/// Newer by version numbers when both parse (`8.1.2` > `8.1.1`), else by
/// text (date tags such as `20261111` compare as numbers too).
fn is_newer(latest: &str, current: &str) -> bool {
    let num = |s: &str| {
        let s = s.trim_start_matches(['v', 'V']);
        Version::parse(s).or_else(|| s.parse::<u32>().ok().map(|n| Version::new(&[n])))
    };
    match (num(latest), num(current)) {
        (Some(a), Some(b)) => a > b,
        _ => latest != current,
    }
}

/// Checks every entry with a GitHub source. `current` gives the installed
/// version of a package (its receipt), else the pinned one is used.
pub fn check(
    entries: &[LockEntry],
    current: &dyn Fn(&str) -> Option<String>,
    api_base: &str,
    fetcher: &dyn Fetcher,
) -> Vec<UpdateInfo> {
    entries
        .iter()
        .filter_map(|e| Some((e, e.github.as_deref()?, e.asset.as_deref()?)))
        .map(|(e, repo, pattern)| {
            let cur = current(&e.name).unwrap_or_else(|| e.version.clone());
            let mut info = UpdateInfo {
                package: e.name.clone(),
                current: cur.clone(),
                latest: None,
                newer: false,
                published: None,
                notes: None,
                url: None,
                size: None,
                sha256: None,
                installable: false,
                error: None,
            };
            let url = format!(
                "{}/repos/{repo}/releases/latest",
                api_base.trim_end_matches('/')
            );
            let rel: Release = match fetcher
                .fetch_text(&url)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            {
                Ok(r) => r,
                Err(m) => {
                    info.error = Some(format!("could not read the latest release: {m}"));
                    return info;
                }
            };
            let version = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
            info.newer = is_newer(&version, &cur);
            info.latest = Some(version.clone());
            info.published = rel.published_at;
            info.notes = rel.body.map(|b| {
                let b = b.trim();
                match b.char_indices().nth(NOTES_CHARS) {
                    Some((k, _)) => format!("{}…", &b[..k]),
                    None => b.to_string(),
                }
            });
            let Some(a) = rel
                .assets
                .into_iter()
                .find(|a| asset_matches(pattern, &version, &a.name))
            else {
                info.error = Some(format!("no release file matches {pattern}"));
                return info;
            };
            info.url = Some(a.browser_download_url);
            info.size = a.size;
            info.sha256 = a
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_lowercase);
            if info.sha256.is_none() {
                info.error = Some("GitHub publishes no checksum for this file".into());
            }
            info.installable = info.newer && info.sha256.is_some();
            info
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(asset_matches("deew.exe", "5.7.1", "deew.exe"));
        assert!(!asset_matches("deew.exe", "5.7.1", "deew-gui.exe"));
        assert!(asset_matches(
            "dee-shim-{version}-*-windows-x86_64.zip",
            "0.5.0",
            "dee-shim-0.5.0-6a82dad-windows-x86_64.zip"
        ));
        assert!(asset_matches(
            "mpv-dev-x86_64-{version}-git-*.7z",
            "20261111",
            "mpv-dev-x86_64-20261111-git-bcde6b93cc.7z"
        ));
        assert!(!asset_matches(
            "mpv-dev-x86_64-{version}-git-*.7z",
            "20261111",
            "mpv-dev-x86_64-v3-20261111-git-bcde6b93cc.7z"
        ));
        assert!(!asset_matches(
            "truehdd-{version}-x86_64-pc-windows-msvc.zip",
            "0.6.3",
            "truehdd-0.6.3-x86_64-pc-windows-msvc.zip.sha256"
        ));
    }

    #[test]
    fn newer() {
        assert!(is_newer("8.1.2", "8.1.1"));
        assert!(!is_newer("98.0", "98.0"));
        assert!(is_newer("20261201", "20261111"));
        assert!(!is_newer("v3.07", "3.07"));
    }
}
