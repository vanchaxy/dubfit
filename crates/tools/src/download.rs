//! One-click, verified tool installs.
//!
//! Order of operations in [`install`]:
//! 1. refuse entries that are user-supplied, have no URL or no verification
//!    (a file the user picked needs neither), and refuse when an override
//!    path lies inside the target folder (the user's own copy is never
//!    replaced);
//! 2. call the approval callback — **nothing touches the network before it
//!    returns `true`**;
//! 3. read the `resolve_page` for the real link when the table has one
//!    (else, or when the page has no such link, the table's URL); download
//!    into a fresh staging folder inside `tools\`, hashing on the fly and
//!    checking the cancel token per chunk; check the byte count against the
//!    server's length and the table's size, then the hash. A web page where
//!    the file should be is a refusal: one retry after a pause, then
//!    [`DownloadError::Refused`];
//! 4. extract into a fresh folder (zip / 7z / RAR, CRC-checked, with
//!    path-traversal checks), find the package root, check the expected
//!    files, delete `remove` files;
//! 5. run the post-extract check (the version probes) on the staging copy;
//! 6. carry `keep` entries over from the old folder, move the result into
//!    `tools\<name>\` and write the receipt.
//!
//! Every failure leaves the previous install as it was and removes the
//! staging folder.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::DownloadError;
use crate::lock::{ArchiveKind, LockEntry, Verify};
use crate::process::CancelToken;
use crate::sha1::Sha1;

/// The receipt written into `tools\<name>\` after an install.
pub const RECEIPT_FILE: &str = "dubfit-install.json";

/// What the approval callback is asked about.
#[derive(Debug, Clone)]
pub struct DownloadRequest<'a> {
    pub entry: &'a LockEntry,
    /// Final folder (`tools\<name>\`).
    pub target_dir: PathBuf,
}

/// Where an install's stage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallStage {
    Downloading,
    Verifying,
    Extracting,
    Checking,
}

impl InstallStage {
    pub fn word(self) -> &'static str {
        match self {
            InstallStage::Downloading => "downloading",
            InstallStage::Verifying => "verifying",
            InstallStage::Extracting => "extracting",
            InstallStage::Checking => "checking",
        }
    }
}

/// Fetches a URL into a writer. [`HttpFetcher`] is the real one.
pub trait Fetcher: Sync {
    /// Streams the body of `url` into `out`, reporting `(bytes, total)`,
    /// and stops with [`DownloadError::Cancelled`] once `cancel` is set.
    /// Returns the bytes written and the length the server announced.
    fn fetch(
        &self,
        url: &str,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        cancel: Option<&CancelToken>,
    ) -> Result<(u64, Option<u64>), DownloadError>;

    /// Like [`Fetcher::fetch`], but every URL on the way (the first and
    /// each redirect) must pass `allow`; returns the final URL too. The
    /// default checks only `url` (test fetchers that don't redirect).
    fn fetch_guarded(
        &self,
        url: &str,
        allow: &dyn Fn(&str) -> bool,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        cancel: Option<&CancelToken>,
    ) -> Result<(u64, Option<u64>, String), DownloadError> {
        if !allow(url) {
            return Err(not_allowed(url));
        }
        let (n, t) = self.fetch(url, out, progress, cancel)?;
        Ok((n, t, url.to_string()))
    }

    /// A small text body (the update check's JSON).
    fn fetch_text(&self, url: &str) -> Result<String, DownloadError> {
        let mut v = Vec::new();
        self.fetch(url, &mut v, &mut |_, _| {}, None)?;
        String::from_utf8(v).map_err(|e| DownloadError::Fetch {
            url: url.into(),
            message: e.to_string(),
        })
    }
}

/// The user agent of every request: the app's own name, never a browser's.
pub fn user_agent() -> String {
    format!("DubFitter/{} (tool installer)", env!("CARGO_PKG_VERSION"))
}

/// HTTP(S) fetcher (ureq, rustls): redirects followed, 30 s to connect,
/// 60 s for the response to start, no limit on the body, the app's own
/// user agent ([`user_agent`]).
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpFetcher;

