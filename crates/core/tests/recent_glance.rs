//! Home's recent rows never write a project: a current project and a
//! schema-2 one are glanced at; their bytes and modification times stay as
//! they were, no `-wal`, `-shm` or cache folder appears, and the old one is
//! marked as an older format instead of being migrated.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use dubfit_core::{Api, AutoApprove};
use project::{Actor, Op, Project, Settings};

fn facts(p: &Path) -> (Vec<u8>, SystemTime) {
    (
        std::fs::read(p).unwrap(),
        std::fs::metadata(p).unwrap().modified().unwrap(),
    )
}

fn beside(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

#[test]
fn the_glance_never_writes_a_project() {
    let dir = tempfile::tempdir().unwrap();
    let now = dir.path().join("Film.dubfit");
    {
        let mut p = Project::create(&now).unwrap();
        p.apply(
            Op::SetSettings {
                settings: Settings::default(),
            },
            Actor::User,
            Some("settings"),
        )
        .unwrap();
    }
    let old = dir.path().join("Old.dubfit");
    drop(Project::create(&old).unwrap());
    {
        let c = rusqlite::Connection::open(&old).unwrap();
        c.execute("UPDATE meta SET value='2' WHERE key='schema'", [])
            .unwrap();
    }
    let before = [facts(&now), facts(&old)];
    // Timestamps would move within this pause if anything were written.
    std::thread::sleep(std::time::Duration::from_millis(50));

    let rt = tokio::runtime::Runtime::new().unwrap();
    let api = Api::new(rt.handle(), 1, Arc::new(AutoApprove));
    let g = api.recent_glance(&[now.clone(), old.clone()]);
    assert_eq!(g[0].kind, "film", "{:?}", g[0]);
    assert!(!g[0].old_format);
    assert_eq!(g[0].step, Some(1), "{:?}", g[0]);
    assert_eq!(g[1].kind, "film", "{:?}", g[1]);
    assert!(g[1].old_format, "{:?}", g[1]);
    assert!(g[1].error.is_none() && g[1].step.is_none());
    // Twice, to be sure a second look writes nothing either.
    api.recent_glance(&[now.clone(), old.clone()]);

    assert_eq!([facts(&now), facts(&old)], before);
    for p in [&now, &old] {
        for s in ["-wal", "-shm", ".cache"] {
            assert!(!beside(p, s).exists(), "{s} beside {}", p.display());
        }
    }
    // Opening the old one for work still migrates it.
    let p = Project::open(&old).unwrap();
    assert_eq!(
        p.meta("migrated_from_schema").unwrap().as_deref(),
        Some("2")
    );
}
