//! External tool resolution, health checks, approved downloads and the
//! subprocess runner.
//!
//! * Resolution order per tool: the override path from [`ToolSettings`],
//!   then `tools\<package>\<file>` next to the executable (or in
//!   `$DUBFIT_TOOLS_DIR`). **PATH is never searched.**
//! * [`Tools::health`] probes versions and reports the version caveats
//!   (eac3to < 3.63 / < 4.03, deew < 5).
//! * [`Tools::install_package`] fetches a package from the download table
//!   (`tools.lock.toml`) after an approval callback, verifies it, extracts
//!   it, probes the new copy and only then moves it into `tools\<name>\`.
//! * [`ToolCommand`] runs a tool with timeouts, cancellation and line hooks
//!   for progress parsing ([`progress`]).

pub mod apple;
pub mod deew;
pub mod download;
mod error;
pub mod health;
mod id;
pub mod llm;
pub mod lock;
pub mod memory;
pub mod process;
pub mod progress;
pub mod secrets;
mod settings;
mod sha1;
pub mod updates;
mod version;
pub mod whisper;

use std::path::{Path, PathBuf};

pub use error::{DownloadError, LockError, ProcessError, ToolError};
pub use health::{Caveat, CaveatLevel, HealthReport, ToolHealth, ToolStatus};
pub use id::{Requirement, ToolId, VersionProbe};
pub use lock::{ArchiveKind, LockEntry, LockFile, Verify};
pub use process::{
    Arg, CancelToken, OutputLine, OutputStream, ProcessOutput, RunOutcome, RunSink, ToolCommand,
};
pub use settings::{DEV_TOOLS_FILE, ToolSettings};
pub use version::Version;

/// Where a resolved tool came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Override,
    Bundled,
}

/// Result of resolving one tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Found { path: PathBuf, origin: Origin },
    Missing { reason: String },
}

/// The tool resolver. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Tools {
    settings: ToolSettings,
    tools_dir: PathBuf,
    lock: LockFile,
    /// Attached to every command made by [`Tools::command`], so a job's
    /// cancellation reaches every subprocess it starts.
    cancel: Option<CancelToken>,
    /// The pause before an install's one retry after a refusal.
    retry_pause: std::time::Duration,
}

/// Whether process `pid` is running: `Some` where it can be told
/// (Linux `/proc`), `None` elsewhere.
pub fn process_alive(pid: u32) -> Option<bool> {
    let proc_root = Path::new("/proc/self");
    if cfg!(target_os = "linux") && proc_root.exists() {
        return Some(Path::new("/proc").join(pid.to_string()).exists());
    }
    None
}

/// Environment variable that points the default tools folder somewhere
/// else (dev runs and tests: a folder laid out like the bundled
/// `tools\<name>\`).
pub const TOOLS_DIR_ENV: &str = "DUBFIT_TOOLS_DIR";

/// `$DUBFIT_TOOLS_DIR` when set, else `tools\` next to the running
/// executable.
pub fn default_tools_dir() -> PathBuf {
    if let Some(d) = std::env::var_os(TOOLS_DIR_ENV).filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tools")
}

impl Tools {
    /// Uses `settings.tools_dir`, or `tools\` next to the executable, and
    /// the embedded `tools.lock.toml`.
    pub fn new(settings: ToolSettings) -> Self {
        let tools_dir = settings.tools_dir.clone().unwrap_or_else(default_tools_dir);
        Self {
            settings,
            tools_dir,
            lock: LockFile::embedded(),
            cancel: None,
            retry_pause: download::RETRY_PAUSE,
        }
    }

    /// Another pause before an install's one retry after a refusal (tests).
    pub fn with_retry_pause(mut self, d: std::time::Duration) -> Self {
        self.retry_pause = d;
        self
    }

