//! Installs as jobs on the Api, against a local HTTP server. No real tool
//! is downloaded.

use std::path::Path;

use dubfit_core::types::*;
use dubfit_core::{Api, Caller, JobState};
use testkit::http::Server;

const BODY: &[u8] = b"MZ fake sox executable";

fn table(url: &str, sha: &str) -> tools::LockFile {
    tools::LockFile::parse(&format!(
        r#"schema = 1
[[tool]]
name = "sox"
version = "14.4.2"
url = "{url}"
homepage = "https://sox.sourceforge.net/"
sha256 = "{sha}"
archive = "file"
files = ["sox.exe"]
license = "GPL-2.0-or-later"
optional = true

[[tool]]
name = "dee"
version = "6.7"
homepage = "https://professional.dolby.com/"
download_page = "https://professional.dolby.com/"
instructions = "Choose your DEE folder."
archive = "user_supplied"
files = ["dee_ddp_encoder.exe"]
license = "Dolby"
"#
    ))
    .unwrap()
}

fn sha(b: &[u8]) -> String {
    let f = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(f.path(), b).unwrap();
    tools::download::sha256_file(f.path()).unwrap()
}

fn wait(api: &Api, id: i64) -> dubfit_core::JobRecord {
    loop {
        let r = api
            .job_status(&JobReq {
                id,
                wait_secs: Some(5.0),
            })
            .unwrap();
        if r.state.is_finished() {
            return r;
        }
    }
}

fn api_with(rt: &tokio::runtime::Runtime, srv: &Server, dir: &Path, sha256: &str) -> Api {
    let api = Api::headless(rt.handle());
    api.tools_use(
        Some(table(&srv.url("/sox.exe"), sha256)),
        Some(dir.to_path_buf()),
        Some(srv.url("")),
    );
    api
}

