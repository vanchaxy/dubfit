//! The installer against a local HTTP server serving small archives built
//! in the test. No real tool is downloaded or run.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use testkit::http::{Route, Server};

use tools::download::{self, HttpFetcher, InstallStage, Source};
use tools::{ArchiveKind, CancelToken, DownloadError, LockEntry, ToolSettings, Tools};
#[cfg(unix)]
use tools::{Origin, Resolution, ToolId, Verify};

// ------------------------------------------------------------ fixtures

const SOX_OK: &str = "#!/bin/sh\necho 'sox:      SoX v14.4.2'\n";

/// A zip: `prefix/sox` (the probe on Linux), `prefix/sox.exe`,
/// `prefix/error.wav` (removed), `prefix/README.txt`.
fn sox_zip(prefix: &str, script: &str, exec: bool) -> Vec<u8> {
    let mut cur = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut cur);
        let o = zip::write::SimpleFileOptions::default();
        let x = o.unix_permissions(if exec { 0o755 } else { 0o644 });
        z.start_file(format!("{prefix}sox"), x).unwrap();
        z.write_all(script.as_bytes()).unwrap();
        z.start_file(format!("{prefix}sox.exe"), o).unwrap();
        z.write_all(b"MZ fake").unwrap();
        z.start_file(format!("{prefix}error.wav"), o).unwrap();
        z.write_all(b"RIFF").unwrap();
        z.start_file(format!("{prefix}README.txt"), o).unwrap();
        z.write_all(b"readme").unwrap();
        z.finish().unwrap();
    }
    cur.into_inner()
}

fn sha256(b: &[u8]) -> String {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b).unwrap();
    download::sha256_file(tmp.path()).unwrap()
}

fn sox_entry(url: String, sha: String) -> LockEntry {
    let mut e = tools::LockFile::embedded().get("sox").unwrap().clone();
    e.url = url;
    e.sha256 = sha;
    e.sha1.clear();
    e.verify = None;
    e.size = None;
    e.version = "14.4.2".into();
    e.strip_prefix = "sox-14.4.2".into();
    e.files = vec!["sox.exe".into()];
    e.remove = vec!["error.wav".into()];
    e
}

fn tools_in(dir: &Path) -> Tools {
    Tools::new(ToolSettings {
        tools_dir: Some(dir.to_path_buf()),
        ..Default::default()
    })
}

type Stages = Vec<(InstallStage, u64, Option<u64>)>;