    /// A copy whose commands all carry `token`: cancelling it kills any
    /// running subprocess and makes new ones fail at once.
    pub fn with_cancel(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// The cancel token attached by [`Tools::with_cancel`].
    pub fn cancel_token(&self) -> Option<&CancelToken> {
        self.cancel.as_ref()
    }

    pub fn with_lock(mut self, lock: LockFile) -> Self {
        self.lock = lock;
        self
    }

    pub fn settings(&self) -> &ToolSettings {
        &self.settings
    }

    pub fn tools_dir(&self) -> &Path {
        &self.tools_dir
    }

    pub fn lock(&self) -> &LockFile {
        &self.lock
    }

    /// Resolves `tool`: override first, then the bundled folder. Never PATH.
    pub fn resolve(&self, tool: ToolId) -> Resolution {
        if let Some(ov) = self.settings.overrides.get(&tool) {
            return match find_in_override(tool, ov) {
                Some(path) => Resolution::Found {
                    path,
                    origin: Origin::Override,
                },
                None => Resolution::Missing {
                    reason: format!("override {} does not exist", ov.display()),
                },
            };
        }
        let dir = self.tools_dir.join(tool.package());
        for name in tool.candidate_file_names() {
            let p = dir.join(&name);
            if p.is_file() {
                return Resolution::Found {
                    path: p,
                    origin: Origin::Bundled,
                };
            }
        }
        Resolution::Missing {
            reason: format!(
                "not in {} and no override set",
                dir.join(tool.file_name()).display()
            ),
        }
    }

    /// Path of `tool`, or [`ToolError::Missing`].
    pub fn path(&self, tool: ToolId) -> Result<PathBuf, ToolError> {
        match self.resolve(tool) {
            Resolution::Found { path, .. } => Ok(path),
            Resolution::Missing { reason } => Err(ToolError::Missing { tool, reason }),
        }
    }

    pub fn is_available(&self, tool: ToolId) -> bool {
        matches!(self.resolve(tool), Resolution::Found { .. })
    }

    /// A [`ToolCommand`] for `tool`.
    pub fn command(&self, tool: ToolId) -> Result<ToolCommand, ToolError> {
        let c = ToolCommand::new(self.path(tool)?);
        Ok(match &self.cancel {
            Some(t) => c.cancel_token(t.clone()),
            None => c,
        })
    }

    /// Fails with the first missing tool. Jobs call this before starting.
    pub fn require(&self, tools: &[ToolId]) -> Result<(), ToolError> {
        for &t in tools {
            self.path(t)?;
        }
        Ok(())
    }

    /// Health (path, probed version, caveats) of one tool.
    pub fn tool_health(&self, tool: ToolId) -> ToolHealth {
        health::health_of(self, tool)
    }

    /// Probes every tool and builds the health report.
    pub fn health(&self) -> HealthReport {
        health::report(self)
    }

    /// The tools that live in `package`.
    pub fn package_tools(package: &str) -> Vec<ToolId> {
        ToolId::ALL
            .into_iter()
            .filter(|t| t.package() == package)
            .collect()
    }

    /// Installs `entry` into `tools_dir\<name>\` ([`download::install`]):
    /// the new copy's tools are version-probed before it replaces the old
    /// one, and the package's override paths are protected.
    pub fn install_package(
        &self,
        entry: &LockEntry,
        source: download::Source<'_>,
        approve: &mut dyn FnMut(&download::DownloadRequest<'_>) -> bool,
        progress: &mut dyn FnMut(download::InstallStage, u64, Option<u64>),
    ) -> Result<download::Installed, DownloadError> {
        let tools = Self::package_tools(&entry.name);
        let protected: Vec<PathBuf> = tools
            .iter()
            .filter_map(|t| self.settings.overrides.get(t).cloned())
            .collect();
        let cancel = self.cancel.clone();
        let mut check = |root: &Path| -> Result<Vec<String>, String> {
            let mut warnings = Vec::new();
            for t in &tools {
                let VersionProbe::Args(args) = t.version_probe() else {
                    continue;
                };
                let Some(p) = t
                    .candidate_file_names()
                    .into_iter()
                    .map(|n| root.join(n))
                    .find(|p| p.is_file())
                else {
                    continue;
                };
                // A Windows file without the execute bit can't be started
                // here.
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if std::fs::metadata(&p).is_ok_and(|m| m.permissions().mode() & 0o111 == 0) {
                        warnings.push(format!("{}: not probed on this system", t.name()));
                        continue;
                    }
                }
                let text = health::probe_version(&p, args, cancel.as_ref())
                    .map_err(|e| format!("{}: {e}", t.name()))?;
                if Version::find_in(&text).is_none() {
                    warnings.push(format!("{}: no version in its output", t.name()));
                }
            }
            Ok(warnings)
        };
        download::install(
            entry,
            &self.tools_dir,
            source,
            download::InstallOptions {
                approve,
                progress,
                cancel: self.cancel.as_ref(),
                check: &mut check,
                protected: &protected,
                retry_pause: self.retry_pause,
            },
        )
    }

    /// Downloads Apple's installer named by qaac's table entry and puts the
    /// CoreAudio DLLs from it into `tools_dir\qaac\QTfiles64\`
    /// ([`apple::get_apple_dlls`]). Returns what it wrote (the receipt).
    pub fn get_apple_dlls(
        &self,
        fetcher: &dyn download::Fetcher,
        progress: &mut dyn FnMut(download::InstallStage, u64, Option<u64>),
    ) -> Result<apple::AppleReceipt, DownloadError> {
        let entry = self
            .lock
            .get("qaac")
            .ok_or_else(|| DownloadError::NotDownloadable("qaac".into()))?;
        let installer = entry
            .apple_dlls
            .as_ref()
            .ok_or_else(|| DownloadError::NotDownloadable("Apple's DLLs".into()))?;
        apple::get_apple_dlls(
            installer,
            &self.tools_dir,
            fetcher,
            progress,
            self.cancel.as_ref(),
        )
    }
}

/// An override may name the file itself or a folder holding it (directly or
/// in `bin\`).
fn find_in_override(tool: ToolId, ov: &Path) -> Option<PathBuf> {
    if ov.is_file() {
        return Some(ov.to_path_buf());
    }
    if ov.is_dir() {
        for sub in ["", "bin"] {
            for name in tool.candidate_file_names() {
                let p = ov.join(sub).join(&name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_then_bundled_never_path() {
        let tmp = tempfile::tempdir().unwrap();
        let tools_dir = tmp.path().join("tools");
        std::fs::create_dir_all(tools_dir.join("ffmpeg")).unwrap();
        std::fs::write(tools_dir.join("ffmpeg/ffmpeg.exe"), b"").unwrap();
        let other = tmp.path().join("elsewhere/bin");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("ffprobe.exe"), b"").unwrap();

        let settings = ToolSettings {
            tools_dir: Some(tools_dir.clone()),
            ..Default::default()
        };
        let t = Tools::new(settings.clone());
        assert_eq!(
            t.resolve(ToolId::Ffmpeg),
            Resolution::Found {
                path: tools_dir.join("ffmpeg/ffmpeg.exe"),
                origin: Origin::Bundled
            }
        );
        // ffprobe exists on PATH on dev machines, but PATH is never searched.
        assert!(matches!(
            t.resolve(ToolId::Ffprobe),
            Resolution::Missing { .. }
        ));
        let e = t.require(&[ToolId::Ffmpeg, ToolId::Ffprobe]).unwrap_err();
        assert!(e.to_string().contains("ffprobe"), "{e}");

        // Folder override, found in bin\.
        let t = Tools::new(
            settings
                .clone()
                .with_override(ToolId::Ffprobe, tmp.path().join("elsewhere")),
        );
        assert_eq!(
            t.resolve(ToolId::Ffprobe),
            Resolution::Found {
                path: other.join("ffprobe.exe"),
                origin: Origin::Override
            }
        );
        // A broken override does not fall back to the bundled copy.
        let t = Tools::new(settings.with_override(ToolId::Ffmpeg, "/nonexistent/ffmpeg.exe"));
        assert!(matches!(
            t.resolve(ToolId::Ffmpeg),
            Resolution::Missing { .. }
        ));
    }

    #[test]
    fn with_cancel_reaches_every_command() {
        let sleep = Path::new("/bin/sleep");
        if !sleep.is_file() {
            return;
        }
        let tok = CancelToken::new();
        let t = Tools::new(ToolSettings::default().with_override(ToolId::Ffmpeg, sleep))
            .with_cancel(tok.clone());
        assert!(t.cancel_token().is_some());
        let t2 = tok.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            t2.cancel();
        });
        let t0 = std::time::Instant::now();
        let r = t.command(ToolId::Ffmpeg).unwrap().arg("30").run();
        assert!(matches!(r, Err(ProcessError::Cancelled { .. })), "{r:?}");
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        // Already cancelled: new commands fail at once.
        let r = t.command(ToolId::Ffmpeg).unwrap().arg("30").run();
        assert!(matches!(r, Err(ProcessError::Cancelled { .. })));
        assert_ne!(process_alive(std::process::id()), Some(false));
    }
}
