//! History tree: undo, redo, branch, revert, snapshots and reopening.

use edl::{Edl, EdlItem, EdlOp, Gains, ReviewItem, ReviewKind, ReviewOption};
use project::*;

const N: i64 = 1024;

fn sample_edl() -> Edl {
    let mut e = Edl::new(48_000, 1024, 2);
    e.items.push_back(EdlItem::Fill {
        out_start: 0,
        ref_start: 0,
        len: 12 * N,
        gain: Gains::unity(2),
        xfade_in_ms: 0.0,
        xfade_out_ms: 30.0,
    });
    e.items.push_back(EdlItem::Dub {
        out_start: 12 * N,
        dub_start: N,
        len: 1000 * N,
        speed: None,
    });
    e
}

fn review() -> Vec<ReviewItem> {
    vec![ReviewItem {
        id: 1,
        kind: ReviewKind::Gap,
        message: "outro".into(),
        out_start: 1012 * N,
        out_end: 1100 * N,
        tail: true,
        options: vec![
            ReviewOption {
                name: "keep".into(),
                description: String::new(),
                items: vec![],
            },
            ReviewOption {
                name: "silence".into(),
                description: String::new(),
                items: vec![EdlItem::Silence {
                    out_start: 1012 * N,
                    len: 88 * N,
                }],
            },
        ],
        default_option: "keep".into(),
        resolved: None,
        reason: None,
    }]
}

fn accept() -> Op {
    Op::AcceptAnalysis {
        analysis: Analysis {
            matchmap_key: "mm".into(),
            summary: "test".into(),
            residuals: vec![],
            notes: vec![],
            ref_container_delay_secs: 0.02,
            drift: None,
            pauses: vec![],
            ends: None,
            predicted: None,
        },
        edl: sample_edl(),
        review: review(),
        track: None,
    }
}

/// A legacy single-dub import: one fitted track (the default fit).
fn sources() -> Op {
    Op::SetSources {
        sources: Sources {
            base: "/m/base.mkv".into(),
            reference: StreamRef {
                path: "/m/base.mkv".into(),
                stream: "jpn".into(),
            },
            dub: StreamRef {
                path: "/m/dub.mkv".into(),
                stream: String::new(),
            },
        },
    }
}

fn gain(db: f32) -> Op {
    Op::Edit {
        edit: EdlOp::SetGain {
            item: 0,
            start_db: vec![db, db],
            end_db: None,
        },
        track: None,
    }
}

fn fill_gain(p: &Project) -> f32 {
    p.state().edl(None).unwrap().items[0]
        .gain()
        .unwrap()
        .start_db[0]
}

#[test]
fn undo_redo_branch_revert() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.dubfit");
    let mut p = Project::create(&path).unwrap();
    assert_eq!(p.journal_mode().unwrap().to_lowercase(), "wal");
    assert!(Project::create(&path).is_err());

    p.apply(sources(), Actor::User, None).unwrap();
    let a = p.apply(accept(), Actor::Auto, None).unwrap();
    let g1 = p.apply(gain(-6.0), Actor::User, None).unwrap();
    let g2 = p.apply(gain(-3.0), Actor::Mcp, None).unwrap();
    assert_eq!(fill_gain(&p), -3.0);

    // Undo twice, redo once.
    assert_eq!(p.undo().unwrap(), Some(g1));
    assert_eq!(fill_gain(&p), -6.0);
    assert_eq!(p.undo().unwrap(), Some(a));
    assert_eq!(fill_gain(&p), 0.0);
    assert_eq!(p.redo().unwrap(), Some(g1));
    assert_eq!(fill_gain(&p), -6.0);
    assert_eq!(p.redo().unwrap(), Some(g2));
    assert_eq!(p.redo().unwrap(), None);

    // Branch: undo, then a new op. The old branch is kept.
    p.undo().unwrap();
    let b = p.apply(gain(-9.0), Actor::User, Some("branch")).unwrap();
    assert_eq!(p.children(g1).unwrap(), vec![g2, b]);
    assert_eq!(fill_gain(&p), -9.0);
    // Redo after undo follows the last-used child (the new branch).
    p.undo().unwrap();
    assert_eq!(p.redo().unwrap(), Some(b));

    // Revert to the abandoned branch, then to the analysis node.
    p.revert(g2).unwrap();
    assert_eq!(fill_gain(&p), -3.0);
    p.revert(a).unwrap();
    assert_eq!(fill_gain(&p), 0.0);
    assert!(p.revert(999).is_err());

    // Review resolution is an op too.
    p.revert(g2).unwrap();
    p.apply(
        Op::ResolveReview {
            item: 1,
            option: "silence".into(),
            track: None,
        },
        Actor::User,
        None,
    )
    .unwrap();
    assert_eq!(p.state().unresolved_review().count(), 0);
    assert_eq!(
        p.state().edl(None).unwrap().items.last().unwrap().kind(),
        "silence"
    );
    // A bad op is rejected and changes nothing.
    let head = p.head();
    assert!(
        p.apply(
            Op::ResolveReview {
                item: 7,
                option: "x".into(),
                track: None,
            },
            Actor::User,
            None
        )
        .is_err()
    );
    assert_eq!(p.head(), head);

    // Reopen: HEAD and state survive.
    let state = p.state().clone();
    drop(p);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.head(), head);
    assert_eq!(p.state(), &state);
    let h = p.history().unwrap();
    assert_eq!(h.len(), 7);
    assert!(h.iter().find(|n| n.id == b).unwrap().has_snapshot);
    assert_eq!(h.iter().filter(|n| n.is_head).count(), 1);
    assert!(h.iter().find(|n| n.id == g2).unwrap().on_head_path);
    assert!(!h.iter().find(|n| n.id == b).unwrap().on_head_path);
}