#[test]
fn install_runs_as_a_user_job_with_stages() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = Server::start();
    srv.file("/sox.exe", BODY.to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let api = api_with(&rt, &srv, tmp.path(), &sha(BODY));

    let st = api.tools_status().unwrap();
    let p = st.packages.iter().find(|p| p.name == "sox").unwrap();
    assert!(p.installable && p.installed.is_none() && p.last.is_none());
    assert_eq!(p.verification.as_deref(), Some("sha256"));
    let dee = st.packages.iter().find(|p| p.name == "dee").unwrap();
    assert!(!dee.installable);
    assert!(dee.download_page.is_some() && dee.instructions.is_some());

    let j = api
        .tools_install_start(
            &Caller::user(),
            &ToolInstallReq {
                package: "sox".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(j.kind, "tools_install");
    let rec = wait(&api, j.job_id);
    assert_eq!(rec.state, JobState::Succeeded, "{:?}", rec.error);
    assert_eq!(rec.actor, "user");
    let stages: Vec<&str> = rec.stages.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        stages,
        [
            "sox: downloading",
            "sox: verifying",
            "sox: extracting",
            "sox: checking"
        ]
    );
    assert!(api.jobs_list().unwrap().iter().any(|r| r.id == j.job_id));
    assert_eq!(std::fs::read(tmp.path().join("sox/sox.exe")).unwrap(), BODY);

    let st = api.tools_status().unwrap();
    let p = st.packages.iter().find(|p| p.name == "sox").unwrap();
    let last = p.last.as_ref().unwrap();
    assert_eq!(
        (last.state.as_str(), last.job_id),
        ("installed", Some(j.job_id))
    );
    let rc = p.installed.as_ref().unwrap();
    assert_eq!(
        (rc.version.as_str(), rc.verified.as_str()),
        ("14.4.2", "sha256")
    );

    // DEE and unknown packages are refused before a job starts.
    let err = api
        .tools_install_start(
            &Caller::user(),
            &ToolInstallReq {
                package: "dee".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("DEE folder"), "{err}");
    assert!(
        api.tools_install_start(
            &Caller::user(),
            &ToolInstallReq {
                package: "nope".into(),
                ..Default::default()
            }
        )
        .is_err()
    );
    // An update needs a check first.
    assert!(
        api.tools_install_start(
            &Caller::user(),
            &ToolInstallReq {
                package: "sox".into(),
                update: true,
                ..Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn a_mismatch_is_kept_as_the_last_outcome() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = Server::start();
    srv.file("/sox.exe", BODY.to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let api = api_with(&rt, &srv, tmp.path(), &"0".repeat(64));
    let j = api
        .tools_install_start(
            &Caller::user(),
            &ToolInstallReq {
                packages: vec!["sox".into()],
                ..Default::default()
            },
        )
        .unwrap();
    let rec = wait(&api, j.job_id);
    assert_eq!(rec.state, JobState::Failed);
    assert!(
        rec.error.as_deref().unwrap().contains("checksum mismatch"),
        "{:?}",
        rec.error
    );
    let st = api.tools_status().unwrap();
    let p = st.packages.iter().find(|p| p.name == "sox").unwrap();
    assert_eq!(p.last.as_ref().unwrap().state, "mismatch");
    assert!(!tmp.path().join("sox").exists());
}

#[test]
fn claude_cannot_start_an_install() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = Server::start();
    srv.file("/sox.exe", BODY.to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let api = api_with(&rt, &srv, tmp.path(), &sha(BODY));
    let req = ToolInstallReq {
        package: "sox".into(),
        ..Default::default()
    };
    let err = api.tools_install_start(&Caller::mcp(), &req).unwrap_err();
    assert!(err.to_string().contains("need you"), "{err}");
    assert!(
        api.tools_apple_dlls(&Caller::mcp(), Some(tmp.path()))
            .is_err()
    );
    assert_eq!(srv.hits("/sox.exe"), 0);
}

#[test]
fn apple_dlls_run_as_a_user_job_and_a_wrong_file_changes_nothing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = Server::start();
    srv.file("/iTunes64Setup.exe", b"MZ not Apple's installer".to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let api = Api::headless(rt.handle());
    let mut lock = table(&srv.url("/sox.exe"), &sha(BODY));
    let mut qaac = tools::LockFile::embedded().get("qaac").unwrap().clone();
    let inst = qaac.apple_dlls.as_mut().unwrap();
    inst.url = srv.url("/iTunes64Setup.exe");
    inst.host = "127.0.0.1".into();
    lock.tools.push(qaac);
    api.tools_use(Some(lock), Some(tmp.path().to_path_buf()), None);

    let st = api.tools_status().unwrap();
    let p = st.packages.iter().find(|p| p.name == "qaac").unwrap();
    // Not pinned: the link and its host, nothing installed yet.
    let a = p.apple_dlls.as_ref().unwrap();
    assert_eq!(a.host, "127.0.0.1");
    assert!(a.installed.is_none());
    assert!(
        st.packages
            .iter()
            .find(|p| p.name == "sox")
            .unwrap()
            .apple_dlls
            .is_none()
    );

    let req = |p: &str| ToolInstallReq {
        package: p.into(),
        apple_dlls: true,
        ..Default::default()
    };
    // Claude can't; other packages don't take it.
    assert!(
        api.tools_install_start(&Caller::mcp(), &req("qaac"))
            .is_err()
    );
    assert!(
        api.tools_install_start(&Caller::user(), &req("sox"))
            .is_err()
    );
    assert_eq!(srv.hits("/iTunes64Setup.exe"), 0);

    let j = api
        .tools_install_start(&Caller::user(), &req("qaac"))
        .unwrap();
    assert_eq!(j.kind, "tools_install");
    let rec = wait(&api, j.job_id);
    assert_eq!(rec.state, JobState::Failed);
    assert_eq!(rec.actor, "user");
    assert!(
        rec.error
            .as_deref()
            .unwrap()
            .contains("not Apple's iTunes installer"),
        "{:?}",
        rec.error
    );
    let stages: Vec<&str> = rec.stages.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        stages,
        ["qaac: downloading", "qaac: verifying", "qaac: extracting"]
    );
    let st = api.tools_status().unwrap();
    let p = st.packages.iter().find(|p| p.name == "qaac").unwrap();
    assert_eq!(p.last.as_ref().unwrap().state, "failed");
    let left: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().collect();
    assert!(left.is_empty(), "no staging, no qaac folder");
}

#[test]
fn first_run_gets_apple_dlls_after_the_packages_in_the_same_job() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = Server::start();
    srv.file("/sox.exe", BODY.to_vec());
    srv.file("/iTunes64Setup.exe", b"MZ not Apple's installer".to_vec());
    let tmp = tempfile::tempdir().unwrap();
    let api = Api::headless(rt.handle());
    let mut lock = table(&srv.url("/sox.exe"), &sha(BODY));
    // Without Apple's installer in the table the option is refused.
    api.tools_use(Some(lock.clone()), Some(tmp.path().to_path_buf()), None);
    let req = ToolInstallReq {
        package: "sox".into(),
        then_apple_dlls: true,
        ..Default::default()
    };
    assert!(api.tools_install_start(&Caller::user(), &req).is_err());

    let mut qaac = tools::LockFile::embedded().get("qaac").unwrap().clone();
    let inst = qaac.apple_dlls.as_mut().unwrap();
    inst.url = srv.url("/iTunes64Setup.exe");
    inst.host = "127.0.0.1".into();
    lock.tools.push(qaac);
    api.tools_use(Some(lock), Some(tmp.path().to_path_buf()), None);
    assert!(api.tools_install_start(&Caller::mcp(), &req).is_err());

    let j = api.tools_install_start(&Caller::user(), &req).unwrap();
    let rec = wait(&api, j.job_id);
    // sox is installed; the Apple step ran after it and its failure is the
    // job's error.
    assert_eq!(rec.state, JobState::Failed);
    assert!(
        rec.error.as_deref().unwrap().starts_with("qaac: "),
        "{:?}",
        rec.error
    );
    let stages: Vec<&str> = rec.stages.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(stages.first(), Some(&"sox: downloading"));
    assert!(stages.contains(&"qaac: downloading"), "{stages:?}");
    assert_eq!(srv.hits("/iTunes64Setup.exe"), 1);
    let st = api.tools_status().unwrap();
    let last = |n: &str| {
        st.packages
            .iter()
            .find(|p| p.name == n)
            .unwrap()
            .last
            .clone()
            .unwrap()
    };
    assert_eq!(last("sox").state, "installed");
    assert_eq!(last("qaac").state, "failed");
}