fn run(
    t: &Tools,
    e: &LockEntry,
    src: Source<'_>,
) -> (Result<download::Installed, DownloadError>, Stages) {
    let mut seen = Vec::new();
    let r = t.install_package(e, src, &mut |_| true, &mut |s, n, tot| {
        seen.push((s, n, tot))
    });
    (r, seen)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The old install, to check that a failure leaves it alone.
fn old_install(tools: &Path) {
    std::fs::create_dir_all(tools.join("sox")).unwrap();
    std::fs::write(tools.join("sox/sox.exe"), b"old").unwrap();
}

fn assert_old_untouched(tools: &Path) {
    assert_eq!(std::fs::read(tools.join("sox/sox.exe")).unwrap(), b"old");
    assert_eq!(names(tools), ["sox"], "no staging left behind");
}

// ------------------------------------------------------------ tests

#[cfg(unix)]
#[test]
fn installs_from_a_local_server_and_writes_the_receipt() {
    let srv = Server::start();
    let body = sox_zip("sox-14.4.2/", SOX_OK, true);
    srv.file("/sox.zip", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    std::fs::create_dir_all(tools.join("sox")).unwrap();
    std::fs::write(tools.join("sox/stale.txt"), b"x").unwrap();
    let t = tools_in(&tools);
    let e = sox_entry(srv.url("/sox.zip"), sha256(&body));
    let (r, seen) = run(&t, &e, Source::Url(&HttpFetcher));
    let got = r.unwrap();
    assert_eq!(got.bytes, body.len() as u64);
    assert_eq!(got.receipt.verified, "sha256");
    assert!(got.warnings.is_empty(), "{:?}", got.warnings);
    // Stages in order, the download reaching its total.
    let order: Vec<InstallStage> = seen.iter().map(|s| s.0).fold(Vec::new(), |mut v, s| {
        if v.last() != Some(&s) {
            v.push(s);
        }
        v
    });
    assert_eq!(
        order,
        [
            InstallStage::Downloading,
            InstallStage::Verifying,
            InstallStage::Extracting,
            InstallStage::Checking
        ]
    );
    let last_dl = seen
        .iter()
        .rfind(|s| s.0 == InstallStage::Downloading)
        .unwrap();
    assert_eq!(
        (last_dl.1, last_dl.2),
        (body.len() as u64, Some(body.len() as u64))
    );
    // In place, remove list applied, old folder replaced, receipt written.
    assert_eq!(
        std::fs::read(tools.join("sox/sox.exe")).unwrap(),
        b"MZ fake"
    );
    assert!(!tools.join("sox/error.wav").exists());
    assert!(!tools.join("sox/stale.txt").exists());
    let rc = download::read_receipt(&tools.join("sox")).unwrap();
    assert_eq!(rc.version, "14.4.2");
    assert_eq!(rc.source, srv.url("/sox.zip"));
    assert_eq!(rc.sha256, sha256(&body));
    assert_eq!(names(&tools), ["sox"]);
    // The tool now resolves and probes from the bundled folder.
    let h = t.tool_health(ToolId::Sox);
    assert_eq!(h.origin, Some(Origin::Bundled));
    assert_eq!(h.version.map(|v| v.text), Some("14.4.2".into()));
}

#[test]
fn checksum_mismatch_installs_nothing() {
    let srv = Server::start();
    srv.file("/sox.zip", sox_zip("sox-14.4.2/", SOX_OK, true));
    let tmp = tempfile::tempdir().unwrap();
    old_install(&tmp.path().join("tools"));
    let t = tools_in(&tmp.path().join("tools"));
    let e = sox_entry(srv.url("/sox.zip"), "0".repeat(64));
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::HashMismatch { .. }), "{err}");
    assert_eq!(err.kind(), "mismatch");
    assert_old_untouched(&tmp.path().join("tools"));
}

#[test]
fn cut_connection_installs_nothing() {
    let srv = Server::start();
    let body = sox_zip("sox-14.4.2/", SOX_OK, true);
    let full = body.len();
    srv.route(
        "/sox.zip",
        Route {
            status: 200,
            body: body[..full / 2].to_vec(),
            announce: Some(full),
            ..Default::default()
        },
    );
    let tmp = tempfile::tempdir().unwrap();
    old_install(&tmp.path().join("tools"));
    let t = tools_in(&tmp.path().join("tools"));
    let e = sox_entry(srv.url("/sox.zip"), sha256(&body));
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(
        matches!(err, DownloadError::Incomplete { got, expected, .. } if got < expected && expected == full as u64),
        "{err}"
    );
    assert_eq!(err.kind(), "network");
    assert_old_untouched(&tmp.path().join("tools"));

    // A 404 is a network failure too.
    let e = sox_entry(srv.url("/nothing.zip"), sha256(&body));
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::Fetch { .. }), "{err}");
    assert_old_untouched(&tmp.path().join("tools"));
}

#[test]
fn cancel_stops_the_download_and_cleans_up() {
    let srv = Server::start();
    let body = vec![7u8; 4 << 20];
    srv.route(
        "/big.zip",
        Route {
            status: 200,
            body: body.clone(),
            slow: Some((64 * 1024, Duration::from_millis(20))),
            ..Default::default()
        },
    );
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    old_install(&tools);
    let tok = CancelToken::new();
    let t = tools_in(&tools).with_cancel(tok.clone());
    let e = sox_entry(srv.url("/big.zip"), sha256(&body));
    let t0 = std::time::Instant::now();
    let mut max = 0;
    let r = t.install_package(
        &e,
        Source::Url(&HttpFetcher),
        &mut |_| true,
        &mut |_, n, _| {
            max = max.max(n);
            if n > 0 {
                tok.cancel();
            }
        },
    );
    let err = r.unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled(_)), "{err}");
    assert_eq!(err.kind(), "cancelled");
    assert!(max < body.len() as u64, "stopped early");
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    assert_old_untouched(&tools);
}