fn not_allowed(url: &str) -> DownloadError {
    DownloadError::Fetch {
        url: url.to_string(),
        message: "the download went to a host it may not come from; not fetched".into(),
    }
}

/// The redirect hops [`HttpFetcher::fetch_guarded`] follows at most.
const MAX_HOPS: usize = 10;

/// `location` (absolute, or root-relative) against `base`.
fn join_location(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_string();
    }
    let origin_end = base
        .find("://")
        .and_then(|i| base[i + 3..].find('/').map(|j| i + 3 + j))
        .unwrap_or(base.len());
    if location.starts_with('/') {
        format!("{}{location}", &base[..origin_end])
    } else {
        let dir = base
            .rfind('/')
            .filter(|&i| i >= origin_end)
            .unwrap_or(origin_end);
        format!("{}/{location}", &base[..dir])
    }
}

fn agent(max_redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent(user_agent())
        .max_redirects(max_redirects)
        .build()
        .into()
}

impl Fetcher for HttpFetcher {
    fn fetch(
        &self,
        url: &str,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        cancel: Option<&CancelToken>,
    ) -> Result<(u64, Option<u64>), DownloadError> {
        let resp = agent(10)
            .get(url)
            .call()
            .map_err(|e| DownloadError::Fetch {
                url: url.to_string(),
                message: e.to_string(),
            })?;
        stream(resp, url, out, progress, cancel)
    }

    fn fetch_guarded(
        &self,
        url: &str,
        allow: &dyn Fn(&str) -> bool,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>),
        cancel: Option<&CancelToken>,
    ) -> Result<(u64, Option<u64>, String), DownloadError> {
        let a = agent(0);
        let mut cur = url.to_string();
        for _ in 0..=MAX_HOPS {
            if !allow(&cur) {
                return Err(not_allowed(&cur));
            }
            let resp = a.get(&cur).call().map_err(|e| DownloadError::Fetch {
                url: cur.clone(),
                message: e.to_string(),
            })?;
            if resp.status().is_redirection() {
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| DownloadError::Fetch {
                        url: cur.clone(),
                        message: "a redirect without a Location".into(),
                    })?;
                cur = join_location(&cur, loc);
                continue;
            }
            let (n, t) = stream(resp, &cur, out, progress, cancel)?;
            return Ok((n, t, cur));
        }
        Err(DownloadError::Fetch {
            url: url.to_string(),
            message: format!("more than {MAX_HOPS} redirects"),
        })
    }
}

/// Streams a response's body into `out`.
fn stream(
    mut resp: ureq::http::Response<ureq::Body>,
    url: &str,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<(u64, Option<u64>), DownloadError> {
    let ferr = |m: String| DownloadError::Fetch {
        url: url.to_string(),
        message: m,
    };
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok());
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let n = copy_with_progress(&mut reader, out, total, progress, cancel).map_err(|e| match e {
        CopyError::Cancelled => DownloadError::Cancelled(url.to_string()),
        CopyError::Write(e) => ferr(format!("writing: {e}")),
        CopyError::Read { got, err } => match total {
            Some(t) if got < t => DownloadError::Incomplete {
                url: url.to_string(),
                got,
                expected: t,
            },
            _ => ferr(err.to_string()),
        },
    })?;
    Ok((n, total))
}

pub(crate) enum CopyError {
    Cancelled,
    Read { got: u64, err: std::io::Error },
    Write(std::io::Error),
}

pub(crate) fn copy_with_progress(
    r: &mut dyn Read,
    w: &mut dyn Write,
    total: Option<u64>,
    progress: &mut dyn FnMut(u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<u64, CopyError> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut n = 0u64;
    loop {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CopyError::Cancelled);
        }
        let k = match r.read(&mut buf) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(CopyError::Read { got: n, err }),
        };
        if k == 0 {
            break;
        }
        w.write_all(&buf[..k]).map_err(CopyError::Write)?;
        n += k as u64;
        progress(n, total);
    }
    Ok(n)
}

/// A writer that hashes (SHA-256 and SHA-1) what passes through it.
struct HashingWriter<W> {
    inner: W,
    sha256: Sha256,
    sha1: Sha1,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.sha256.update(&buf[..n]);
        self.sha1.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// SHA-256 of a file, lower-case hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// SHA-1 of a file, lower-case hex.
pub fn sha1_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha1::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize_hex())
}

