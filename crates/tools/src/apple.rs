//! qaac's Apple CoreAudio DLLs into `tools\qaac\QTfiles64\`, where qaac
//! looks for them: taken out of Apple's iTunes installer, downloaded from
//! Apple ([`get_apple_dlls`]), or copied from the user's own Apple install
//! or a `QTfiles64` folder made by qaac's makeportable
//! ([`copy_apple_dlls`]).
//!
//! The installer is never run. `iTunes64Setup.exe` keeps its MSIs in a CAB
//! held as the PE resource `RCDATA` / `CABINET`; the MSI (an OLE compound
//! file) names each file in its `File` table (key → `short|long` name) and
//! keeps the files in a CAB stream named by its `Media` table (`#name` =
//! embedded). The CAB members are the `File` keys.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::download::{
    CopyError, Fetcher, InstallStage, Staging, copy_with_progress, fetch_to_file_guarded,
    unique_suffix,
};
use crate::error::DownloadError;
use crate::lock::AppleInstaller;
use crate::process::CancelToken;

/// The folder qaac (64-bit) loads the DLLs from, inside its own folder.
pub const QTFILES_DIR: &str = "QTfiles64";

/// The DLLs qaac cannot work without.
pub const REQUIRED_DLLS: [&str; 2] = ["CoreAudioToolbox.dll", "CoreFoundation.dll"];

/// makeportable's names carry this prefix (from the MSI's file table).
const MSI_PREFIX: &str = "x64_AppleApplicationSupport_";

/// Where iTunes puts the DLLs on Windows (`%CommonProgramFiles%\Apple\…`).
pub fn default_apple_folder() -> Option<PathBuf> {
    std::env::var_os("CommonProgramFiles").map(|d| {
        PathBuf::from(d)
            .join("Apple")
            .join("Apple Application Support")
    })
}

/// Whether a DLL (by its plain name) is one qaac's CoreAudio needs.
fn wanted(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if !n.ends_with(".dll") {
        return false;
    }
    REQUIRED_DLLS.iter().any(|r| r.eq_ignore_ascii_case(name))
        || [
            "asl.dll",
            "objc.dll",
            "libdispatch.dll",
            "blocksruntime.dll",
        ]
        .contains(&n.as_str())
        || n.starts_with("icu")
        || n.starts_with("libicu")
}

/// Copies the DLLs from `from` into `qaac_dir\QTfiles64\`. Returns the
/// copied names; fails (copying nothing) when a required DLL is missing.
pub fn copy_apple_dlls(from: &Path, qaac_dir: &Path) -> Result<Vec<String>, DownloadError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| DownloadError::Io { path: p, source: e }
    };
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for e in std::fs::read_dir(from).map_err(io(from))? {
        let e = e.map_err(io(from))?;
        if !e.file_type().map_err(io(from))?.is_file() {
            continue;
        }
        let raw = e.file_name().to_string_lossy().into_owned();
        let plain = raw.strip_prefix(MSI_PREFIX).unwrap_or(&raw).to_string();
        if wanted(&plain) {
            found.push((e.path(), plain));
        }
    }
    for r in REQUIRED_DLLS {
        if !found.iter().any(|(_, n)| n.eq_ignore_ascii_case(r)) {
            return Err(DownloadError::MissingFile {
                name: "qaac".into(),
                file: format!("{r} (in {})", from.display()),
            });
        }
    }
    // Build the new folder beside the old one (keeping the old one's other
    // files), then swap: a failure leaves the old folder as it was.
    let dest = qaac_dir.join(QTFILES_DIR);
    let tmp = qaac_dir.join(format!(".{QTFILES_DIR}-{}", unique_suffix()));
    let guard = Staging(tmp.clone());
    std::fs::create_dir_all(&tmp).map_err(io(&tmp))?;
    if dest.is_dir() {
        for e in std::fs::read_dir(&dest).map_err(io(&dest))? {
            let e = e.map_err(io(&dest))?;
            if e.file_type().map_err(io(&dest))?.is_file() {
                let to = tmp.join(e.file_name());
                std::fs::copy(e.path(), &to).map_err(io(&to))?;
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    let mut out = Vec::new();
    for (p, n) in found {
        let to = tmp.join(&n);
        std::fs::copy(&p, &to).map_err(io(&to))?;
        out.push(n);
    }
    let old = qaac_dir.join(format!(".{QTFILES_DIR}-old-{}", unique_suffix()));
    if dest.exists() {
        std::fs::rename(&dest, &old).map_err(io(&dest))?;
    }
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        if old.exists() {
            let _ = std::fs::rename(&old, &dest);
        }
        return Err(io(&dest)(e));
    }
    drop(guard);
    let _ = std::fs::remove_dir_all(&old);
    Ok(out)
}

/// The DLLs are in `qaac_dir\QTfiles64\`.
pub fn has_apple_dlls(qaac_dir: &Path) -> bool {
    REQUIRED_DLLS
        .iter()
        .all(|d| qaac_dir.join(QTFILES_DIR).join(d).is_file())
}

/// What failures in the installer are called.
const INSTALLER: &str = "Apple's installer";

fn xerr(m: impl std::fmt::Display) -> DownloadError {
    DownloadError::Extract {
        name: INSTALLER.into(),
        message: m.to_string(),
    }
}

fn cancelled(cancel: Option<&CancelToken>) -> Result<(), DownloadError> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err(DownloadError::Cancelled("qaac (Apple's DLLs)".into()));
    }
    Ok(())
}

/// What Get Apple DLLs wrote into `QTfiles64\` ([`APPLE_RECEIPT`]): the
/// download is not pinned, so this records what it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleReceipt {
    /// The iTunes version (the MSI's `ProductVersion`), if it has one.
    pub itunes_version: Option<String>,
    /// The URL the installer finally came from (after redirects).
    pub url: String,
    pub size: u64,
    /// Of the download, for information (nothing is compared with it).
    pub sha256: String,
    pub dlls: Vec<String>,
    /// Unix seconds.
    pub installed_at: i64,
}

