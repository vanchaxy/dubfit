//! Tool health report: resolved path, detected version, status and version
//! caveats.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Origin, Requirement, Resolution, ToolCommand, ToolId, Tools, Version, VersionProbe};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    /// Works, but a version caveat applies.
    Outdated,
    Missing,
    /// Found, but the version probe failed (cannot start, timed out).
    Broken,
    /// Works only in part: a companion it needs is missing (qaac without
    /// Apple's CoreAudio DLLs).
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaveatLevel {
    Info,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caveat {
    pub level: CaveatLevel,
    pub text: String,
}

impl Caveat {
    fn warn(t: impl Into<String>) -> Self {
        Self {
            level: CaveatLevel::Warning,
            text: t.into(),
        }
    }
    fn info(t: impl Into<String>) -> Self {
        Self {
            level: CaveatLevel::Info,
            text: t.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolHealth {
    pub tool: ToolId,
    pub requirement: Requirement,
    pub path: Option<PathBuf>,
    pub origin: Option<Origin>,
    pub status: ToolStatus,
    pub version: Option<Version>,
    /// First line of the version output.
    pub banner: Option<String>,
    pub pinned_version: Option<String>,
    pub caveats: Vec<Caveat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub tools: Vec<ToolHealth>,
}

impl HealthReport {
    pub fn get(&self, tool: ToolId) -> Option<&ToolHealth> {
        self.tools.iter().find(|t| t.tool == tool)
    }

    /// Required tools that are missing or broken.
    pub fn blocking(&self) -> Vec<ToolId> {
        self.tools
            .iter()
            .filter(|t| {
                t.requirement == Requirement::Required
                    && matches!(t.status, ToolStatus::Missing | ToolStatus::Broken)
            })
            .map(|t| t.tool)
            .collect()
    }
}

impl fmt::Display for HealthReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for t in &self.tools {
            let status = match t.status {
                ToolStatus::Ok => "OK",
                ToolStatus::Outdated => "OUTDATED",
                ToolStatus::Missing => "MISSING",
                ToolStatus::Broken => "BROKEN",
                ToolStatus::Partial => "PARTIAL",
            };
            let origin = match t.origin {
                Some(Origin::Override) => " (override)",
                Some(Origin::Bundled) => " (bundled)",
                None => "",
            };
            let req = match t.requirement {
                Requirement::Required => "",
                Requirement::Optional => " [optional]",
            };
            writeln!(
                f,
                "{:<12} {:<9} {:<10}{origin}{req} {}",
                t.tool.name(),
                status,
                t.version
                    .as_ref()
                    .map_or_else(|| "?".to_string(), |v| v.to_string()),
                t.path
                    .as_ref()
                    .map_or_else(String::new, |p| p.display().to_string()),
            )?;
            for c in &t.caveats {
                let lvl = match c.level {
                    CaveatLevel::Info => "info",
                    CaveatLevel::Warning => "warning",
                };
                writeln!(f, "             - {lvl}: {}", c.text)?;
            }
        }
        Ok(())
    }
}

/// Version-specific caveats. Returns `(caveats, outdated)`.
pub fn version_caveats(tool: ToolId, v: &Version) -> (Vec<Caveat>, bool) {
    let mut c = Vec::new();
    match tool {
        ToolId::Eac3to => {
            if !v.at_least(&[3, 63]) {
                c.push(Caveat::warn(
                    "eac3to below 3.63: AC3 decode banding; do not use for production decode",
                ));
            }
            if !v.at_least(&[4, 3]) {
                c.push(Caveat::warn(
                    "eac3to below 4.03: DTS encoder bugs and no -1509 (2012-byte frames); \
                     DTS patch encodes need 4.03",
                ));
            }
        }
        ToolId::Deew if !v.at_least(&[5]) => {
            c.push(Caveat::warn(
                "deew below 5.x: config format changed and DEE 6.7's per-codec CLIs are not driven; the app passes 5.x flags",
            ));
        }
        ToolId::Dee if !v.at_least(&[6, 7]) => {
            c.push(Caveat::warn(
                "DEE below 6.7: deew 5.x drives only the DEE 6.7 per-codec CLIs",
            ));
        }
        _ => {}
    }
    let outdated = !c.is_empty();
    (c, outdated)
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs a version probe. Some tools (eac3to) drop a log file into their
/// working directory, so the probe runs in a scratch folder under the
/// system temp dir that is removed afterwards.
pub(crate) fn probe_version(
    path: &std::path::Path,
    args: &[&str],
    cancel: Option<&crate::CancelToken>,
) -> Result<String, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let scratch = std::env::temp_dir().join(format!("dubfit-probe-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let mut cmd = ToolCommand::new(path)
        .args(args)
        .current_dir(&scratch)
        .timeout(PROBE_TIMEOUT);
    if let Some(t) = cancel {
        cmd = cmd.cancel_token(t.clone());
    }
    let res = cmd.run();
    let _ = std::fs::remove_dir_all(&scratch);
    let out = res.map_err(|e| e.to_string())?;
    let mut text = out.stdout_lossy();
    text.push('\n');
    text.push_str(&out.stderr_lossy());
    Ok(text)
}

pub(crate) fn report(tools: &Tools) -> HealthReport {
    let results: Vec<ToolHealth> = std::thread::scope(|s| {
        let handles: Vec<_> = ToolId::ALL
            .into_iter()
            .map(|t| s.spawn(move || health_of(tools, t)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("health probe thread"))
            .collect()
    });
    HealthReport { tools: results }
}

pub(crate) fn health_of(tools: &Tools, tool: ToolId) -> ToolHealth {
    let pinned = tools
        .lock()
        .get(tool.package())
        .map(|e| e.version.clone())
        .filter(|v| !v.is_empty());
    let mut h = ToolHealth {
        tool,
        requirement: tool.requirement(),
        path: None,
        origin: None,
        status: ToolStatus::Missing,
        version: None,
        banner: None,
        pinned_version: pinned.clone(),
        caveats: Vec::new(),
    };
    let (path, origin) = match tools.resolve(tool) {
        Resolution::Found { path, origin } => (path, origin),
        Resolution::Missing { reason } => {
            h.caveats.push(match tool.requirement() {
                Requirement::Required => Caveat::warn(format!("required; {reason}")),
                Requirement::Optional => Caveat::info(format!(
                    "optional (only blocks the features that need it); {reason}"
                )),
            });
            if tool == ToolId::Dee {
                h.caveats.push(Caveat::info(
                    "DEE cannot be downloaded (Dolby licence): point Settings > Tools at your DEE 6.7 folder",
                ));
            }
            return h;
        }
    };
    h.path = Some(path.clone());
    h.origin = Some(origin);
    h.status = ToolStatus::Ok;
    if tool == ToolId::Dee
        && !path
            .parent()
            .is_some_and(|d| d.join("dee_dthd_encoder.exe").is_file())
    {
        h.caveats.push(Caveat::warn(
            "dee_dthd_encoder.exe is not in the DEE folder: TrueHD outputs cannot be encoded",
        ));
    }
    match tool.version_probe() {
        VersionProbe::None => {
            // An install's receipt knows the version (whisper, libmpv).
            if origin == Origin::Bundled
                && let Some(r) = path.parent().and_then(crate::download::read_receipt)
            {
                h.version = Version::parse(&r.version).or_else(|| {
                    Some(Version {
                        parts: Vec::new(),
                        text: r.version.clone(),
                    })
                });
            }
            h.caveats.push(Caveat::info(if tool == ToolId::Whisper {
                "version not probed (faster-whisper-xxl needs ~1 min to start)"
            } else {
                "version not probed (no version switch)"
            }));
        }
        VersionProbe::Args(args) => match probe_version(&path, args, None) {
            Ok(text) => {
                if tool == ToolId::Qaac && !text.contains("CoreAudioToolbox") {
                    h.status = ToolStatus::Partial;
                    h.caveats.push(Caveat::warn(
                        "Apple's CoreAudio DLLs are missing: add them from your own Apple install (Add Apple DLLs…)",
                    ));
                }
                h.banner = text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .map(str::to_string);
                h.version = if tool == ToolId::Dee {
                    // The first lines list channel layouts ("1.0, 2.0, …").
                    text.split_once("Engine version")
                        .and_then(|(_, rest)| Version::find_in(rest))
                } else {
                    Version::find_in(&text)
                };
                match &h.version {
                    Some(v) => {
                        let (c, outdated) = version_caveats(tool, v);
                        h.caveats.extend(c);
                        if outdated && h.status == ToolStatus::Ok {
                            h.status = ToolStatus::Outdated;
                        }
                        if let Some(p) = pinned.as_deref().and_then(Version::parse)
                            && &p != v
                        {
                            h.caveats.push(Caveat::info(format!(
                                "version differs from the pinned {p} in tools.lock.toml"
                            )));
                        }
                    }
                    None => h
                        .caveats
                        .push(Caveat::info("could not parse a version from its output")),
                }
            }
            Err(e) => {
                h.status = ToolStatus::Broken;
                h.caveats
                    .push(Caveat::warn(format!("version probe failed: {e}")));
            }
        },
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eac3to_and_deew_caveats() {
        let v = |s| Version::parse(s).unwrap();
        let (c, o) = version_caveats(ToolId::Eac3to, &v("3.61"));
        assert!(o);
        assert_eq!(c.len(), 2);
        assert!(c[0].text.contains("3.63") && c[1].text.contains("4.03"));
        let (c, o) = version_caveats(ToolId::Eac3to, &v("3.63"));
        assert!(o && c.len() == 1);
        let (c, o) = version_caveats(ToolId::Eac3to, &v("4.03"));
        assert!(!o && c.is_empty());
        assert!(version_caveats(ToolId::Deew, &v("4.2")).1);
        assert!(!version_caveats(ToolId::Deew, &v("5.6.1")).1);
        assert!(version_caveats(ToolId::Dee, &v("5.2.1")).1);
        assert!(!version_caveats(ToolId::Dee, &v("6.7.0")).1);
        assert!(!version_caveats(ToolId::Ffmpeg, &v("6.1")).1);
    }

    #[test]
    fn empty_install_reports_everything_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let t = Tools::new(crate::ToolSettings {
            tools_dir: Some(tmp.path().to_path_buf()),
            ..Default::default()
        });
        let r = t.health();
        assert_eq!(r.tools.len(), ToolId::ALL.len());
        assert!(r.tools.iter().all(|h| h.status == ToolStatus::Missing));
        assert!(r.blocking().contains(&ToolId::Ffmpeg));
        assert!(!r.blocking().contains(&ToolId::Whisper));
        assert!(r.to_string().contains("MISSING"));
    }

    #[cfg(unix)]
    fn fake(dir: &std::path::Path, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn qaac_without_coreaudio_is_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let t = Tools::new(crate::ToolSettings {
            tools_dir: Some(tmp.path().to_path_buf()),
            ..Default::default()
        });
        fake(
            &tmp.path().join("qaac"),
            "qaac64",
            "echo 'qaac 3.07'; echo 'CoreAudioToolbox.dll not found' | sed 's/CoreAudioToolbox.dll/the Apple library/' >&2",
        );
        let h = t.tool_health(ToolId::Qaac);
        assert_eq!(h.status, ToolStatus::Partial, "{h:?}");
        assert!(h.caveats.iter().any(|c| c.text.contains("Add Apple DLLs")));
        assert!(!t.health().blocking().contains(&ToolId::Qaac));
        fake(
            &tmp.path().join("qaac"),
            "qaac64",
            "echo 'qaac 3.07, CoreAudioToolbox 7.10.9.0'",
        );
        assert_eq!(t.tool_health(ToolId::Qaac).status, ToolStatus::Ok);
    }

    #[cfg(unix)]
    #[test]
    fn probes_a_fake_tool() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("eac3to");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("eac3to");
        std::fs::write(
            &p,
            "#!/bin/sh\necho 'eac3to v3.61 freeware by madshi.net'\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = Tools::new(crate::ToolSettings {
            tools_dir: Some(tmp.path().to_path_buf()),
            ..Default::default()
        });
        let r = t.health();
        let h = r.get(ToolId::Eac3to).unwrap();
        assert_eq!(h.origin, Some(Origin::Bundled));
        assert_eq!(h.status, ToolStatus::Outdated);
        assert_eq!(h.version, Version::parse("3.61"));
        assert!(h.caveats.iter().any(|c| c.text.contains("pinned 4.03")));
    }
}