/// What an install recorded in `tools\<name>\dubfit-install.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub package: String,
    pub version: String,
    /// The URL, or `file:` + the file name for a file the user picked.
    pub source: String,
    /// `sha256`, `sha1`, `size`, or `file` (a file the user picked that
    /// matched no pinned checksum: archive CRCs and the probe only).
    pub verified: String,
    pub size: u64,
    pub sha256: String,
    /// Unix seconds.
    pub installed_at: i64,
}

/// The receipt in `dir`, if an install wrote one.
pub fn read_receipt(dir: &Path) -> Option<Receipt> {
    let s = std::fs::read_to_string(dir.join(RECEIPT_FILE)).ok()?;
    serde_json::from_str(&s).ok()
}

/// Result of a successful install.
#[derive(Debug, Clone)]
pub struct Installed {
    pub dir: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub receipt: Receipt,
    /// Non-fatal findings of the check (a version that didn't parse).
    pub warnings: Vec<String>,
}

/// Where the package comes from.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// The entry's URL, through this fetcher.
    Url(&'a dyn Fetcher),
    /// A local archive or executable the user picked.
    File(&'a Path),
}

/// The post-extract check: gets the staging package root, returns
/// warnings, or an error that fails the install.
pub type CheckFn<'a> = &'a mut dyn FnMut(&Path) -> Result<Vec<String>, String>;

/// Callbacks and guards of one install.
pub struct InstallOptions<'a> {
    pub approve: &'a mut dyn FnMut(&DownloadRequest<'_>) -> bool,
    pub progress: &'a mut dyn FnMut(InstallStage, u64, Option<u64>),
    pub cancel: Option<&'a CancelToken>,
    pub check: CheckFn<'a>,
    /// The user's override paths: an install refuses to replace a folder
    /// that holds one of them.
    pub protected: &'a [PathBuf],
    /// The pause before the one retry after a refusal.
    pub retry_pause: Duration,
}

/// The default pause before the one retry after a refusal.
pub const RETRY_PAUSE: Duration = Duration::from_secs(30);

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> DownloadError + '_ {
    move |e| DownloadError::Io {
        path: path.to_owned(),
        source: e,
    }
}