/// The receipt in `tools\qaac\QTfiles64\`.
pub const APPLE_RECEIPT: &str = "dubfit-apple.json";

/// The receipt Get Apple DLLs left in `qaac_dir\QTfiles64\`, if any.
pub fn read_apple_receipt(qaac_dir: &Path) -> Option<AppleReceipt> {
    let s = std::fs::read_to_string(qaac_dir.join(QTFILES_DIR).join(APPLE_RECEIPT)).ok()?;
    serde_json::from_str(&s).ok()
}

/// Downloads Apple's installer from its unversioned link into a staging
/// folder in `tools_dir` (every URL on the way must pass
/// [`AppleInstaller::allows`]; the byte count must match the announced
/// length), takes the CoreAudio DLLs out of it ([`extract_from_installer`]:
/// the structure must parse, each DLL must match its MSI size and be 64-bit)
/// and puts them into `tools_dir\qaac\QTfiles64\` ([`copy_apple_dlls`]) with
/// [`APPLE_RECEIPT`]. Nothing is pinned (the link names no version). The
/// staging folder (with the 200 MB installer) is removed on every exit
/// path; any failure leaves qaac as it was. Stages: downloading, verifying,
/// extracting.
pub fn get_apple_dlls(
    installer: &AppleInstaller,
    tools_dir: &Path,
    fetcher: &dyn Fetcher,
    progress: &mut dyn FnMut(InstallStage, u64, Option<u64>),
    cancel: Option<&CancelToken>,
) -> Result<AppleReceipt, DownloadError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| DownloadError::Io { path: p, source: e }
    };
    std::fs::create_dir_all(tools_dir).map_err(io(tools_dir))?;
    let staging = Staging(tools_dir.join(format!(".staging-qaac-apple-{}", unique_suffix())));
    std::fs::create_dir_all(&staging.0).map_err(io(&staging.0))?;
    let exe = staging.0.join("iTunes64Setup.exe");
    let mut dl = |n: u64, t: Option<u64>| progress(InstallStage::Downloading, n, t);
    let allow = |u: &str| installer.allows(u);
    let f = fetch_to_file_guarded(fetcher, &installer.url, &allow, &exe, &mut dl, cancel)?;
    progress(InstallStage::Verifying, f.bytes, Some(f.bytes));
    if let Some(t) = f.announced
        && f.bytes != t
    {
        return Err(DownloadError::Incomplete {
            url: f.url.clone(),
            got: f.bytes,
            expected: t,
        });
    }
    cancelled(cancel)?;
    progress(InstallStage::Extracting, 0, None);
    let out = staging.0.join(QTFILES_DIR);
    let (_, version) = extract_from_installer_with_version(&exe, &staging.0, &out, cancel)?;
    cancelled(cancel)?;
    let qaac = tools_dir.join("qaac");
    let dlls = copy_apple_dlls(&out, &qaac)?;
    let receipt = AppleReceipt {
        itunes_version: version,
        url: f.url.clone(),
        size: f.bytes,
        sha256: f.sha256.clone(),
        dlls,
        installed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let rp = qaac.join(QTFILES_DIR).join(APPLE_RECEIPT);
    std::fs::write(
        &rp,
        serde_json::to_vec_pretty(&receipt).expect("receipt serialises"),
    )
    .map_err(io(&rp))?;
    tracing::info!(
        target: "tools",
        "Apple's DLLs from iTunes {} ({}, {} bytes, SHA-256 {}): {}",
        receipt.itunes_version.as_deref().unwrap_or("?"),
        receipt.url,
        receipt.size,
        receipt.sha256,
        receipt.dlls.join(", ")
    );
    Ok(receipt)
}