#[test]
fn snapshots_every_50_and_replay_matches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.dubfit");
    let mut p = Project::create(&path).unwrap();
    p.apply(sources(), Actor::User, None).unwrap();
    p.apply(accept(), Actor::Auto, None).unwrap();
    let mut ids = Vec::new();
    for i in 0..120 {
        ids.push(
            p.apply(gain(-(i as f32) / 10.0), Actor::User, None)
                .unwrap(),
        );
    }
    let h = p.history().unwrap();
    let snaps: Vec<i64> = h
        .iter()
        .filter(|n| n.has_snapshot)
        .map(|n| n.depth)
        .collect();
    assert_eq!(snaps, vec![0, 50, 100]);
    // Every node's rebuilt state is what applying the ops gave.
    for (i, id) in ids.iter().enumerate().step_by(7) {
        let s = p.state_at(*id).unwrap();
        let g = s.edl(None).unwrap().items[0].gain().unwrap().start_db[0];
        assert_eq!(g, -(i as f32) / 10.0);
    }
    p.checkpoint("before render").unwrap();
    let head = p.head();
    let h = p.history().unwrap();
    let node = h.iter().find(|n| n.id == head).unwrap();
    assert_eq!(node.label.as_deref(), Some("before render"));
    assert!(node.has_snapshot);
    // Artifacts and meta.
    p.put_artifact(&Artifact {
        key: "matchmap".into(),
        kind: "matchmap".into(),
        path: "/x/y.json".into(),
        inputs_hash: Some("abc".into()),
    })
    .unwrap();
    assert_eq!(p.artifact("matchmap").unwrap().unwrap().kind, "matchmap");
    p.set_meta("output", "/x/out.aac").unwrap();
    assert_eq!(p.meta("output").unwrap().as_deref(), Some("/x/out.aac"));
    assert!(p.set_meta("head", "1").is_err());
    assert!(p.cache_dir().to_string_lossy().ends_with("s.dubfit.cache"));
}

#[test]
fn batches_revert_together_and_heads_sync_across_connections() {
    use project::{Actor, Op, Project, Settings};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.dubfit");
    let mut p = Project::create(&path).unwrap();
    let s = |t: usize| Op::SetSettings {
        settings: Settings {
            threads: Some(t),
            ..Default::default()
        },
    };
    let before = p.apply(s(1), Actor::User, None).unwrap();
    let a = p.apply_in(s(2), Actor::Mcp, None, Some("mcp-1")).unwrap();
    // A second connection (a job) moves HEAD; the first follows it.
    let mut q = Project::open(&path).unwrap();
    let b = q.apply_in(s(3), Actor::Mcp, None, Some("mcp-1")).unwrap();
    let c = p.apply_in(s(4), Actor::Mcp, None, Some("mcp-1")).unwrap();
    assert_eq!(p.children(b).unwrap(), vec![c]);
    assert_eq!(p.batch_nodes("mcp-1").unwrap(), vec![a, b, c]);
    let h = p.history().unwrap();
    assert_eq!(
        h.iter().find(|n| n.id == a).unwrap().batch.as_deref(),
        Some("mcp-1")
    );
    assert_eq!(p.revert_batch("mcp-1").unwrap(), before);
    assert_eq!(p.state().settings.threads, Some(1));
    assert!(p.revert_batch("nope").is_err());
    q.sync_head().unwrap();
    assert_eq!(q.head(), before);
}

