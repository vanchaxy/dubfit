//! `tools.lock.toml`: the download table — pinned version, URL,
//! verification and layout per package, plus the update-check source and
//! the manual steps for packages the app can't download.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::LockError;

/// The manifest shipped with the app (compiled in).
pub const EMBEDDED_LOCK: &str = include_str!("../tools.lock.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveKind {
    Zip,
    #[serde(rename = "7z")]
    SevenZ,
    /// RAR 4 or 5 (eac3to).
    Rar,
    /// The download is the executable itself.
    File,
    /// Not downloadable (DEE); the user supplies the folder.
    UserSupplied,
}

/// How a download is verified (besides the archive's own CRCs and the
/// version probe, which every install checks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verify {
    /// SHA-256 taken from upstream.
    Sha256,
    /// SHA-1 taken from upstream (all it publishes).
    Sha1,
    /// The exact byte count (upstream publishes no checksum).
    Size,
}

impl Verify {
    pub fn name(self) -> &'static str {
        match self {
            Verify::Sha256 => "sha256",
            Verify::Sha1 => "sha1",
            Verify::Size => "size",
        }
    }
}

/// One package (a folder under `tools\`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub homepage: String,
    /// Lower-case hex. Empty = not pinned yet (the downloader refuses).
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub sha256_source: Option<String>,
    /// Lower-case hex SHA-1, when upstream publishes only that.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha1: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1_source: Option<String>,
    /// How the download is verified; derived from the hashes when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<Verify>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_source: Option<String>,
    pub archive: ArchiveKind,
    /// Folder inside the archive whose contents become `tools\<name>\`.
    #[serde(default)]
    pub strip_prefix: String,
    /// Files that must exist after extraction.
    #[serde(default)]
    pub files: Vec<String>,
    /// Files deleted after extraction.
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub notes: Option<String>,
    /// Files or folders carried over from the previous install.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    /// `owner/repo` on GitHub (update check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    /// Release asset pattern (`{version}`, `*`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Where the user gets a package the app can't download.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_page: Option<String>,
    /// What the user does with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// A web page that holds the real download link (a mirror whose link
    /// carries a token): fetched first, the link found by
    /// `resolve_pattern`; `url` is the fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_page: Option<String>,
    /// The link on `resolve_page`; `*` = a run of URL characters (letters,
    /// digits, `-._~%=+`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_pattern: Option<String>,
    /// qaac: Apple's installer, from which the CoreAudio DLLs are taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_dlls: Option<AppleInstaller>,
}

/// Apple's iTunes installer (qaac's CoreAudio DLLs come only inside it).
/// Its URL names no version (Apple's "latest" link), so nothing is pinned (a
/// checksum or size is pinned only where the URL names a version): the
/// download is checked by its length, the installer's structure and each
/// DLL's size in the MSI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleInstaller {
    pub url: String,
    /// Every URL on the way (redirects included) must be `https://` on
    /// this host or a subdomain of it.
    pub host: String,
}

impl AppleInstaller {
    /// `url` is `https://` on [`AppleInstaller::host`] or a subdomain (an
    /// `http://` loopback address only when the host is that address:
    /// tests).
    pub fn allows(&self, url: &str) -> bool {
        let Some((scheme, rest)) = url.split_once("://") else {
            return false;
        };
        let auth = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if auth.contains('@') {
            return false;
        }
        let h = auth
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let want = self.host.to_ascii_lowercase();
        let on_host = !want.is_empty()
            && h.strip_suffix(want.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        match scheme {
            "https" => on_host,
            "http" => on_host && (want == "127.0.0.1" || want == "localhost"),
            _ => false,
        }
    }
}

impl LockEntry {
    pub fn is_downloadable(&self) -> bool {
        self.archive != ArchiveKind::UserSupplied && !self.url.is_empty()
    }
    pub fn is_pinned(&self) -> bool {
        is_hex(&self.sha256, 64)
    }

    /// How a download of this entry is verified; `None` = not installable.
    pub fn verification(&self) -> Option<Verify> {
        match self.verify {
            Some(Verify::Sha256) => self.is_pinned().then_some(Verify::Sha256),
            Some(Verify::Sha1) => is_hex(&self.sha1, 40).then_some(Verify::Sha1),
            Some(Verify::Size) => self.size.map(|_| Verify::Size),
            None if self.is_pinned() => Some(Verify::Sha256),
            None if is_hex(&self.sha1, 40) => Some(Verify::Sha1),
            None => None,
        }
    }