/// Extract from an installer…: the DLLs out of an Apple installer the user
/// already has (`exe`), the same way [`get_apple_dlls`] does after its
/// download, into `tools_dir\qaac\QTfiles64\` with [`APPLE_RECEIPT`]
/// (`url` = `file:` and the installer's name). Staging under `tools_dir` is
/// removed on every exit path; a failure leaves qaac as it was.
pub fn add_dlls_from_installer(
    exe: &Path,
    tools_dir: &Path,
    cancel: Option<&CancelToken>,
) -> Result<AppleReceipt, DownloadError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| DownloadError::Io { path: p, source: e }
    };
    let size = std::fs::metadata(exe).map_err(io(exe))?.len();
    // Not Apple's installer: refused before anything is made.
    let mut f = File::open(exe).map_err(io(exe))?;
    pe_resource(&mut f, RT_RCDATA, "CABINET")
        .map_err(|m| xerr(format!("not Apple's iTunes installer ({m})")))?;
    drop(f);
    std::fs::create_dir_all(tools_dir).map_err(io(tools_dir))?;
    let staging = Staging(tools_dir.join(format!(".staging-qaac-apple-{}", unique_suffix())));
    std::fs::create_dir_all(&staging.0).map_err(io(&staging.0))?;
    let out = staging.0.join(QTFILES_DIR);
    let (_, version) = extract_from_installer_with_version(exe, &staging.0, &out, cancel)?;
    cancelled(cancel)?;
    let qaac = tools_dir.join("qaac");
    let dlls = copy_apple_dlls(&out, &qaac)?;
    let receipt = AppleReceipt {
        itunes_version: version,
        url: format!(
            "file:{}",
            exe.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        size,
        sha256: crate::download::sha256_file(exe).map_err(io(exe))?,
        dlls,
        installed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let rp = qaac.join(QTFILES_DIR).join(APPLE_RECEIPT);
    std::fs::write(
        &rp,
        serde_json::to_vec_pretty(&receipt).expect("receipt serialises"),
    )
    .map_err(io(&rp))?;
    tracing::info!(
        target: "tools",
        "Apple's DLLs from the installer {} (iTunes {}, {} bytes): {}",
        receipt.url,
        receipt.itunes_version.as_deref().unwrap_or("?"),
        receipt.size,
        receipt.dlls.join(", ")
    );
    Ok(receipt)
}

/// Takes the DLLs qaac needs out of Apple's installer `exe` into `out`,
/// using `work` for the MSI it unpacks. Returns their names.
pub fn extract_from_installer(
    exe: &Path,
    work: &Path,
    out: &Path,
    cancel: Option<&CancelToken>,
) -> Result<Vec<String>, DownloadError> {
    extract_from_installer_with_version(exe, work, out, cancel).map(|x| x.0)
}

/// [`extract_from_installer`] and the MSI's `ProductVersion`.
fn extract_from_installer_with_version(
    exe: &Path,
    work: &Path,
    out: &Path,
    cancel: Option<&CancelToken>,
) -> Result<Found, DownloadError> {
    let mut f = File::open(exe).map_err(xerr)?;
    let (off, len) = pe_resource(&mut f, RT_RCDATA, "CABINET")
        .map_err(|m| xerr(format!("not Apple's iTunes installer ({m})")))?;
    let mut cab = cab::Cabinet::new(Window::new(f, off, len).map_err(xerr)?).map_err(xerr)?;
    let mut msis: Vec<String> = cab
        .folder_entries()
        .flat_map(|fo| fo.file_entries().map(|e| e.name().to_string()))
        .filter(|n| n.to_ascii_lowercase().ends_with(".msi"))
        .collect();
    // Older installers: AppleApplicationSupport64.msi; newer: iTunes64.msi.
    msis.sort_by_key(|n| {
        let l = n.to_ascii_lowercase();
        (
            !l.contains("applicationsupport"),
            !l.contains("itunes"),
            l.clone(),
        )
    });
    std::fs::create_dir_all(work).map_err(xerr)?;
    for m in &msis {
        cancelled(cancel)?;
        let name = Path::new(m)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.contains(':'))
            .unwrap_or_else(|| "package.msi".into());
        let path = work.join(name);
        {
            let mut r = cab.read_file(m).map_err(xerr)?;
            let mut w = File::create(&path).map_err(xerr)?;
            copy_with_progress(&mut r, &mut w, None, &mut |_, _| {}, cancel).map_err(
                |e| match e {
                    CopyError::Cancelled => DownloadError::Cancelled("qaac (Apple's DLLs)".into()),
                    CopyError::Read { err, .. } => xerr(format!("{m}: {err}")),
                    CopyError::Write(err) => xerr(err),
                },
            )?;
        }
        let got = dlls_in_msi(&path, out, cancel);
        let _ = std::fs::remove_file(&path);
        if let Some(found) = got? {
            return Ok(found);
        }
    }
    Err(xerr(format!(
        "none of its packages ({}) holds {}",
        if msis.is_empty() {
            "no MSI".to_string()
        } else {
            msis.join(", ")
        },
        REQUIRED_DLLS.join(" and ")
    )))
}

/// The DLL names taken out and the MSI's `ProductVersion`.
type Found = (Vec<String>, Option<String>);

/// A file of the MSI that qaac needs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MsiFile {
    /// The `File` key: its name in the CAB.
    key: String,
    /// The plain long name (`CoreAudioToolbox.dll`).
    name: String,
    size: u64,
    sequence: i32,
}

/// The wanted files of an MSI's `File` table rows (`File`, `FileName`
/// `short|long`, `FileSize`, `Sequence`), x64 keys first. `None` when a
/// required DLL is not among them.
fn wanted_files(
    rows: impl IntoIterator<Item = (String, String, i32, i32)>,
) -> Option<Vec<MsiFile>> {
    let mut v: Vec<MsiFile> = rows
        .into_iter()
        .filter_map(|(key, file_name, size, sequence)| {
            let long = file_name.rsplit('|').next().unwrap_or(&file_name);
            let plain = long.strip_prefix(MSI_PREFIX).unwrap_or(long).to_string();
            wanted(&plain).then(|| MsiFile {
                key,
                name: plain,
                size: size.max(0) as u64,
                sequence,
            })
        })
        .collect();
    if !REQUIRED_DLLS
        .iter()
        .all(|r| v.iter().any(|f| f.name.eq_ignore_ascii_case(r)))
    {
        return None;
    }
    v.sort_by_key(|f| (!f.key.to_ascii_lowercase().starts_with("x64"), f.sequence));
    Some(v)
}

/// The cabinet of a file: the `Media` row with the smallest `LastSequence`
/// at or above the file's `Sequence`.
fn cabinet_for(media: &[(i32, String)], sequence: i32) -> Option<&str> {
    media
        .iter()
        .filter(|(last, _)| *last >= sequence)
        .min_by_key(|(last, _)| *last)
        .map(|(_, c)| c.as_str())
}