/// An outro item derived before "the dub's end, then silence" existed
/// (options keep / fill / silence / cut, the `keep` items a dub run that
/// ends before the reference end).
fn old_outro_accept() -> Op {
    let o = |name: &str, items: Vec<EdlItem>| ReviewOption {
        name: name.into(),
        description: name.into(),
        items,
    };
    let mut edl = sample_edl();
    edl.items.push_back(EdlItem::Dub {
        out_start: 1012 * N,
        dub_start: 1001 * N,
        len: 30 * N,
        speed: None,
    });
    Op::AcceptAnalysis {
        analysis: Analysis {
            matchmap_key: "mm".into(),
            summary: "test".into(),
            residuals: vec![],
            notes: vec![],
            ref_container_delay_secs: 0.0,
            drift: None,
            pauses: vec![],
            ends: None,
            predicted: None,
        },
        edl,
        review: vec![ReviewItem {
            id: 1,
            kind: ReviewKind::Gap,
            message:
                "outro: reference runs 1.877 s past the last match (dub has 0.640 s more) [Ask]"
                    .into(),
            out_start: 1012 * N,
            out_end: 1100 * N,
            tail: true,
            options: vec![
                o(
                    "keep",
                    vec![EdlItem::Dub {
                        out_start: 1012 * N,
                        dub_start: 1001 * N,
                        len: 30 * N,
                        speed: None,
                    }],
                ),
                o("fill", vec![]),
                o(
                    "silence",
                    vec![EdlItem::Silence {
                        out_start: 1012 * N,
                        len: 88 * N,
                    }],
                ),
                o("cut", vec![]),
            ],
            default_option: "keep".into(),
            resolved: None,
            reason: None,
        }],
        track: None,
    }
}

/// Writes the head's state as a snapshot the way an older version stored
/// it: the outro item without `keep_silence`.
fn write_old_snapshot(p: &Project) {
    let mut v = serde_json::to_value(p.state()).unwrap();
    for f in v["fits"].as_object_mut().unwrap().values_mut() {
        for r in f["review"].as_array_mut().unwrap() {
            r["options"]
                .as_array_mut()
                .unwrap()
                .retain(|o| o["name"] != "keep_silence");
        }
    }
    p.connection()
        .execute(
            "INSERT OR REPLACE INTO snapshots(node_id, state_blob) VALUES (?1, ?2)",
            rusqlite::params![p.head(), serde_json::to_vec(&v).unwrap()],
        )
        .unwrap();
}

fn outro(p: &Project) -> ReviewItem {
    p.state().fit(None).unwrap().1.review[0].clone()
}

/// Old outro items get "the dub's end, then silence" on open, from the
/// history replay and from an old snapshot; an open item can then be
/// resolved to it, a confirmed choice stays as it was.
#[test]
fn old_outro_items_get_keep_silence_on_open() {
    let dir = tempfile::tempdir().unwrap();
    for confirmed in [None, Some("silence")] {
        for snapshot in [false, true] {
            let path = dir.path().join(format!(
                "o-{}-{snapshot}.dubfit",
                confirmed.unwrap_or("open")
            ));
            {
                let mut p = Project::create(&path).unwrap();
                p.apply(sources(), Actor::User, None).unwrap();
                p.apply(old_outro_accept(), Actor::Auto, None).unwrap();
                if let Some(c) = confirmed {
                    p.apply(
                        Op::ResolveReview {
                            item: 1,
                            option: c.into(),
                            track: None,
                        },
                        Actor::User,
                        None,
                    )
                    .unwrap();
                }
                if snapshot {
                    write_old_snapshot(&p);
                }
            }
            let mut p = Project::open(&path).unwrap();
            let r = outro(&p);
            assert_eq!(
                r.option_names(),
                ["keep", "keep_silence", "fill", "silence", "cut"],
                "{confirmed:?} snapshot {snapshot}"
            );
            assert_eq!(r.default_option, "keep");
            assert_eq!(r.resolved.as_deref(), confirmed);
            let ks = r.option("keep_silence").unwrap();
            assert_eq!(
                ks.items.last(),
                Some(&EdlItem::Silence {
                    out_start: 1042 * N,
                    len: 58 * N,
                })
            );
            // Choosing it gives the reference length, the dub's end kept.
            p.apply(
                Op::ResolveReview {
                    item: 1,
                    option: "keep_silence".into(),
                    track: None,
                },
                Actor::User,
                None,
            )
            .unwrap();
            let e = p.state().edl(None).unwrap();
            assert_eq!(e.out_len(), 1100 * N);
            assert_eq!(e.items.back().unwrap().kind(), "silence");
        }
    }
}

