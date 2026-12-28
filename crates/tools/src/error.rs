use std::path::PathBuf;
use std::time::Duration;

use crate::ToolId;

/// Errors from running a subprocess.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("cannot start {}: {source}", program.display())]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{hint}`{command}` failed ({status}):\n{stderr_tail}")]
    Failed {
        /// A plain sentence on what is missing, with a trailing newline
        /// (deew's refusals), else empty.
        hint: String,
        command: String,
        status: String,
        stderr_tail: String,
    },
    #[error("`{command}` timed out after {after:?}")]
    TimedOut { command: String, after: Duration },
    #[error("`{command}` produced no output for {after:?} and was killed")]
    Idle { command: String, after: Duration },
    #[error("`{command}` was cancelled")]
    Cancelled { command: String },
    #[error("waiting for `{command}`: {source}")]
    Io {
        command: String,
        #[source]
        source: std::io::Error,
    },
}

/// Errors from tool resolution.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    /// The tool is not available. Jobs that need it must not start; the
    /// GUI opens the tool's settings row.
    #[error("required tool `{tool}` is missing: {reason}")]
    Missing { tool: ToolId, reason: String },
    /// The tool's folder could not be set up (deew's companions/config).
    #[error("setting up `{tool}`: {reason}")]
    Setup { tool: ToolId, reason: String },
}

/// Errors from reading `tools.lock.toml`.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("reading {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parsing tools.lock.toml: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("tools.lock.toml: {0}")]
    Invalid(String),
}

/// Errors from the downloader.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("`{0}` cannot be downloaded (user-supplied or no upstream URL)")]
    NotDownloadable(String),
    #[error("`{0}` has no checksum or size in tools.lock.toml; refusing to install it unverified")]
    UnpinnedHash(String),
    #[error("`{name}`: your own copy at {} is inside the install folder; not replacing it", path.display())]
    Protected { name: String, path: PathBuf },
    #[error("download of `{0}` was cancelled")]
    Cancelled(String),
    #[error("the connection was cut: got {got} of {expected} bytes from {url}")]
    Incomplete {
        url: String,
        got: u64,
        expected: u64,
    },
    #[error("size mismatch for `{name}`: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        name: String,
        expected: u64,
        actual: u64,
    },
    #[error("download of `{0}` was not approved")]
    Declined(String),
    #[error("fetching {url}: {message}")]
    Fetch { url: String, message: String },
    /// The server sent a web page instead of the file (a mirror turning
    /// automated clients away for now).
    #[error(
        "{site} refused the download for now (it sent a web page instead of the file) — try again later, or download it in your browser and use Install from a file…"
    )]
    Refused { name: String, site: String },
    #[error("checksum mismatch for `{name}` ({algo}): expected {expected}, got {actual}")]
    HashMismatch {
        name: String,
        algo: &'static str,
        expected: String,
        actual: String,
    },
    #[error("extracting `{name}`: {message}")]
    Extract { name: String, message: String },
    #[error("`{name}`: expected file `{file}` is not in the archive")]
    MissingFile { name: String, file: String },
    #[error("`{name}`: the new copy does not start: {message}")]
    Check { name: String, message: String },
    #[error("I/O on {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl DownloadError {
    /// A short machine word for the outcome (`tools_status`' `last.state`).
    pub fn kind(&self) -> &'static str {
        match self {
            DownloadError::Cancelled(_) => "cancelled",
            DownloadError::HashMismatch { .. } | DownloadError::SizeMismatch { .. } => "mismatch",
            DownloadError::Incomplete { .. } | DownloadError::Fetch { .. } => "network",
            DownloadError::Refused { .. } => "refused",
            _ => "failed",
        }
    }
}