#[cfg(unix)]
#[test]
fn finds_the_package_root_without_the_prefix() {
    let srv = Server::start();
    // A 7z whose folder name differs from the table's prefix.
    let src = tempfile::tempdir().unwrap();
    let inner = src.path().join("sox-14.4.3-win32/bin");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("sox.exe"), b"seven").unwrap();
    std::fs::write(src.path().join("sox-14.4.3-win32/notes.txt"), b"n").unwrap();
    let out = tempfile::tempdir().unwrap();
    let arc = out.path().join("pkg.7z");
    sevenz_rust2::compress_to_path(src.path(), &arc).unwrap();
    let body = std::fs::read(&arc).unwrap();
    srv.file("/sox.7z", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let t = tools_in(&tools);
    let mut e = sox_entry(srv.url("/sox.7z"), sha256(&body));
    e.archive = ArchiveKind::SevenZ;
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(std::fs::read(tools.join("sox/sox.exe")).unwrap(), b"seven");

    // A file that's nowhere in the archive.
    e.files.push("libsox.dll".into());
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::MissingFile { .. }), "{err}");
    assert!(
        tools.join("sox/sox.exe").is_file(),
        "previous install untouched"
    );
}

#[cfg(unix)]
#[test]
fn failing_probe_keeps_the_old_install() {
    let srv = Server::start();
    // Its interpreter doesn't exist: the probe can't start it.
    let body = sox_zip(
        "sox-14.4.2/",
        "#!/nonexistent/sh\necho 'SoX v14.4.2'\n",
        true,
    );
    srv.file("/sox.zip", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    old_install(&tools);
    let t = tools_in(&tools);
    let e = sox_entry(srv.url("/sox.zip"), sha256(&body));
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::Check { .. }), "{err}");
    assert!(err.to_string().contains("does not start"), "{err}");
    assert_old_untouched(&tools);

    // A banner without a version is a warning, not a failure.
    let body = sox_zip("sox-14.4.2/", "#!/bin/sh\necho 'SoX'\n", true);
    srv.file("/sox2.zip", body.clone());
    let e = sox_entry(srv.url("/sox2.zip"), sha256(&body));
    let got = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(got.warnings.len(), 1, "{:?}", got.warnings);
}

#[cfg(unix)]
#[test]
fn sha1_and_size_verification() {
    let srv = Server::start();
    let body = sox_zip("sox-14.4.2/", SOX_OK, true);
    srv.file("/sox.zip", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let t = tools_in(&tools);
    let f = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(f.path(), &body).unwrap();
    let sha1 = download::sha1_file(f.path()).unwrap();

    let mut e = sox_entry(srv.url("/sox.zip"), String::new());
    e.sha1 = sha1.clone();
    assert_eq!(e.verification(), Some(Verify::Sha1));
    let got = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(got.receipt.verified, "sha1");
    e.sha1 = "0".repeat(40);
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(
        matches!(err, DownloadError::HashMismatch { algo: "SHA-1", .. }),
        "{err}"
    );

    let mut e = sox_entry(srv.url("/sox.zip"), String::new());
    e.verify = Some(Verify::Size);
    e.size = Some(body.len() as u64);
    let got = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(got.receipt.verified, "size");
    e.size = Some(body.len() as u64 + 1);
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::SizeMismatch { .. }), "{err}");
    assert_eq!(names(&tools), ["sox"]);
}