/// Takes the wanted DLLs of the MSI at `path` into `out` and reads its
/// `ProductVersion`; `None` when the MSI doesn't hold them. Each one is
/// checked for its `FileSize` and for being a 64-bit (x64) PE file.
fn dlls_in_msi(
    path: &Path,
    out: &Path,
    cancel: Option<&CancelToken>,
) -> Result<Option<Found>, DownloadError> {
    let mut pkg = msi::open(path).map_err(xerr)?;
    let cols = |pkg: &msi::Package<File>, t: &str, c: &[&str]| {
        pkg.get_table(t)
            .is_some_and(|t| c.iter().all(|c| t.has_column(c)))
    };
    if !cols(&pkg, "File", &["File", "FileName", "FileSize", "Sequence"])
        || !cols(&pkg, "Media", &["LastSequence", "Cabinet"])
    {
        return Ok(None);
    }
    let s = |v: &msi::Value| v.as_str().unwrap_or_default().to_string();
    let rows: Vec<(String, String, i32, i32)> = pkg
        .select_rows(msi::Select::table("File"))
        .map_err(xerr)?
        .map(|r| {
            (
                s(&r["File"]),
                s(&r["FileName"]),
                r["FileSize"].as_int().unwrap_or(-1),
                r["Sequence"].as_int().unwrap_or(0),
            )
        })
        .collect();
    let Some(files) = wanted_files(rows) else {
        return Ok(None);
    };
    let media: Vec<(i32, String)> = pkg
        .select_rows(msi::Select::table("Media"))
        .map_err(xerr)?
        .map(|r| (r["LastSequence"].as_int().unwrap_or(0), s(&r["Cabinet"])))
        .collect();
    std::fs::create_dir_all(out).map_err(xerr)?;
    let mut by_cab: Vec<(String, Vec<&MsiFile>)> = Vec::new();
    for f in &files {
        let c = cabinet_for(&media, f.sequence)
            .ok_or_else(|| xerr(format!("{}: no cabinet in the MSI's Media table", f.name)))?;
        let stream = c
            .strip_prefix('#')
            .ok_or_else(|| xerr(format!("{}: in an external cabinet ({c})", f.name)))?
            .to_string();
        match by_cab.iter_mut().find(|(s, _)| *s == stream) {
            Some((_, v)) => v.push(f),
            None => by_cab.push((stream, vec![f])),
        }
    }
    let mut names: Vec<String> = Vec::new();
    for (stream, want) in by_cab {
        let st = pkg
            .read_stream(&stream)
            .map_err(|e| xerr(format!("stream {stream}: {e}")))?;
        let mut cab = cab::Cabinet::new(st).map_err(|e| xerr(format!("{stream}: {e}")))?;
        for f in want {
            cancelled(cancel)?;
            if names.iter().any(|n| n.eq_ignore_ascii_case(&f.name)) {
                continue;
            }
            let part = out.join(format!("{}.part", f.name));
            let n = {
                let mut r = cab
                    .read_file(&f.key)
                    .map_err(|e| xerr(format!("{} ({}): {e}", f.name, f.key)))?;
                let mut w = File::create(&part).map_err(xerr)?;
                std::io::copy(&mut r, &mut w).map_err(|e| xerr(format!("{}: {e}", f.name)))?
            };
            if n != f.size {
                let _ = std::fs::remove_file(&part);
                return Err(xerr(format!(
                    "{}: {n} bytes, the MSI says {}",
                    f.name, f.size
                )));
            }
            if pe_machine(&part) != Some(MACHINE_AMD64) {
                // Another architecture's copy of the same name.
                let _ = std::fs::remove_file(&part);
                continue;
            }
            std::fs::rename(&part, out.join(&f.name)).map_err(xerr)?;
            names.push(f.name.clone());
        }
    }
    for r in REQUIRED_DLLS {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(r)) {
            return Err(xerr(format!("no 64-bit {r} in {}", path.display())));
        }
    }
    names.sort();
    let version = if cols(&pkg, "Property", &["Property", "Value"]) {
        pkg.select_rows(msi::Select::table("Property"))
            .map_err(xerr)?
            .find(|r| r["Property"].as_str() == Some("ProductVersion"))
            .and_then(|r| r["Value"].as_str().map(str::to_string))
    } else {
        None
    };
    Ok(Some((names, version)))
}

const RT_RCDATA: u32 = 10;
const MACHINE_AMD64: u16 = 0x8664;

/// Why a file is not a PE file with the wanted resource. The messages end up
/// inside "not Apple's iTunes installer (...)".
#[derive(Debug, thiserror::Error)]
enum PeError {
    #[error("reading at {off}: {source}")]
    Read { off: u64, source: std::io::Error },
    #[error("no MZ header")]
    NoMz,
    #[error("no PE header")]
    NoPe,
    #[error("unknown optional header {0:#x}")]
    OptionalHeader(u16),
    #[error("no resource directory")]
    NoResourceDir,
    #[error("no resources")]
    NoResources,
    #[error("address {0:#x} is in no section")]
    NoSection(u32),
    #[error("a resource directory entry is not a directory")]
    NotDirectory,
    #[error("no RCDATA resources")]
    NoType,
    #[error("no {0} resource")]
    NoName(String),
    #[error("an empty resource")]
    Empty,
    #[error("a resource nested too deep")]
    TooDeep,
}

fn read_at(f: &mut File, off: u64, buf: &mut [u8]) -> Result<(), PeError> {
    f.seek(SeekFrom::Start(off))
        .and_then(|_| f.read_exact(buf))
        .map_err(|source| PeError::Read { off, source })
}