    /// Downloadable and verifiable: one click installs it.
    pub fn is_installable(&self) -> bool {
        self.is_downloadable() && self.verification().is_some()
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockFile {
    pub schema: u32,
    #[serde(rename = "tool", default)]
    pub tools: Vec<LockEntry>,
}

impl LockFile {
    pub fn parse(s: &str) -> Result<Self, LockError> {
        let lf: LockFile = toml::from_str(s)?;
        if lf.schema != 1 {
            return Err(LockError::Invalid(format!(
                "unsupported schema {}",
                lf.schema
            )));
        }
        for t in &lf.tools {
            if !t.sha256.is_empty() && !t.is_pinned() {
                return Err(LockError::Invalid(format!(
                    "`{}`: sha256 must be 64 hex digits or empty",
                    t.name
                )));
            }
            if !t.sha1.is_empty() && !is_hex(&t.sha1, 40) {
                return Err(LockError::Invalid(format!(
                    "`{}`: sha1 must be 40 hex digits or empty",
                    t.name
                )));
            }
            if t.verify.is_some() && t.verification().is_none() {
                return Err(LockError::Invalid(format!(
                    "`{}`: verify = \"{}\" needs its value (sha256, sha1 or size)",
                    t.name,
                    t.verify.map(Verify::name).unwrap_or_default()
                )));
            }
            if t.resolve_page.is_some() != t.resolve_pattern.is_some() {
                return Err(LockError::Invalid(format!(
                    "`{}`: resolve_page and resolve_pattern go together",
                    t.name
                )));
            }
            if let Some(p) = &t.resolve_pattern
                && (p.matches('*').count() != 1 || !p.contains("://"))
            {
                return Err(LockError::Invalid(format!(
                    "`{}`: resolve_pattern must be a full link with one `*`",
                    t.name
                )));
            }
            if let Some(a) = &t.apple_dlls
                && !a.allows(&a.url)
            {
                return Err(LockError::Invalid(format!(
                    "`{}`: apple_dlls needs an https:// url on its host",
                    t.name
                )));
            }
            if t.name.is_empty() || t.name.contains(['/', '\\', '.']) {
                return Err(LockError::Invalid(format!("bad package name `{}`", t.name)));
            }
        }
        Ok(lf)
    }

    pub fn embedded() -> Self {
        Self::parse(EMBEDDED_LOCK).expect("embedded tools.lock.toml is valid")
    }

    pub fn load(path: &Path) -> Result<Self, LockError> {
        let s = std::fs::read_to_string(path).map_err(|e| LockError::Io {
            path: path.to_owned(),
            source: e,
        })?;
        Self::parse(&s)
    }

    pub fn get(&self, package: &str) -> Option<&LockEntry> {
        self.tools.iter().find(|t| t.name == package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolId;

    #[test]
    fn embedded_manifest_covers_every_package() {
        let lf = LockFile::embedded();
        for t in ToolId::ALL {
            let e = lf
                .get(t.package())
                .unwrap_or_else(|| panic!("no lock entry for {}", t.package()));
            assert!(
                e.files.iter().any(|f| f == t.file_name()),
                "{}: {} not in files",
                e.name,
                t.file_name()
            );
        }
        for e in &lf.tools {
            if e.is_downloadable() {
                assert!(e.url.starts_with("https://"), "{}", e.url);
            }
            if e.archive == ArchiveKind::UserSupplied {
                assert!(!e.is_downloadable());
            }
        }
        // A hash that isn't upstream's says where it came from.
        for e in &lf.tools {
            if e.is_pinned() {
                assert!(
                    e.sha256_source.is_some(),
                    "{}: sha256 without a source",
                    e.name
                );
            }
        }
        let eac = lf.get("eac3to").unwrap();
        assert!(eac.is_pinned() && eac.archive == ArchiveKind::Rar);
        assert!(
            eac.url.starts_with("https://www.videohelp.com/"),
            "{}",
            eac.url
        );
        assert!(
            eac.resolve_page
                .as_deref()
                .is_some_and(|p| p.starts_with("https://"))
                && eac
                    .resolve_pattern
                    .as_deref()
                    .is_some_and(|p| p.starts_with("https://"))
        );
        // Apple's link names no version: nothing pinned, only its host.
        let apple = lf.get("qaac").unwrap().apple_dlls.as_ref().unwrap();
        assert_eq!(apple.url, "https://www.apple.com/itunes/download/win64");
        assert_eq!(apple.host, "apple.com");
        // A checksum or size is pinned only where the URL names the version.
        for e in &lf.tools {
            if e.verification().is_some() {
                assert!(
                    e.url.contains(&e.version),
                    "{}: pinned, but {} doesn't name {}",
                    e.name,
                    e.url,
                    e.version
                );
            }
        }
        assert!(lf.get("mkvtoolnix").unwrap().is_pinned());
        for e in &lf.tools {
            assert!(!e.homepage.is_empty(), "{}: homepage", e.name);
            assert!(!e.license.is_empty(), "{}: licence", e.name);
            if e.is_installable() {
                assert!(e.url.starts_with("https://"), "{}", e.url);
            } else {
                // Not one click: the user gets a page and what to do.
                assert!(
                    e.download_page
                        .as_deref()
                        .is_some_and(|p| p.starts_with("https://"))
                        && e.instructions.as_deref().is_some_and(|i| !i.is_empty()),
                    "{}: no download page or instructions",
                    e.name
                );
            }
            if e.github.is_some() {
                assert!(e.asset.is_some(), "{}: github without asset", e.name);
            }
        }
        // Every package but DEE is one click.
        let manual: Vec<_> = lf
            .tools
            .iter()
            .filter(|e| !e.is_installable())
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(manual, ["dee"]);
        assert_eq!(lf.get("sox").unwrap().verification(), Some(Verify::Sha1));
        assert_eq!(
            lf.get("whisper").unwrap().verification(),
            Some(Verify::Size)
        );
        assert_eq!(
            lf.get("mediainfo").unwrap().verification(),
            Some(Verify::Size)
        );
        // Every package's tools have a version probe or say why not.
        for t in ToolId::ALL {
            let _ = t.version_probe();
        }
    }

    #[test]
    fn verification_fields_are_checked() {
        let bad = [
            "sha1 = \"abc\"",
            "verify = \"size\"",
            "verify = \"sha1\"",
            "verify = \"sha256\"",
        ];
        for extra in bad {
            let s = format!("schema = 1\n[[tool]]\nname = \"x\"\narchive = \"zip\"\n{extra}\n");
            assert!(
                matches!(LockFile::parse(&s), Err(LockError::Invalid(_))),
                "{extra}"
            );
        }
        let ok = "schema = 1\n[[tool]]\nname = \"x\"\nurl = \"https://h/x.zip\"\narchive = \"zip\"\nverify = \"size\"\nsize = 5\n";
        let lf = LockFile::parse(ok).unwrap();
        assert!(lf.tools[0].is_installable());
        assert_eq!(lf.tools[0].verification(), Some(Verify::Size));
    }

    #[test]
    fn resolve_and_apple_fields_are_checked() {
        let base =
            "schema = 1\n[[tool]]\nname = \"x\"\nurl = \"https://h/x.rar\"\narchive = \"rar\"\n";
        for extra in [
            "resolve_page = \"https://h/p\"",
            "resolve_pattern = \"https://h/x?r=*\"",
            "resolve_page = \"https://h/p\"\nresolve_pattern = \"https://h/x?r=\"",
            "resolve_page = \"https://h/p\"\nresolve_pattern = \"/x?r=*\"",
            "[tool.apple_dlls]\nurl = \"http://a.apple.com/s.exe\"\nhost = \"apple.com\"",
            "[tool.apple_dlls]\nurl = \"https://evil.com/s.exe\"\nhost = \"apple.com\"",
        ] {
            assert!(
                matches!(
                    LockFile::parse(&format!("{base}{extra}\n")),
                    Err(LockError::Invalid(_))
                ),
                "{extra}"
            );
        }
        let ok = format!(
            "{base}resolve_page = \"https://h/p\"\nresolve_pattern = \"https://h/x?r=*\"\n"
        );
        assert!(LockFile::parse(&ok).is_ok());
    }

    #[test]
    fn apple_hosts() {
        let a = AppleInstaller {
            url: String::new(),
            host: "apple.com".into(),
        };
        for ok in [
            "https://www.apple.com/itunes/download/win64",
            "https://secure-appldnld.apple.com/itunes12/x/iTunes64Setup.exe",
            "https://apple.com:443/x",
        ] {
            assert!(a.allows(ok), "{ok}");
        }
        for bad in [
            "http://www.apple.com/x",
            "https://notapple.com/x",
            "https://apple.com.evil.net/x",
            "https://apple.com@evil.net/x",
            "ftp://apple.com/x",
            "https://evil.net/?apple.com",
        ] {
            assert!(!a.allows(bad), "{bad}");
        }
        let t = AppleInstaller {
            url: String::new(),
            host: "127.0.0.1".into(),
        };
        assert!(t.allows("http://127.0.0.1:5000/x"));
    }

    #[test]
    fn rejects_bad_hash() {
        let s = r#"schema = 1
[[tool]]
name = "x"
archive = "zip"
sha256 = "abc"
"#;
        assert!(matches!(LockFile::parse(s), Err(LockError::Invalid(_))));
    }
}