#[cfg(unix)]
#[test]
fn install_leaves_overrides_alone() {
    let srv = Server::start();
    let body = sox_zip("sox-14.4.2/", SOX_OK, true);
    srv.file("/sox.zip", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    old_install(&tools);
    let e = sox_entry(srv.url("/sox.zip"), sha256(&body));

    // An override inside tools\sox\ is never replaced: refused before
    // anything is fetched.
    let inside = tools.join("sox/sox.exe");
    let t = Tools::new(
        ToolSettings {
            tools_dir: Some(tools.clone()),
            ..Default::default()
        }
        .with_override(ToolId::Sox, &inside),
    );
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::Protected { .. }), "{err}");
    assert_eq!(srv.hits("/sox.zip"), 0);
    assert_old_untouched(&tools);

    // An override elsewhere stays in force and its file is untouched.
    let mine = tmp.path().join("my-sox/sox.exe");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, b"mine").unwrap();
    let settings = ToolSettings {
        tools_dir: Some(tools.clone()),
        ..Default::default()
    }
    .with_override(ToolId::Sox, &mine);
    let t = Tools::new(settings.clone());
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
    assert_eq!(t.settings(), &settings, "settings unchanged");
    assert_eq!(
        t.resolve(ToolId::Sox),
        Resolution::Found {
            path: mine,
            origin: Origin::Override
        }
    );
    assert_eq!(
        std::fs::read(tools.join("sox/sox.exe")).unwrap(),
        b"MZ fake"
    );
}

#[cfg(unix)]
#[test]
fn installs_from_a_local_file() {
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let t = tools_in(&tools);
    // eac3to from a file the user downloaded (when the mirror refuses): a
    // file that isn't the pinned one is checked by its CRCs and the probe.
    let mut e = tools::LockFile::embedded().get("eac3to").unwrap().clone();
    let zip_path = tmp.path().join("eac3to_4.03.zip");
    let mut cur = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut cur);
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("eac3to/eac3to", o.unix_permissions(0o755))
            .unwrap();
        z.write_all(b"#!/bin/sh\necho 'eac3to v4.03 freeware'\nexit 1\n")
            .unwrap();
        z.start_file("eac3to/eac3to.exe", o).unwrap();
        z.write_all(b"MZ").unwrap();
        z.start_file("eac3to/success.wav", o).unwrap();
        z.write_all(b"RIFF").unwrap();
        z.finish().unwrap();
    }
    std::fs::write(&zip_path, cur.into_inner()).unwrap();
    let got = run(&t, &e, Source::File(&zip_path)).0.unwrap();
    assert_eq!(got.receipt.verified, "file");
    assert_eq!(got.receipt.source, "file:eac3to_4.03.zip");
    assert!(tools.join("eac3to/eac3to.exe").is_file());
    assert!(!tools.join("eac3to/success.wav").exists());
    assert!(zip_path.is_file(), "the user's file stays");
    let h = t.tool_health(ToolId::Eac3to);
    assert_eq!(h.version.map(|v| v.text), Some("4.03".into()));

    // A bare executable the user picked (the sniffed kind wins).
    let exe = tmp.path().join("eac3to.exe");
    std::fs::write(&exe, b"MZ\x90\0bare").unwrap();
    e.files = vec!["eac3to.exe".into()];
    e.remove.clear();
    // Without the execute bit it isn't probed here (a warning).
    let got = run(&t, &e, Source::File(&exe)).0.unwrap();
    assert_eq!(got.bytes, 8);
    assert!(got.warnings[0].contains("not probed"), "{:?}", got.warnings);
    assert_eq!(
        std::fs::read(tools.join("eac3to/eac3to.exe")).unwrap(),
        b"MZ\x90\0bare"
    );

    // DEE is never installed, not even from a file.
    let dee = tools::LockFile::embedded().get("dee").unwrap().clone();
    let err = run(&t, &dee, Source::File(&exe)).0.unwrap_err();
    assert!(matches!(err, DownloadError::NotDownloadable(_)), "{err}");
}