/// Removes a staging folder when dropped.
pub(crate) struct Staging(pub(crate) PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `a` lies inside (or is) `b`, compared on absolute, normalised paths.
fn is_inside(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| -> PathBuf {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        p.components().collect()
    };
    let (a, b) = (norm(a), norm(b));
    if cfg!(windows) {
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let (a, b) = (lower(&a), lower(&b));
        a.strip_prefix(b.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
    } else {
        a.starts_with(&b)
    }
}

/// The archive kind from the file's first bytes (zip, 7z, an executable),
/// else the table's.
fn sniff(path: &Path, fallback: ArchiveKind) -> ArchiveKind {
    let mut head = [0u8; 7];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    if head.starts_with(b"PK\x03\x04") {
        ArchiveKind::Zip
    } else if head.starts_with(&[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C]) {
        ArchiveKind::SevenZ
    } else if head.starts_with(b"Rar!\x1a\x07") {
        ArchiveKind::Rar
    } else if head.starts_with(b"MZ") {
        ArchiveKind::File
    } else {
        fallback
    }
}

/// Downloads (or takes the user's file), verifies and installs one package
/// into `tools_dir/<name>`.
pub fn install(
    entry: &LockEntry,
    tools_dir: &Path,
    source: Source<'_>,
    opts: InstallOptions<'_>,
) -> Result<Installed, DownloadError> {
    let InstallOptions {
        approve,
        progress,
        cancel,
        check,
        protected,
        retry_pause,
    } = opts;
    if entry.archive == ArchiveKind::UserSupplied {
        return Err(DownloadError::NotDownloadable(entry.name.clone()));
    }
    let verify = match source {
        Source::Url(_) => {
            if !entry.is_downloadable() {
                return Err(DownloadError::NotDownloadable(entry.name.clone()));
            }
            Some(
                entry
                    .verification()
                    .ok_or_else(|| DownloadError::UnpinnedHash(entry.name.clone()))?,
            )
        }
        Source::File(_) => None,
    };
    let target_dir = tools_dir.join(&entry.name);
    if let Some(p) = protected.iter().find(|p| is_inside(p, &target_dir)) {
        return Err(DownloadError::Protected {
            name: entry.name.clone(),
            path: p.clone(),
        });
    }
    let req = DownloadRequest {
        entry,
        target_dir: target_dir.clone(),
    };
    if !approve(&req) {
        return Err(DownloadError::Declined(entry.name.clone()));
    }

    std::fs::create_dir_all(tools_dir).map_err(io_err(tools_dir))?;
    let staging = Staging(tools_dir.join(format!(".staging-{}-{}", entry.name, unique_suffix())));
    std::fs::create_dir_all(&staging.0).map_err(io_err(&staging.0))?;

    // 3. Download (or copy the user's file) + hash + verify.
    let fetched = match source {
        Source::Url(fetcher) => {
            let verify = verify.expect("a URL install has a verification");
            let mut refused = false;
            loop {
                let url = resolve_url(entry, fetcher);
                let path = staging.0.join(file_name_of(&url));
                let got = {
                    let mut dl = |n: u64, t: Option<u64>| progress(InstallStage::Downloading, n, t);
                    fetch_to_file(fetcher, &url, &path, &mut dl, cancel)
                };
                let got = got.and_then(|f| {
                    progress(InstallStage::Verifying, f.bytes, Some(f.bytes));
                    check_download(
                        &entry.name,
                        &f,
                        verify,
                        entry.size,
                        &entry.sha256,
                        &entry.sha1,
                    )
                    .map(|_| f)
                });
                match got {
                    Err(DownloadError::Refused { .. }) if !refused => {
                        // At most one retry, after a pause.
                        refused = true;
                        let _ = std::fs::remove_file(&path);
                        tracing::warn!(
                            target: "tools",
                            "{}: {url} sent a web page instead of the file; one retry in {} s",
                            entry.name,
                            retry_pause.as_secs()
                        );
                        wait(retry_pause, cancel, &entry.name)?;
                    }
                    other => break other?,
                }
            }
        }
        Source::File(p) => {
            let path = staging.0.join(file_name_of(&p.to_string_lossy()));
            let mut dl = |n: u64, t: Option<u64>| progress(InstallStage::Downloading, n, t);
            let f = copy_to_file(&entry.name, p, &path, &mut dl, cancel)?;
            progress(InstallStage::Verifying, f.bytes, Some(f.bytes));
            f
        }
    };
    let verified = match verify {
        Some(v) => v.name().to_string(),
        None if entry.is_pinned() && fetched.sha256.eq_ignore_ascii_case(&entry.sha256) => {
            "sha256".to_string()
        }
        None => "file".to_string(),
    };
    let Fetched {
        url: fetched_url,
        path: archive_path,
        bytes,
        sha256: actual,
        ..
    } = fetched;
    let file_name = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err(DownloadError::Cancelled(entry.name.clone()));
    }

    // 4. Extract into a fresh folder and find the package root.
    progress(InstallStage::Extracting, 0, None);
    let extract_dir = staging.0.join("x");
    std::fs::create_dir_all(&extract_dir).map_err(io_err(&extract_dir))?;
    let kind = sniff(&archive_path, entry.archive);
    extract(entry, kind, &archive_path, &extract_dir)?;
    let root = find_root(entry, &extract_dir).ok_or_else(|| DownloadError::MissingFile {
        name: entry.name.clone(),
        file: entry
            .files
            .iter()
            .find(|f| !extract_dir.join(&entry.strip_prefix).join(f).is_file())
            .cloned()
            .unwrap_or_default(),
    })?;
    for f in &entry.remove {
        let p = root.join(f);
        if p.is_file() {
            std::fs::remove_file(&p).map_err(io_err(&p))?;
        }
    }
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err(DownloadError::Cancelled(entry.name.clone()));
    }

    // 5. The version probes, on the staging copy.
    progress(InstallStage::Checking, 0, None);
    let warnings = check(&root).map_err(|message| DownloadError::Check {
        name: entry.name.clone(),
        message,
    })?;

    // 6. Carry over, move into place, receipt.
    for k in &entry.keep {
        let (from, to) = (target_dir.join(k), root.join(k));
        if from.exists() && !to.exists() {
            copy_tree(&from, &to)?;
        }
    }
    let receipt = Receipt {
        package: entry.name.clone(),
        version: entry.version.clone(),
        source: match source {
            Source::Url(_) => fetched_url,
            Source::File(_) => format!("file:{file_name}"),
        },
        verified,
        size: bytes,
        sha256: actual.clone(),
        installed_at: now_secs(),
    };
    let rp = root.join(RECEIPT_FILE);
    std::fs::write(
        &rp,
        serde_json::to_vec_pretty(&receipt).expect("receipt serialises"),
    )
    .map_err(io_err(&rp))?;
    let old = tools_dir.join(format!(".old-{}-{}", entry.name, unique_suffix()));
    if target_dir.exists() {
        std::fs::rename(&target_dir, &old).map_err(io_err(&target_dir))?;
    }
    if let Err(e) = std::fs::rename(&root, &target_dir) {
        if old.exists() {
            let _ = std::fs::rename(&old, &target_dir);
        }
        return Err(io_err(&target_dir)(e));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(Installed {
        dir: target_dir,
        sha256: actual,
        bytes,
        receipt,
        warnings,
    })
}

/// What one download (or copy of the user's file) gave.
#[derive(Debug, Clone)]
pub(crate) struct Fetched {
    /// The URL actually fetched (or the file copied).
    pub(crate) url: String,
    pub(crate) path: PathBuf,
    pub(crate) bytes: u64,
    /// The length the server announced.
    pub(crate) announced: Option<u64>,
    pub(crate) sha256: String,
    pub(crate) sha1: String,
}

/// The last path segment of a URL or path without query or fragment, safe
/// as a file name (else `download.bin`).
fn file_name_of(s: &str) -> String {
    let s = s.split(['?', '#']).next().unwrap_or_default();
    let s = s.rsplit(['/', '\\']).next().unwrap_or_default();
    if s.is_empty() || s.contains(':') || s == ".." || s == "." {
        "download.bin".to_string()
    } else {
        s.to_string()
    }
}

/// Streams `url` into `path`, hashing on the fly.
pub(crate) fn fetch_to_file(
    fetcher: &dyn Fetcher,
    url: &str,
    path: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<Fetched, DownloadError> {
    let f = File::create(path).map_err(io_err(path))?;
    let mut w = HashingWriter {
        inner: BufWriter::new(f),
        sha256: Sha256::new(),
        sha1: Sha1::default(),
    };
    let (bytes, announced) = fetcher.fetch(url, &mut w, progress, cancel)?;
    finish(w, url.to_string(), path, bytes, announced)
}

/// [`fetch_to_file`] where every URL on the way must pass `allow`; the
/// result's `url` is the final one.
pub(crate) fn fetch_to_file_guarded(
    fetcher: &dyn Fetcher,
    url: &str,
    allow: &dyn Fn(&str) -> bool,
    path: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<Fetched, DownloadError> {
    let f = File::create(path).map_err(io_err(path))?;
    let mut w = HashingWriter {
        inner: BufWriter::new(f),
        sha256: Sha256::new(),
        sha1: Sha1::default(),
    };
    let (bytes, announced, last) = fetcher.fetch_guarded(url, allow, &mut w, progress, cancel)?;
    finish(w, last, path, bytes, announced)
}

/// Copies the user's file into `path`, hashing on the fly.
fn copy_to_file(
    name: &str,
    src: &Path,
    path: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<Fetched, DownloadError> {
    let f = File::create(path).map_err(io_err(path))?;
    let mut w = HashingWriter {
        inner: BufWriter::new(f),
        sha256: Sha256::new(),
        sha1: Sha1::default(),
    };
    let mut r = File::open(src).map_err(io_err(src))?;
    let total = r.metadata().ok().map(|m| m.len());
    let n = copy_with_progress(&mut r, &mut w, total, progress, cancel).map_err(|e| match e {
        CopyError::Cancelled => DownloadError::Cancelled(name.to_string()),
        CopyError::Read { err, .. } => io_err(src)(err),
        CopyError::Write(err) => io_err(path)(err),
    })?;
    finish(w, src.display().to_string(), path, n, total)
}

fn finish(
    mut w: HashingWriter<BufWriter<File>>,
    url: String,
    path: &Path,
    bytes: u64,
    announced: Option<u64>,
) -> Result<Fetched, DownloadError> {
    w.flush().map_err(io_err(path))?;
    let HashingWriter {
        inner,
        sha256,
        sha1,
    } = w;
    drop(inner);
    Ok(Fetched {
        url,
        path: path.to_path_buf(),
        bytes,
        announced,
        sha256: hex::encode(sha256.finalize()),
        sha1: sha1.finalize_hex(),
    })
}

/// Checks a download: the byte count against the server's length (short =
/// a cut connection), then the table's size and hash. A web page where the
/// file should be (wrong size or hash, and HTML inside) is a refusal.
pub(crate) fn check_download(
    name: &str,
    f: &Fetched,
    verify: Verify,
    size: Option<u64>,
    sha256: &str,
    sha1: &str,
) -> Result<(), DownloadError> {
    if let Some(t) = f.announced
        && f.bytes < t
    {
        return Err(DownloadError::Incomplete {
            url: f.url.clone(),
            got: f.bytes,
            expected: t,
        });
    }
    let r = if let Some(size) = size
        && size != f.bytes
    {
        Err(DownloadError::SizeMismatch {
            name: name.to_string(),
            expected: size,
            actual: f.bytes,
        })
    } else {
        match verify {
            Verify::Sha256 if !f.sha256.eq_ignore_ascii_case(sha256) => {
                Err(DownloadError::HashMismatch {
                    name: name.to_string(),
                    algo: "SHA-256",
                    expected: sha256.to_string(),
                    actual: f.sha256.clone(),
                })
            }
            Verify::Sha1 if !f.sha1.eq_ignore_ascii_case(sha1) => {
                Err(DownloadError::HashMismatch {
                    name: name.to_string(),
                    algo: "SHA-1",
                    expected: sha1.to_string(),
                    actual: f.sha1.clone(),
                })
            }
            _ => Ok(()),
        }
    };
    match r {
        Err(_) if looks_like_web_page(&f.path) => Err(DownloadError::Refused {
            name: name.to_string(),
            site: site_of(&f.url),
        }),
        r => r,
    }
}

/// The file starts like HTML (no archive or executable does).
fn looks_like_web_page(path: &Path) -> bool {
    let mut head = [0u8; 512];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let text = String::from_utf8_lossy(&head[..n]).to_ascii_lowercase();
    let t = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    t.starts_with('<') || t.contains("<html") || t.contains("<body")
}

/// A URL's host without `www.`, for messages.
fn site_of(url: &str) -> String {
    let rest = url.split_once("://").map(|x| x.1).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit_once('@').map(|x| x.1).unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// Sleeps `d`, waking every 100 ms to see the cancel token.
fn wait(d: Duration, cancel: Option<&CancelToken>, name: &str) -> Result<(), DownloadError> {
    let end = std::time::Instant::now() + d;
    while std::time::Instant::now() < end {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(DownloadError::Cancelled(name.to_string()));
        }
        std::thread::sleep(
            end.saturating_duration_since(std::time::Instant::now())
                .min(Duration::from_millis(100)),
        );
    }
    Ok(())
}

/// The link to download: with a `resolve_page`, the first link on it that
/// matches `resolve_pattern`; else (or when the page can't be read or has
/// no such link) the table's `url`.
pub fn resolve_url(entry: &LockEntry, fetcher: &dyn Fetcher) -> String {
    let (Some(page), Some(pattern)) = (&entry.resolve_page, &entry.resolve_pattern) else {
        return entry.url.clone();
    };
    match fetcher.fetch_text(page) {
        Ok(html) => match find_link(&html, pattern) {
            Some(u) => {
                tracing::info!(target: "tools", "{}: link from {page}: {u}", entry.name);
                u
            }
            None => {
                tracing::warn!(target: "tools", "{}: no link matching {pattern} on {page}; trying {}", entry.name, entry.url);
                entry.url.clone()
            }
        },
        Err(e) => {
            tracing::warn!(target: "tools", "{}: reading {page}: {e}; trying {}", entry.name, entry.url);
            entry.url.clone()
        }
    }
}

/// A character a link token may hold.
fn url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~%=+".contains(c)
}

/// The first link in `html` matching `pattern` (`https://host/path*rest`,
/// `*` = one or more URL characters), written absolute or root-relative
/// (`href="/path…"`, made absolute with the pattern's host). `&amp;` is
/// read as `&`.
pub fn find_link(html: &str, pattern: &str) -> Option<String> {
    let html = html.replace("&amp;", "&");
    let (pre, post) = pattern.split_once('*')?;
    let origin_end = pre
        .find("://")
        .and_then(|i| pre[i + 3..].find('/').map(|j| i + 3 + j))?;
    let (origin, path_pre) = pre.split_at(origin_end);
    let at = |start: usize, lead: &str| -> Option<String> {
        let rest = &html[start + lead.len()..];
        let n = rest.find(|c: char| !url_char(c)).unwrap_or(rest.len());
        (n > 0 && rest[n..].starts_with(post))
            .then(|| format!("{origin}{path_pre}{}{post}", &rest[..n]))
    };
    for (i, _) in html.match_indices(pre) {
        if let Some(u) = at(i, pre) {
            return Some(u);
        }
    }
    for q in ['"', '\''] {
        let lead = format!("{q}{path_pre}");
        for (i, _) in html.match_indices(&lead) {
            if let Some(u) = at(i, &lead) {
                return Some(u);
            }
        }
    }
    None
}

/// The `strip_prefix` folder when it holds every expected file, else the
/// shallowest folder that does.
fn find_root(entry: &LockEntry, extract_dir: &Path) -> Option<PathBuf> {
    let holds_all = |d: &Path| entry.files.iter().all(|f| d.join(f).is_file());
    let pref = extract_dir.join(&entry.strip_prefix);
    if pref.is_dir() && holds_all(&pref) {
        return Some(pref);
    }
    let mut level = vec![extract_dir.to_path_buf()];
    for _ in 0..8 {
        let mut next = Vec::new();
        level.sort();
        for d in &level {
            if holds_all(d) {
                return Some(d.clone());
            }
            if let Ok(rd) = std::fs::read_dir(d) {
                next.extend(
                    rd.filter_map(Result::ok)
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|e| e.path()),
                );
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    None
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), DownloadError> {
    if from.is_file() {
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        std::fs::copy(from, to).map_err(io_err(to))?;
        return Ok(());
    }
    std::fs::create_dir_all(to).map_err(io_err(to))?;
    for e in std::fs::read_dir(from).map_err(io_err(from))? {
        let e = e.map_err(io_err(from))?;
        copy_tree(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

fn extract(
    entry: &LockEntry,
    kind: ArchiveKind,
    archive: &Path,
    dest: &Path,
) -> Result<(), DownloadError> {
    let xerr = |m: String| DownloadError::Extract {
        name: entry.name.clone(),
        message: m,
    };
    match kind {
        ArchiveKind::Zip => {
            let f = File::open(archive).map_err(io_err(archive))?;
            let mut z = zip::ZipArchive::new(f).map_err(|e| xerr(e.to_string()))?;
            // `extract` rejects entries that would escape `dest` and
            // checks each file's CRC-32.
            z.extract(dest).map_err(|e| xerr(e.to_string()))
        }
        ArchiveKind::SevenZ => {
            // The high-level helper checks CRCs and path traversal.
            sevenz_rust2::decompress_file(archive, dest).map_err(|e| xerr(e.to_string()))
        }
        ArchiveKind::Rar => extract_rar(archive, dest).map_err(xerr),
        ArchiveKind::File => {
            let name = entry
                .files
                .first()
                .ok_or_else(|| xerr("archive = \"file\" needs one entry in `files`".into()))?;
            let to = dest.join(name);
            std::fs::copy(archive, &to).map_err(io_err(&to))?;
            Ok(())
        }
        ArchiveKind::UserSupplied => Err(DownloadError::NotDownloadable(entry.name.clone())),
    }
}

/// A name inside an archive that stays inside the destination: relative,
/// no `..`, no drive or root.
fn enclosed(name: &Path) -> bool {
    use std::path::Component;
    !name.as_os_str().is_empty()
        && name
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && !name.to_string_lossy().contains(':')
}

/// RAR 4 / 5 through the UnRAR library (in-process): every file is
/// CRC-checked by it; names that would escape `dest`, encrypted and split
/// entries are refused.
fn extract_rar(archive: &Path, dest: &Path) -> Result<(), String> {
    let mut a = unrar::Archive::new(archive)
        .open_for_processing()
        .map_err(|e| e.to_string())?;
    while let Some(h) = a.read_header().map_err(|e| e.to_string())? {
        let e = h.entry();
        let name = PathBuf::from(e.filename.to_string_lossy().replace('\\', "/"));
        if !enclosed(&name) {
            return Err(format!(
                "unsafe name in the archive: {}",
                e.filename.display()
            ));
        }
        if e.is_encrypted() || e.is_split() {
            return Err(format!("{}: encrypted or split", name.display()));
        }
        let to = dest.join(&name);
        a = if e.is_directory() {
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
            h.skip()
        } else {
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            h.extract_to(&to)
        }
        .map_err(|e| format!("{}: {e}", name.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_comes_before_any_fetch() {
        struct Never;
        impl Fetcher for Never {
            fn fetch(
                &self,
                _: &str,
                _: &mut dyn Write,
                _: &mut dyn FnMut(u64, Option<u64>),
                _: Option<&CancelToken>,
            ) -> Result<(u64, Option<u64>), DownloadError> {
                panic!("fetched before approval");
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut e = LockEntry {
            name: "pkg".into(),
            version: "1.0".into(),
            url: "https://example.invalid/pkg.zip".into(),
            homepage: String::new(),
            sha256: "a".repeat(64),
            sha256_source: None,
            sha1: String::new(),
            sha1_source: None,
            verify: None,
            size: None,
            size_source: None,
            archive: ArchiveKind::Zip,
            strip_prefix: String::new(),
            files: vec!["tool.exe".into()],
            remove: vec![],
            license: String::new(),
            optional: false,
            notes: None,
            keep: vec![],
            github: None,
            asset: None,
            download_page: None,
            instructions: None,
            resolve_page: None,
            resolve_pattern: None,
            apple_dlls: None,
        };
        let run = |e: &LockEntry, asked: &mut bool, ok: bool| {
            install(
                e,
                tmp.path(),
                Source::Url(&Never),
                InstallOptions {
                    approve: &mut |_| {
                        *asked = true;
                        ok
                    },
                    progress: &mut |_, _, _| {},
                    cancel: None,
                    check: &mut |_| Ok(vec![]),
                    protected: &[],
                    retry_pause: Duration::ZERO,
                },
            )
        };
        let mut asked = false;
        let err = run(&e, &mut asked, false).unwrap_err();
        assert!(matches!(err, DownloadError::Declined(_)) && asked);

        // Unverifiable and user-supplied entries are refused before asking.
        let mut asked = false;
        e.sha256.clear();
        let err = run(&e, &mut asked, true).unwrap_err();
        assert!(matches!(err, DownloadError::UnpinnedHash(_)), "{err}");
        e.archive = ArchiveKind::UserSupplied;
        let err = run(&e, &mut asked, true).unwrap_err();
        assert!(matches!(err, DownloadError::NotDownloadable(_)));
        assert!(!asked);
    }

    #[test]
    fn inside_checks_whole_components() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path().join("tools/ffmpeg");
        std::fs::create_dir_all(t.join("bin")).unwrap();
        assert!(is_inside(&t.join("bin/ffmpeg.exe"), &t));
        assert!(is_inside(&t, &t));
        assert!(!is_inside(&tmp.path().join("tools/ffmpeg2/x"), &t));
        assert!(!is_inside(&tmp.path().join("elsewhere"), &t));
    }
}