/// A QC keep is stored with its piece in one node, replaced by a keep of
/// the same range, taken back, and undone like any other change.
#[test]
fn qc_keep_is_stored_and_undone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("k.dubfit");
    let mut p = Project::create(&path).unwrap();
    p.apply(sources(), Actor::User, None).unwrap();
    p.apply(accept(), Actor::Auto, None).unwrap();
    let fit = p.state().fit_id(None).unwrap();
    let keep = |reason: &str| QcKeep {
        check: "bed_level".into(),
        start: 0,
        end: 12 * N,
        reason: reason.into(),
    };
    let set = |k: QcKeep, remove: bool| Op::SetQcKeep {
        track: fit.clone(),
        keep: k,
        remove,
    };
    let keeps = |p: &Project| p.state().fits[&fit].qc_keeps.clone();
    let before = p.head();
    p.apply(set(keep("the song starts"), false), Actor::User, None)
        .unwrap();
    assert_eq!(keeps(&p), vec![keep("the song starts")]);
    p.apply(set(keep("a natural change"), false), Actor::User, None)
        .unwrap();
    assert_eq!(keeps(&p), vec![keep("a natural change")]);
    p.apply(set(keep(""), true), Actor::User, None).unwrap();
    assert!(keeps(&p).is_empty());
    assert!(p.apply(set(keep(""), true), Actor::User, None).is_err());
    p.undo().unwrap();
    assert_eq!(keeps(&p), vec![keep("a natural change")]);
    // Reopened, it is still there; undone to before, it is gone.
    drop(p);
    let mut p = Project::open(&path).unwrap();
    assert_eq!(keeps(&p).len(), 1);
    p.revert(before).unwrap();
    assert!(keeps(&p).is_empty());
}

fn file_facts(path: &std::path::Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        std::fs::read(path).unwrap(),
        std::fs::metadata(path).unwrap().modified().unwrap(),
    )
}

/// Opened read only, a project is read without a byte or a timestamp
/// changing and without `-wal` / `-shm` files; an older schema is
/// `OldFormat` and stays as it is; with a `-wal` beside it (open elsewhere)
/// its newest node is read through it.
#[test]
fn read_only_open_reads_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r o#1.dubfit");
    let mut p = Project::create(&path).unwrap();
    p.apply(sources(), Actor::User, None).unwrap();
    p.apply(accept(), Actor::Auto, Some("analysed")).unwrap();
    let state = p.state().clone();
    let head = p.head();
    drop(p);
    let side = |s: &str| {
        let mut x = path.as_os_str().to_owned();
        x.push(s);
        std::path::PathBuf::from(x)
    };
    assert!(!side("-wal").exists());
    let facts = file_facts(&path);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut r = Project::open_read_only(&path).unwrap();
    assert_eq!(r.head(), head);
    assert_eq!(r.state(), &state);
    assert!(r.apply(gain(-1.0), Actor::User, None).is_err(), "read only");
    drop(r);
    assert_eq!(file_facts(&path), facts);
    assert!(!side("-wal").exists() && !side("-shm").exists());

    // Open elsewhere: the newest node is in the WAL.
    let mut w = Project::open(&path).unwrap();
    let g = w.apply(gain(-4.0), Actor::User, None).unwrap();
    let r = Project::open_read_only(&path).unwrap();
    assert_eq!(r.head(), g);
    assert_eq!(fill_gain(&r), -4.0);
    drop(r);
    drop(w);

    // An older schema: not migrated, not touched.
    let old = dir.path().join("old.dubfit");
    drop(Project::create(&old).unwrap());
    {
        let c = rusqlite::Connection::open(&old).unwrap();
        c.execute("UPDATE meta SET value='2' WHERE key='schema'", [])
            .unwrap();
    }
    let facts = file_facts(&old);
    match Project::open_read_only(&old) {
        Err(ProjectError::OldFormat(v)) => assert_eq!(v, "2"),
        r => panic!("{:?}", r.map(|p| p.head())),
    }
    assert_eq!(file_facts(&old), facts);
}