#[cfg(unix)]
#[test]
fn keeps_the_apple_dlls_across_a_reinstall() {
    let srv = Server::start();
    let mut cur = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut cur);
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("qaac_3.08/x64/qaac64", o.unix_permissions(0o755))
            .unwrap();
        z.write_all(b"#!/bin/sh\necho 'qaac 3.08'\n").unwrap();
        z.start_file("qaac_3.08/x64/qaac64.exe", o).unwrap();
        z.write_all(b"MZ").unwrap();
        z.start_file("qaac_3.08/x86/qaac.exe", o).unwrap();
        z.write_all(b"MZ").unwrap();
        z.finish().unwrap();
    }
    let body = cur.into_inner();
    srv.file("/qaac.zip", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    std::fs::create_dir_all(tools.join("qaac/QTfiles64")).unwrap();
    std::fs::write(tools.join("qaac/QTfiles64/CoreAudioToolbox.dll"), b"apple").unwrap();
    let t = tools_in(&tools);
    let mut e = tools::LockFile::embedded().get("qaac").unwrap().clone();
    e.url = srv.url("/qaac.zip");
    e.sha256 = sha256(&body);
    e.size = None;
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert!(
        tools.join("qaac/qaac64.exe").is_file(),
        "root found under x64"
    );
    assert_eq!(
        std::fs::read(tools.join("qaac/QTfiles64/CoreAudioToolbox.dll")).unwrap(),
        b"apple"
    );
}