fn u16_at(f: &mut File, off: u64) -> Result<u16, PeError> {
    let mut b = [0u8; 2];
    read_at(f, off, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn u32_at(f: &mut File, off: u64) -> Result<u32, PeError> {
    let mut b = [0u8; 4];
    read_at(f, off, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

/// The PE header offset and the machine of a PE file.
fn pe_header(f: &mut File) -> Result<(u64, u16), PeError> {
    if u16_at(f, 0)? != u16::from_le_bytes(*b"MZ") {
        return Err(PeError::NoMz);
    }
    let pe = u64::from(u32_at(f, 0x3c)?);
    if u32_at(f, pe)? != u32::from_le_bytes(*b"PE\0\0") {
        return Err(PeError::NoPe);
    }
    Ok((pe, u16_at(f, pe + 4)?))
}

fn pe_machine(path: &Path) -> Option<u16> {
    let mut f = File::open(path).ok()?;
    pe_header(&mut f).ok().map(|(_, m)| m)
}

/// The file offset and size of resource `type_id` / `name` (its first
/// language) in a PE file.
fn pe_resource(f: &mut File, type_id: u32, name: &str) -> Result<(u64, u64), PeError> {
    let (pe, _) = pe_header(f)?;
    let sections = u64::from(u16_at(f, pe + 6)?);
    let opt_size = u64::from(u16_at(f, pe + 20)?);
    let opt = pe + 24;
    let (dirs, count_at) = match u16_at(f, opt)? {
        0x10b => (opt + 96, opt + 92),
        0x20b => (opt + 112, opt + 108),
        m => return Err(PeError::OptionalHeader(m)),
    };
    if u32_at(f, count_at)? < 3 {
        return Err(PeError::NoResourceDir);
    }
    let res_rva = u32_at(f, dirs + 16)?;
    if res_rva == 0 {
        return Err(PeError::NoResources);
    }
    let mut secs = Vec::new();
    for i in 0..sections.min(96) {
        let s = opt + opt_size + 40 * i;
        let vsize = u32_at(f, s + 8)?;
        let va = u32_at(f, s + 12)?;
        let raw_size = u32_at(f, s + 16)?;
        let raw = u32_at(f, s + 20)?;
        secs.push((va, vsize.max(raw_size), raw));
    }
    let to_off = |rva: u32| -> Result<u64, PeError> {
        secs.iter()
            .find(|(va, size, _)| rva >= *va && rva - va < *size)
            .map(|(va, _, raw)| u64::from(rva - va) + u64::from(*raw))
            .ok_or(PeError::NoSection(rva))
    };
    let root = to_off(res_rva)?;
    // Entries of a resource directory: (id or name, data or subdirectory).
    let entries = |f: &mut File, dir: u64| -> Result<Vec<(u32, u32)>, PeError> {
        let named = u64::from(u16_at(f, dir + 12)?);
        let ids = u64::from(u16_at(f, dir + 14)?);
        (0..(named + ids).min(4096))
            .map(|i| Ok((u32_at(f, dir + 16 + 8 * i)?, u32_at(f, dir + 20 + 8 * i)?)))
            .collect()
    };
    let sub = |e: u32| -> Result<u64, PeError> {
        (e & 0x8000_0000 != 0)
            .then(|| root + u64::from(e & 0x7fff_ffff))
            .ok_or(PeError::NotDirectory)
    };
    let types = entries(f, root)?;
    let (_, t) = types
        .iter()
        .find(|(id, _)| *id == type_id)
        .ok_or(PeError::NoType)?;
    let names = entries(f, sub(*t)?)?;
    let mut found = None;
    for (n, e) in names {
        if n & 0x8000_0000 == 0 {
            continue;
        }
        let at = root + u64::from(n & 0x7fff_ffff);
        let len = usize::from(u16_at(f, at)?).min(256);
        let mut b = vec![0u8; len * 2];
        read_at(f, at + 2, &mut b)?;
        let units: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        if String::from_utf16_lossy(&units).eq_ignore_ascii_case(name) {
            found = Some(e);
            break;
        }
    }
    let e = found.ok_or_else(|| PeError::NoName(name.to_string()))?;
    let langs = entries(f, sub(e)?)?;
    let (_, data) = langs.first().ok_or(PeError::Empty)?;
    if data & 0x8000_0000 != 0 {
        return Err(PeError::TooDeep);
    }
    let d = root + u64::from(*data);
    let rva = u32_at(f, d)?;
    let size = u32_at(f, d + 4)?;
    Ok((to_off(rva)?, u64::from(size)))
}

/// A window `[start, start + len)` of a file, read and sought like a file.
struct Window {
    f: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl Window {
    fn new(mut f: File, start: u64, len: u64) -> std::io::Result<Window> {
        let size = f.metadata()?.len();
        if start.checked_add(len).is_none_or(|e| e > size) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the resource runs past the end of the file",
            ));
        }
        f.seek(SeekFrom::Start(start))?;
        Ok(Window {
            f,
            start,
            len,
            pos: 0,
        })
    }
}

impl Read for Window {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        let n = (buf.len() as u64).min(left) as usize;
        if n == 0 {
            return Ok(0);
        }
        let k = self.f.read(&mut buf[..n])?;
        self.pos += k as u64;
        Ok(k)
    }
}

impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let p = match to {
            SeekFrom::Start(x) => Some(x),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
        }
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start")
        })?;
        self.f.seek(SeekFrom::Start(self.start + p))?;
        self.pos = p;
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_the_apple_dlls_into_qtfiles64() {
        let tmp = tempfile::tempdir().unwrap();
        let apple = tmp.path().join("Apple Application Support");
        std::fs::create_dir_all(&apple).unwrap();
        for f in [
            "CoreAudioToolbox.dll",
            "CoreFoundation.dll",
            "ASL.dll",
            "icudt62.dll",
            "libicuuc.dll",
            "objc.dll",
            "WebKit.dll",
            "readme.txt",
        ] {
            std::fs::write(apple.join(f), f).unwrap();
        }
        let qaac = tmp.path().join("tools/qaac");
        std::fs::create_dir_all(&qaac).unwrap();
        assert!(!has_apple_dlls(&qaac));
        let got = copy_apple_dlls(&apple, &qaac).unwrap();
        assert_eq!(
            got,
            [
                "ASL.dll",
                "CoreAudioToolbox.dll",
                "CoreFoundation.dll",
                "icudt62.dll",
                "libicuuc.dll",
                "objc.dll"
            ]
        );
        assert!(has_apple_dlls(&qaac));
        assert!(!qaac.join("QTfiles64/WebKit.dll").exists());

        // makeportable's MSI names lose their prefix.
        let mp = tmp.path().join("mp");
        std::fs::create_dir_all(&mp).unwrap();
        for f in REQUIRED_DLLS {
            std::fs::write(mp.join(format!("{MSI_PREFIX}{f}")), f).unwrap();
        }
        let q2 = tmp.path().join("q2");
        assert_eq!(copy_apple_dlls(&mp, &q2).unwrap().len(), 2);
        assert!(has_apple_dlls(&q2));

        // A folder without CoreAudioToolbox copies nothing.
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(empty.join("CoreFoundation.dll"), b"x").unwrap();
        let q3 = tmp.path().join("q3");
        let e = copy_apple_dlls(&empty, &q3).unwrap_err();
        assert!(e.to_string().contains("CoreAudioToolbox"), "{e}");
        assert!(!q3.join(QTFILES_DIR).exists());
    }

    // ---------------------------------------------- a small Apple installer

    use std::io::{Cursor, Write};

    /// A PE file's first bytes with this machine, then `tag`.
    fn dll(machine: u16, tag: &str) -> Vec<u8> {
        let mut v = vec![0u8; 0x40];
        v[..2].copy_from_slice(b"MZ");
        v[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        v.extend_from_slice(b"PE\0\0");
        v.extend_from_slice(&machine.to_le_bytes());
        v.extend_from_slice(&[0u8; 18]);
        v.extend_from_slice(tag.as_bytes());
        v
    }

    fn cab_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut b = cab::CabinetBuilder::new();
        {
            let fo = b.add_folder(cab::CompressionType::MsZip);
            for (k, _) in files {
                fo.add_file(*k);
            }
        }
        let mut w = b.build(Cursor::new(Vec::new())).unwrap();
        let mut i = 0;
        while let Some(mut fw) = w.next_file().unwrap() {
            fw.write_all(&files[i].1).unwrap();
            i += 1;
        }
        w.finish().unwrap().into_inner()
    }

    /// An MSI like Apple's: `File` rows `(key, short|long, size, seq)`,
    /// one `Media` row naming the embedded `#<cab>` stream.
    fn msi_of(rows: &[(&str, &str, &[u8], i32)], cab_name: &str, cab: &[u8]) -> Vec<u8> {
        use msi::{Column, Insert, Value};
        let mut p =
            msi::Package::create(msi::PackageType::Installer, Cursor::new(Vec::new())).unwrap();
        p.create_table(
            "File",
            vec![
                Column::build("File").primary_key().id_string(72),
                Column::build("FileName").text_string(255),
                Column::build("FileSize").int32(),
                Column::build("Sequence").int32(),
            ],
        )
        .unwrap();
        p.create_table(
            "Media",
            vec![
                Column::build("DiskId").primary_key().int16(),
                Column::build("LastSequence").int32(),
                Column::build("Cabinet").nullable().string(255),
            ],
        )
        .unwrap();
        let mut q = Insert::into("File");
        for (k, n, d, seq) in rows {
            q = q.row(vec![
                Value::from(*k),
                Value::from(*n),
                Value::from(d.len() as i32),
                Value::from(*seq),
            ]);
        }
        p.insert_rows(q).unwrap();
        p.insert_rows(Insert::into("Media").row(vec![
            Value::from(1i16),
            Value::from(1000),
            Value::from(format!("#{cab_name}")),
        ]))
        .unwrap();
        p.create_table(
            "Property",
            vec![
                Column::build("Property").primary_key().id_string(72),
                Column::build("Value").text_string(0),
            ],
        )
        .unwrap();
        p.insert_rows(Insert::into("Property").row(vec![
            Value::from("ProductVersion"),
            Value::from("12.13.99.1"),
        ]))
        .unwrap();
        p.write_stream(cab_name).unwrap().write_all(cab).unwrap();
        p.into_inner().unwrap().into_inner()
    }

    /// A 64-bit PE file whose resources hold `RCDATA` / `CABINET` = `cab`.
    fn installer_of(cab: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; 0x200];
        v[..2].copy_from_slice(b"MZ");
        v[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        v[0x40..0x44].copy_from_slice(b"PE\0\0");
        let w16 =
            |v: &mut Vec<u8>, at: usize, x: u16| v[at..at + 2].copy_from_slice(&x.to_le_bytes());
        let w32 =
            |v: &mut Vec<u8>, at: usize, x: u32| v[at..at + 4].copy_from_slice(&x.to_le_bytes());
        w16(&mut v, 0x44, MACHINE_AMD64);
        w16(&mut v, 0x46, 1); // one section
        w16(&mut v, 0x54, 240); // optional header size
        let opt = 0x58;
        w16(&mut v, opt, 0x20b);
        w32(&mut v, opt + 108, 16);
        let res_len = 0x100 + cab.len() as u32;
        w32(&mut v, opt + 112 + 16, 0x1000);
        w32(&mut v, opt + 112 + 20, res_len);
        let sec = opt + 240;
        v[sec..sec + 5].copy_from_slice(b".rsrc");
        w32(&mut v, sec + 8, res_len);
        w32(&mut v, sec + 12, 0x1000);
        w32(&mut v, sec + 16, res_len);
        w32(&mut v, sec + 20, 0x200);
        // The resource tree: type 10 → "CABINET" → language 1033 → data.
        let mut r = vec![0u8; 0x100];
        let w16r =
            |r: &mut Vec<u8>, at: usize, x: u16| r[at..at + 2].copy_from_slice(&x.to_le_bytes());
        let w32r =
            |r: &mut Vec<u8>, at: usize, x: u32| r[at..at + 4].copy_from_slice(&x.to_le_bytes());
        // A decoy type (icons) first.
        w16r(&mut r, 14, 2);
        w32r(&mut r, 16, 3);
        w32r(&mut r, 20, 0x8000_0000 | 0x30);
        w32r(&mut r, 24, RT_RCDATA);
        w32r(&mut r, 28, 0x8000_0000 | 0x30);
        // RCDATA: a decoy name, then CABINET.
        w16r(&mut r, 0x30 + 12, 2);
        w32r(&mut r, 0x30 + 16, 0x8000_0000 | 0xb0);
        w32r(&mut r, 0x30 + 20, 0x8000_0000 | 0x60);
        w32r(&mut r, 0x30 + 24, 0x8000_0000 | 0x90);
        w32r(&mut r, 0x30 + 28, 0x8000_0000 | 0x60);
        w16r(&mut r, 0x60 + 14, 1);
        w32r(&mut r, 0x60 + 16, 1033);
        w32r(&mut r, 0x60 + 20, 0x78);
        w32r(&mut r, 0x78, 0x1000 + 0x100);
        w32r(&mut r, 0x78 + 4, cab.len() as u32);
        for (at, name) in [(0x90usize, "CABINET"), (0xb0, "PRODUCT")] {
            w16r(&mut r, at, name.len() as u16);
            for (i, u) in name.encode_utf16().enumerate() {
                w16r(&mut r, at + 2 + 2 * i, u);
            }
        }
        v.extend_from_slice(&r);
        v.extend_from_slice(cab);
        v
    }

    /// iTunes64.msi with the DLLs (and an x86 CoreFoundation, a WebKit),
    /// beside a decoy MSI without them.
    fn small_installer() -> Vec<u8> {
        let ca = dll(MACHINE_AMD64, "coreaudio");
        let cf = dll(MACHINE_AMD64, "corefoundation");
        let cf32 = dll(0x14c, "corefoundation x86");
        let asl = dll(MACHINE_AMD64, "asl");
        let web = dll(MACHINE_AMD64, "webkit");
        let rows: [(&str, &str, &[u8], i32); 5] = [
            ("filA1", "pnq5eqwa.dll|CoreAudioToolbox.dll", &ca, 1),
            ("filB2x86", "xoxe0rbm.dll|CoreFoundation.dll", &cf32, 2),
            ("filB2", "xoxe0rbm.dll|CoreFoundation.dll", &cf, 3),
            ("filC3", "ASL.dll", &asl, 4),
            ("filD4", "WebKit.dll", &web, 5),
        ];
        let inner = cab_of(&rows.iter().map(|r| (r.0, r.2.to_vec())).collect::<Vec<_>>());
        let itunes = msi_of(&rows, "iTunes.cab", &inner);
        let other = msi_of(
            &[("k", "readme.txt", b"x", 1)],
            "Other.cab",
            &cab_of(&[("k", b"x".to_vec())]),
        );
        let outer = cab_of(&[
            ("AppleMobileDeviceSupport64.msi", other),
            ("iTunes64.msi", itunes),
            ("SetupAdmin.exe", dll(MACHINE_AMD64, "setup")),
        ]);
        installer_of(&outer)
    }

    #[test]
    fn takes_the_dlls_out_of_a_small_apple_installer() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("iTunes64Setup.exe");
        std::fs::write(&exe, small_installer()).unwrap();
        let out = tmp.path().join("out");
        let got = extract_from_installer(&exe, &tmp.path().join("work"), &out, None).unwrap();
        assert_eq!(
            got,
            ["ASL.dll", "CoreAudioToolbox.dll", "CoreFoundation.dll"]
        );
        // The x64 copy, not the x86 one with the same name.
        assert_eq!(
            std::fs::read(out.join("CoreFoundation.dll")).unwrap(),
            dll(MACHINE_AMD64, "corefoundation")
        );
        assert!(!out.join("WebKit.dll").exists());
        assert!(
            std::fs::read_dir(tmp.path().join("work"))
                .unwrap()
                .next()
                .is_none(),
            "the unpacked MSI is removed"
        );

        // Not Apple's installer: a clear failure.
        let bad = tmp.path().join("bad.exe");
        std::fs::write(&bad, dll(MACHINE_AMD64, "nothing")).unwrap();
        let e = extract_from_installer(&bad, tmp.path(), &out, None).unwrap_err();
        assert!(
            e.to_string().contains("not Apple's iTunes installer"),
            "{e}"
        );
    }

    #[test]
    fn adds_the_dlls_from_an_installer_file() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("iTunes64Setup.exe");
        std::fs::write(&exe, small_installer()).unwrap();
        let tools = tmp.path().join("tools");
        let r = add_dlls_from_installer(&exe, &tools, None).unwrap();
        let q = tools.join("qaac").join(QTFILES_DIR);
        assert!(q.join("CoreAudioToolbox.dll").is_file());
        assert!(q.join("CoreFoundation.dll").is_file());
        assert_eq!(r.url, "file:iTunes64Setup.exe");
        assert_eq!(r.size, std::fs::metadata(&exe).unwrap().len());
        assert_eq!(read_apple_receipt(&tools.join("qaac")), Some(r));
        let left = |d: &Path| {
            std::fs::read_dir(d)
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".staging")
                })
                .count()
        };
        assert_eq!(left(&tools), 0, "no staging left");

        // Not Apple's installer: an error, QTfiles64 as it was.
        let before: Vec<_> = std::fs::read_dir(&q)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let bad = tmp.path().join("notes.exe");
        std::fs::write(&bad, "just text").unwrap();
        let e = add_dlls_from_installer(&bad, &tools, None).unwrap_err();
        assert!(
            e.to_string().contains("not Apple's iTunes installer"),
            "{e}"
        );
        let after: Vec<_> = std::fs::read_dir(&q)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before, after);
        assert_eq!(left(&tools), 0);
    }

    #[test]
    fn file_table_names_and_cabinets() {
        let r = |k: &str, n: &str, seq: i32| (k.to_string(), n.to_string(), 10, seq);
        let got = wanted_files([
            r("fil1", "pnq5eqwa.dll|CoreAudioToolbox.dll", 7),
            r(
                "x64_AppleApplicationSupport_CoreFoundation.dll",
                "CoreFou~1.dll|CoreFoundation.dll",
                9,
            ),
            r("fil3", "icudt62.dll", 3),
            r("fil4", "iTunes.exe", 1),
        ])
        .unwrap();
        let names: Vec<(&str, &str)> = got
            .iter()
            .map(|f| (f.key.as_str(), f.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                (
                    "x64_AppleApplicationSupport_CoreFoundation.dll",
                    "CoreFoundation.dll"
                ),
                ("fil3", "icudt62.dll"),
                ("fil1", "CoreAudioToolbox.dll"),
            ]
        );
        assert!(wanted_files([r("fil1", "CoreFoundation.dll", 1)]).is_none());
        let media = [(500, "#a.cab".to_string()), (100, "#b.cab".to_string())];
        assert_eq!(cabinet_for(&media, 50), Some("#b.cab"));
        assert_eq!(cabinet_for(&media, 100), Some("#b.cab"));
        assert_eq!(cabinet_for(&media, 101), Some("#a.cab"));
        assert_eq!(cabinet_for(&media, 501), None);
    }

    #[test]
    fn get_apple_dlls_unpinned_checks_and_leaves_qaac_alone_on_failure() {
        use crate::download::HttpFetcher;
        use testkit::http::{Route, Server};
        let body = small_installer();
        let srv = Server::start();
        // Apple's unversioned link redirects to the current installer.
        srv.redirect("/itunes/download/win64", "/itunes12/x/iTunes64Setup.exe");
        srv.file("/itunes12/x/iTunes64Setup.exe", body.clone());
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("tools");
        std::fs::create_dir_all(tools.join("qaac/QTfiles64")).unwrap();
        std::fs::write(tools.join("qaac/QTfiles64/keep.txt"), b"mine").unwrap();
        let inst = |path: &str| AppleInstaller {
            url: srv.url(path),
            host: "127.0.0.1".into(),
        };
        let left = || -> Vec<_> {
            let mut v: Vec<_> = std::fs::read_dir(&tools)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            v.sort();
            v
        };
        let mut stages = Vec::new();
        let rc = get_apple_dlls(
            &inst("/itunes/download/win64"),
            &tools,
            &HttpFetcher,
            &mut |s, _, _| stages.push(s),
            None,
        )
        .unwrap();
        assert_eq!(
            rc.dlls,
            ["ASL.dll", "CoreAudioToolbox.dll", "CoreFoundation.dll"]
        );
        assert_eq!(rc.itunes_version.as_deref(), Some("12.13.99.1"));
        assert_eq!(
            rc.url,
            srv.url("/itunes12/x/iTunes64Setup.exe"),
            "the final URL"
        );
        assert_eq!(rc.size, body.len() as u64);
        assert_eq!(rc.sha256.len(), 64);
        assert_eq!(read_apple_receipt(&tools.join("qaac")), Some(rc));
        assert!(has_apple_dlls(&tools.join("qaac")));
        assert_eq!(
            std::fs::read(tools.join("qaac/QTfiles64/keep.txt")).unwrap(),
            b"mine"
        );
        stages.dedup();
        assert_eq!(
            stages,
            [
                InstallStage::Downloading,
                InstallStage::Verifying,
                InstallStage::Extracting
            ]
        );
        assert_eq!(left(), ["qaac"], "no staging (or installer) left");

        // Failures from here on change nothing.
        std::fs::remove_dir_all(tools.join("qaac")).unwrap();
        std::fs::create_dir_all(tools.join("qaac")).unwrap();
        let untouched = |e: DownloadError| {
            assert!(!tools.join("qaac/QTfiles64").exists(), "{e}");
            assert_eq!(left(), ["qaac"], "{e}");
            e
        };
        // A cut connection (fewer bytes than announced).
        srv.route(
            "/cut.exe",
            Route {
                status: 200,
                body: body[..body.len() / 2].to_vec(),
                announce: Some(body.len()),
                ..Default::default()
            },
        );
        let e = untouched(
            get_apple_dlls(
                &inst("/cut.exe"),
                &tools,
                &HttpFetcher,
                &mut |_, _, _| {},
                None,
            )
            .unwrap_err(),
        );
        assert!(matches!(e, DownloadError::Incomplete { .. }), "{e}");
        // Not Apple's installer (no CABINET resource).
        srv.file("/bad.exe", dll(MACHINE_AMD64, "something else"));
        let e = untouched(
            get_apple_dlls(
                &inst("/bad.exe"),
                &tools,
                &HttpFetcher,
                &mut |_, _, _| {},
                None,
            )
            .unwrap_err(),
        );
        assert!(
            e.to_string().contains("not Apple's iTunes installer"),
            "{e}"
        );
        // A web page.
        srv.file("/page.exe", b"<html>sorry</html>".to_vec());
        let e = untouched(
            get_apple_dlls(
                &inst("/page.exe"),
                &tools,
                &HttpFetcher,
                &mut |_, _, _| {},
                None,
            )
            .unwrap_err(),
        );
        assert!(matches!(e, DownloadError::Extract { .. }), "{e}");
        // A redirect to another host is never followed.
        srv.redirect(
            "/away",
            &format!("http://localhost:{}/itunes12/x/iTunes64Setup.exe", srv.port),
        );
        let hits = srv.hits("/itunes12/x/iTunes64Setup.exe");
        let e = untouched(
            get_apple_dlls(
                &inst("/away"),
                &tools,
                &HttpFetcher,
                &mut |_, _, _| {},
                None,
            )
            .unwrap_err(),
        );
        assert!(e.to_string().contains("may not come from"), "{e}");
        assert_eq!(srv.hits("/itunes12/x/iTunes64Setup.exe"), hits);
        // Cancelled before it starts.
        let tok = CancelToken::new();
        tok.cancel();
        let e = untouched(
            get_apple_dlls(
                &inst("/itunes/download/win64"),
                &tools,
                &HttpFetcher,
                &mut |_, _, _| {},
                Some(&tok),
            )
            .unwrap_err(),
        );
        assert!(matches!(e, DownloadError::Cancelled(_)), "{e}");
    }
}