#[test]
fn update_check_reads_the_latest_release() {
    let srv = Server::start();
    let rel = |tag: &str, assets: &str| {
        format!(r#"{{"tag_name":"{tag}","published_at":"2026-11-20T06:57:57Z","body":"{}","assets":[{assets}]}}"#, "x".repeat(700)).into_bytes()
    };
    let asset = |name: &str, digest: Option<&str>| {
        format!(
            r#"{{"name":"{name}","browser_download_url":"https://github.com/dl/{name}","size":123{}}}"#,
            digest
                .map(|d| format!(r#","digest":"sha256:{d}""#))
                .unwrap_or_default()
        )
    };
    let dg = "ab".repeat(32);
    srv.file(
        "/repos/GyanD/codexffmpeg/releases/latest",
        rel(
            "9.2",
            &[
                asset("ffmpeg-9.2-essentials_build.7z", Some(&dg)),
                asset("ffmpeg-9.2-full_build.7z", Some(&dg)),
            ]
            .join(","),
        ),
    );
    srv.file(
        "/repos/pcrlnd/deew/releases/latest",
        rel("5.6.1", &asset("deew.exe", Some(&dg))),
    );
    srv.file(
        "/repos/nu774/qaac/releases/latest",
        rel("v3.08", &asset("qaac_3.08.zip", None)),
    );
    srv.file(
        "/repos/truehdd/truehdd/releases/latest",
        rel("0.7.0", &asset("truehdd-0.7.0-macOS.zip", Some(&dg))),
    );
    // dee-shim and mpv: 404.
    let lock = tools::LockFile::embedded();
    let base = srv.url("");
    let got = tools::updates::check(
        &lock.tools,
        &|p| (p == "deew").then(|| "5.6.1".into()),
        &base,
        &HttpFetcher,
    );
    let by: HashMap<&str, &tools::updates::UpdateInfo> =
        got.iter().map(|u| (u.package.as_str(), u)).collect();
    // Only GitHub packages are checked.
    let mut checked: Vec<&str> = by.keys().copied().collect();
    checked.sort();
    assert_eq!(
        checked,
        ["dee_shim", "deew", "ffmpeg", "mpv", "qaac", "truehdd"]
    );

    let f = by["ffmpeg"];
    assert!(f.newer && f.installable, "{f:?}");
    assert_eq!(f.latest.as_deref(), Some("9.2"));
    assert_eq!(
        f.url.as_deref(),
        Some("https://github.com/dl/ffmpeg-9.2-full_build.7z")
    );
    assert_eq!(f.sha256.as_deref(), Some(dg.as_str()));
    assert_eq!(
        f.notes.as_ref().unwrap().chars().count(),
        tools::updates::NOTES_CHARS + 1
    );
    let ue = f.entry(lock.get("ffmpeg").unwrap()).unwrap();
    assert_eq!(
        (ue.version.as_str(), ue.size, ue.strip_prefix.as_str()),
        ("9.2", Some(123), "")
    );
    assert!(ue.is_installable());

    assert!(!by["deew"].newer && !by["deew"].installable, "same version");
    let q = by["qaac"];
    assert!(
        q.newer && !q.installable && q.error.as_deref().unwrap().contains("no checksum"),
        "{q:?}"
    );
    assert!(
        by["truehdd"]
            .error
            .as_deref()
            .unwrap()
            .contains("no release file")
    );
    assert!(
        by["mpv"]
            .error
            .as_deref()
            .unwrap()
            .contains("could not read")
    );
    assert!(
        by["dee_shim"]
            .entry(lock.get("dee_shim").unwrap())
            .is_none()
    );
}

// ------------------------------------------------------------ mirror page, RAR, refusals

/// The tracked RAR 5 fixture (from the `unrar` crate's test data).
fn small_rar() -> Vec<u8> {
    std::fs::read(testkit::fixture("archives/unrar-solid.rar")).unwrap()
}

/// The eac3to row pointed at the local server: a page holding the link
/// with a token, which redirects to the file.
fn mirror_entry(srv: &Server, body: &[u8], files: &[&str]) -> LockEntry {
    let mut e = tools::LockFile::embedded().get("eac3to").unwrap().clone();
    assert_eq!(e.archive, ArchiveKind::Rar);
    assert!(e.is_installable(), "eac3to is one click");
    e.url = srv.url("/download/eac3to_4.03.rar");
    e.resolve_page = Some(srv.url("/software?d=eac3to_4.03.rar"));
    e.resolve_pattern = Some(srv.url("/download/eac3to_4.03.rar?r=*"));
    e.sha256 = sha256(body);
    e.size = Some(body.len() as u64);
    e.files = files.iter().map(|f| f.to_string()).collect();
    e.remove.clear();
    e
}

/// What VideoHelp sends automated clients it turns away for now.
const HI_BOT: &str = "<html><head><title>VideoHelp</title></head><body>Hi bot! Some automated clients are temporarily overloading the site, please try again later.</body></html>";

fn rar_names() -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let srv = Server::start();
    let body = small_rar();
    srv.file("/a.rar", body.clone());
    let mut e = sox_entry(srv.url("/a.rar"), sha256(&body));
    e.files.clear();
    e.remove.clear();
    let t = tools_in(&tmp.path().join("tools"));
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    let mut v = names(&tmp.path().join("tools/sox"));
    v.retain(|n| n != download::RECEIPT_FILE);
    v
}

#[test]
fn resolves_the_link_from_the_page_follows_the_redirect_and_unpacks_the_rar() {
    let files = rar_names();
    assert!(!files.is_empty());
    let srv = Server::start();
    let body = small_rar();
    // Absolute on the page, with `&amp;` around it, like a real page.
    let page = format!(
        "<html><body><a href=\"{}\">Mirror</a> <a class=\"x\" href=\"{}?a=1&amp;b=2\">x</a></body></html>",
        srv.url("/download/eac3to_4.03.rar?r=qstlRSJctbp"),
        srv.url("/other")
    );
    srv.file("/software?d=eac3to_4.03.rar", page.into_bytes());
    srv.redirect(
        "/download/eac3to_4.03.rar?r=qstlRSJctbp",
        &srv.url("/download-qstlRSJctbp/eac3to_4.03.rar"),
    );
    srv.file("/download-qstlRSJctbp/eac3to_4.03.rar", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let t = tools_in(&tools);
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    let e = mirror_entry(&srv, &body, &refs[..1]);
    let got = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(got.receipt.verified, "sha256");
    // The receipt names the link actually used (before the redirect).
    assert_eq!(
        got.receipt.source,
        srv.url("/download/eac3to_4.03.rar?r=qstlRSJctbp")
    );
    let mut have = names(&tools.join("eac3to"));
    have.retain(|n| n != download::RECEIPT_FILE);
    assert_eq!(have, files);
    assert_eq!(srv.hits("/download/eac3to_4.03.rar"), 0, "no fallback");
    assert_eq!(names(&tools), ["eac3to"], "no staging left");

    // A root-relative link on the page works too.
    let page = "<a href='/download/eac3to_4.03.rar?r=tok2'>Download</a>";
    srv.file("/software?d=eac3to_4.03.rar", page.as_bytes().to_vec());
    srv.file("/download/eac3to_4.03.rar?r=tok2", body.clone());
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(srv.hits("/download/eac3to_4.03.rar?r=tok2"), 1);
}

#[test]
fn page_without_the_link_falls_back_to_the_plain_url() {
    let files = rar_names();
    let srv = Server::start();
    let body = small_rar();
    srv.file(
        "/software?d=eac3to_4.03.rar",
        b"<html>a redesigned page</html>".to_vec(),
    );
    srv.file("/download/eac3to_4.03.rar", body.clone());
    let tmp = tempfile::tempdir().unwrap();
    let t = tools_in(&tmp.path().join("tools"));
    let e = mirror_entry(&srv, &body, &[files[0].as_str()]);
    let got = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(got.receipt.source, srv.url("/download/eac3to_4.03.rar"));

    // The page itself missing (404): the fallback too.
    let srv2 = Server::start();
    srv2.file("/download/eac3to_4.03.rar", body.clone());
    let e = mirror_entry(&srv2, &body, &[files[0].as_str()]);
    run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap();
    assert_eq!(srv2.hits("/software?d=eac3to_4.03.rar"), 1);
}

#[test]
fn a_web_page_instead_of_the_file_is_a_refusal_retried_once() {
    let srv = Server::start();
    let body = small_rar();
    // The page and the file both answer "Hi bot" (HTTP 200).
    srv.file("/software?d=eac3to_4.03.rar", HI_BOT.as_bytes().to_vec());
    srv.file("/download/eac3to_4.03.rar", HI_BOT.as_bytes().to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    std::fs::create_dir_all(tools.join("eac3to")).unwrap();
    std::fs::write(tools.join("eac3to/eac3to.exe"), b"old").unwrap();
    let t = tools_in(&tools).with_retry_pause(Duration::from_millis(200));
    let e = mirror_entry(&srv, &body, &["eac3to.exe"]);
    let t0 = std::time::Instant::now();
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::Refused { .. }), "{err}");
    assert_eq!(err.kind(), "refused");
    let m = err.to_string();
    assert!(
        m.starts_with("127.0.0.1") && m.contains("refused the download for now"),
        "{m}"
    );
    assert!(m.contains("Install from a file"), "{m}");
    // Exactly one retry, after the pause; never a tight loop.
    assert_eq!(srv.hits("/software?d=eac3to_4.03.rar"), 2);
    assert_eq!(srv.hits("/download/eac3to_4.03.rar"), 2);
    assert!(t0.elapsed() >= Duration::from_millis(200));
    assert_eq!(
        std::fs::read(tools.join("eac3to/eac3to.exe")).unwrap(),
        b"old"
    );
    assert_eq!(names(&tools), ["eac3to"], "no staging left");

    // A wrong file that is not a web page stays a mismatch (no retry).
    let srv = Server::start();
    srv.file("/x.rar", b"Rar!\x1a\x07\x01\0 not the pinned file".to_vec());
    let e = sox_entry(srv.url("/x.rar"), sha256(&body));
    let err = run(&t, &e, Source::Url(&HttpFetcher)).0.unwrap_err();
    assert!(matches!(err, DownloadError::HashMismatch { .. }), "{err}");
    assert_eq!(srv.hits("/x.rar"), 1);
}

#[test]
fn page_link_patterns() {
    use tools::download::find_link;
    let p = "https://www.videohelp.com/download/eac3to_4.03.rar?r=*";
    let html = r#"<td><a href="https://www.videohelp.com/download/eac3to_4.03.rar?r=qstlRSJctbp" rel="nofollow">Download</a>"#;
    assert_eq!(
        find_link(html, p).as_deref(),
        Some("https://www.videohelp.com/download/eac3to_4.03.rar?r=qstlRSJctbp")
    );
    // Root-relative, single quotes.
    assert_eq!(
        find_link("<a href='/download/eac3to_4.03.rar?r=a-b_c'>", p).as_deref(),
        Some("https://www.videohelp.com/download/eac3to_4.03.rar?r=a-b_c")
    );
    // An empty token or another file is no match.
    assert_eq!(find_link(r#"href="/download/eac3to_4.03.rar?r=""#, p), None);
    assert_eq!(
        find_link(r#"href="/download/eac3to_3.36.rar?r=x""#, p),
        None
    );
    assert_eq!(find_link(HI_BOT, p), None);
}
