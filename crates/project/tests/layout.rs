//! Sources, pool, layout ops, multi-fit ops and the schema-2 → 3
//! migration of a legacy single-dub project file.

use edl::{Edl, EdlItem, EdlOp};
use project::*;

fn stream(
    index: u32,
    kind: StreamKind,
    codec: &str,
    lang: &str,
    title: Option<&str>,
) -> PoolStream {
    PoolStream {
        index,
        kind,
        codec: codec.into(),
        lang: lang.into(),
        title: title.map(str::to_string),
        default: false,
        forced: false,
        commentary: false,
        channels: (kind == StreamKind::Audio).then_some(2),
        sample_rate: (kind == StreamKind::Audio).then_some(48_000),
        bitrate_kbps: None,
        delay_ms: 0.0,
        width_height: None,
        fps: None,
        mkv_id: Some(index),
        profile: None,
        lang_guess: None,
    }
}

fn base() -> SourceEntry {
    SourceEntry {
        id: 0,
        path: "/m/base.mkv".into(),
        kind: SourceKind::Container,
        streams: Some(vec![
            stream(0, StreamKind::Video, "hevc", "und", None),
            stream(
                1,
                StreamKind::Audio,
                "aac",
                "ukr",
                Some("Ukrainian | AAC | 2.0"),
            ),
            stream(2, StreamKind::Audio, "aac", "eng", None),
            stream(3, StreamKind::Audio, "aac", "jpn", None),
            stream(
                4,
                StreamKind::Subtitles,
                "ass",
                "eng",
                Some("English | Full"),
            ),
        ]),
        attachments: vec![],
        chapters: 5,
        duration_secs: Some(1420.0),
    }
}

fn dub(id: u32, path: &str) -> SourceEntry {
    SourceEntry {
        id,
        path: path.into(),
        kind: SourceKind::Container,
        streams: Some(vec![
            stream(0, StreamKind::Video, "h264", "jpn", None),
            stream(1, StreamKind::Audio, "aac", "ukr", None),
            stream(2, StreamKind::Subtitles, "ass", "ukr", None),
        ]),
        attachments: vec![],
        chapters: 0,
        duration_secs: Some(1421.0),
    }
}

fn edl(n: i64) -> Edl {
    let mut e = Edl::new(48_000, 1024, 2);
    e.items.push_back(EdlItem::Dub {
        out_start: 0,
        dub_start: 1024,
        len: n * 1024,
        speed: None,
    });
    e
}

fn accept(track: &str, n: i64) -> Op {
    Op::AcceptAnalysis {
        analysis: Analysis {
            matchmap_key: format!("mm-{track}"),
            summary: String::new(),
            residuals: vec![],
            notes: vec![],
            ref_container_delay_secs: 0.02,
            drift: None,
            pauses: vec![],
            ends: None,
            predicted: None,
        },
        edl: edl(n),
        review: vec![],
        track: Some(track.into()),
    }
}

#[test]
fn pool_layout_and_multi_fit_ops() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Project::create(&dir.path().join("l.dubfit")).unwrap();
    p.apply(Op::AddSource { source: base() }, Actor::User, None)
        .unwrap();
    assert_eq!(p.state().base, Some(0));
    assert_eq!(p.state().default_reference(None).as_deref(), Some("0:3"));
    assert_eq!(
        p.state().default_reference(Some("eng")).as_deref(),
        Some("0:2")
    );
    p.apply(
        Op::AddSource {
            source: dub(1, "/m/dub1.mkv"),
        },
        Actor::User,
        None,
    )
    .unwrap();
    p.apply(
        Op::AddSource {
            source: dub(2, "/m/dub2.mkv"),
        },
        Actor::User,
        None,
    )
    .unwrap();
    // Duplicate id refused.
    assert!(
        p.apply(
            Op::AddSource {
                source: dub(2, "/m/x.mkv")
            },
            Actor::User,
            None
        )
        .is_err()
    );
    let inc = |t: &str, tr: Treatment, k: StreamKind, lang: &str, reference: Option<&str>| {
        Op::IncludeTrack {
            entry: OutputTrack::new(t.into(), tr, k, lang),
            at: None,
            reference: reference.map(str::to_string),
        }
    };
    p.apply(
        Op::Batch {
            ops: vec![
                inc(
                    "0:0",
                    Treatment::PassThrough,
                    StreamKind::Video,
                    "und",
                    None,
                ),
                inc("1:1", Treatment::Fit, StreamKind::Audio, "ukr", None),
                // The second dub is fitted against the first one.
                inc("2:1", Treatment::Fit, StreamKind::Audio, "ukr", Some("1:1")),
                inc(
                    "0:3",
                    Treatment::PassThrough,
                    StreamKind::Audio,
                    "jpn",
                    None,
                ),
                inc(
                    "1:2",
                    Treatment::SubSync,
                    StreamKind::Subtitles,
                    "ukr",
                    None,
                ),
            ],
        },
        Actor::User,
        None,
    )
    .unwrap();
    let st = p.state();
    assert_eq!(st.layout.len(), 5);
    assert_eq!(st.fits["1:1"].reference, "0:3");
    assert_eq!(st.fits["2:1"].reference, "1:1");
    assert_eq!(st.sub_syncs["1:2"].method, SubSyncMethod::Auto);
    assert_eq!(st.default_fit_id().as_deref(), Some("1:1"));
    let fs = st.fit_sources("2:1").unwrap();
    assert_eq!(fs.base, std::path::Path::new("/m/base.mkv"));
    assert_eq!(fs.reference.path, std::path::Path::new("/m/dub1.mkv"));
    assert_eq!(fs.dub.stream, "1");
    // Unknown pool track / twice / self-reference are refused.
    assert!(
        p.apply(
            inc("0:9", Treatment::PassThrough, StreamKind::Audio, "x", None),
            Actor::User,
            None
        )
        .is_err()
    );
    assert!(
        p.apply(
            inc(
                "0:3",
                Treatment::PassThrough,
                StreamKind::Audio,
                "jpn",
                None
            ),
            Actor::User,
            None
        )
        .is_err()
    );
    assert!(
        p.apply(
            Op::SetReference {
                track: "1:1".into(),
                reference: "1:1".into()
            },
            Actor::User,
            None
        )
        .is_err()
    );

    // Each fit has its own analysis and edits.
    p.apply(accept("1:1", 100), Actor::Auto, None).unwrap();
    p.apply(accept("2:1", 200), Actor::Auto, None).unwrap();
    p.apply(
        Op::Edit {
            edit: EdlOp::Split { at: 50 * 1024 },
            track: Some("2:1".into()),
        },
        Actor::User,
        None,
    )
    .unwrap();
    assert_eq!(p.state().edl(Some("1:1")).unwrap().items.len(), 1);
    assert_eq!(p.state().edl(Some("2:1")).unwrap().items.len(), 2);
    // A track-less (legacy) edit goes to the default fit.
    p.apply(
        Op::Edit {
            edit: EdlOp::Split { at: 10 * 1024 },
            track: None,
        },
        Actor::User,
        None,
    )
    .unwrap();
    assert_eq!(p.state().edl(None).unwrap().items.len(), 2);
    assert!(
        p.apply(
            Op::Edit {
                edit: EdlOp::Split { at: 1024 },
                track: Some("0:3".into())
            },
            Actor::User,
            None
        )
        .is_err()
    );

    // Layout edits.
    p.apply(
        Op::MoveTrack {
            track: "0:3".into(),
            to: 1,
        },
        Actor::User,
        None,
    )
    .unwrap();
    let order: Vec<String> = p.state().layout.iter().map(|t| t.track.clone()).collect();
    assert_eq!(order, ["0:0", "0:3", "1:1", "2:1", "1:2"]);
    p.apply(
        Op::SetTrackProps {
            track: "1:1".into(),
            props: TrackProps {
                default: Some(true),
                vo_type: Some(Some("MVO".into())),
                source_label: Some(Some("StudioA".into())),
                ..Default::default()
            },
        },
        Actor::User,
        None,
    )
    .unwrap();
    let t = p.state().output_track("1:1").unwrap().clone();
    assert!(t.default);
    assert_eq!(t.vo_type.as_deref(), Some("MVO"));
    // Strip keeps the fit work; ticking again restores it.
    p.apply(
        Op::ExcludeTrack {
            track: "2:1".into(),
        },
        Actor::User,
        None,
    )
    .unwrap();
    assert!(p.state().fits.contains_key("2:1"));
    assert_eq!(p.state().active_fit_ids(), vec!["1:1".to_string()]);
    p.apply(
        inc("2:1", Treatment::Fit, StreamKind::Audio, "ukr", None),
        Actor::User,
        None,
    )
    .unwrap();
    assert_eq!(p.state().edl(Some("2:1")).unwrap().items.len(), 2);
    // Changing the reference drops the analysis.
    p.apply(
        Op::SetReference {
            track: "2:1".into(),
            reference: "0:3".into(),
        },
        Actor::User,
        None,
    )
    .unwrap();
    assert!(p.state().fits["2:1"].edl.is_none());
    // Sub sync method + result.
    p.apply(
        Op::SetSubSync {
            track: "1:2".into(),
            method: SubSyncMethod::Follow { fit: "1:1".into() },
        },
        Actor::User,
        None,
    )
    .unwrap();
    p.apply(
        Op::AcceptSubSync {
            track: "1:2".into(),
            result: SubSyncResult {
                method: "follow".into(),
                reference: Some("1:1".into()),
                pieces: vec![MapPiece {
                    src_start: 0.0,
                    src_end: 100.0,
                    out_start: 0.5,
                    scale: 1.0,
                }],
                confidence_before: None,
                confidence_after: None,
                cues: 3,
                notes: vec![],
                review: vec![],
            },
        },
        Actor::Auto,
        None,
    )
    .unwrap();
    assert_eq!(
        p.state().sub_syncs["1:2"]
            .result
            .as_ref()
            .unwrap()
            .pieces
            .len(),
        1
    );
    p.apply(
        Op::SetChapters {
            chapters: ChapterChoice::None,
        },
        Actor::User,
        None,
    )
    .unwrap();
    // Removing a source drops its tracks and the fits that reference it.
    p.apply(Op::RemoveSource { id: 1 }, Actor::User, None)
        .unwrap();
    let st = p.state();
    assert!(st.layout.iter().all(|t| !t.track.starts_with("1:")));
    assert!(!st.fits.contains_key("1:1"));
    assert!(!st.sub_syncs.contains_key("1:2"));
    // Undo goes back through every layout op.
    let state = p.state().clone();
    p.undo().unwrap();
    assert!(p.state().fits.contains_key("1:1"));
    p.redo().unwrap();
    assert_eq!(p.state(), &state);
}

/// A schema-2 project file: old op JSON (no `track`), old
/// snapshots of the single-dub state.
#[test]
fn legacy_schema_2_project_migrates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.dubfit");
    drop(Project::create(&path).unwrap());
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        let old_state = r#"{"settings":{"video_tools":null,"tools_dir":null,"bridges":null,"threads":null,"encoder":null},"sources":null,"analysis":null,"edl":null,"review":[]}"#;
        c.execute("UPDATE meta SET value='2' WHERE key='schema'", [])
            .unwrap();
        c.execute(
            "UPDATE snapshots SET state_blob=?1 WHERE node_id=1",
            [old_state.as_bytes()],
        )
        .unwrap();
        let ops = [
            r#"{"op":"set_settings","settings":{"video_tools":"/opt/tools","tools_dir":null,"bridges":null,"threads":2,"encoder":"fake"}}"#.to_string(),
            r#"{"op":"set_sources","sources":{"base":"/m/base.mkv","reference":{"path":"/m/base.mkv","stream":"jpn"},"dub":{"path":"/m/dub.mkv","stream":""}}}"#.to_string(),
            format!(
                r#"{{"op":"accept_analysis","analysis":{{"matchmap_key":"mm","summary":"s","residuals":[],"notes":[],"ref_container_delay_secs":0.02}},"edl":{},"review":[]}}"#,
                serde_json::to_string(&edl(100)).unwrap()
            ),
            r#"{"op":"edit","edit":{"op":"split","at":10240}}"#.to_string(),
        ];
        for (i, op) in ops.iter().enumerate() {
            let id = i as i64 + 2;
            c.execute(
                "INSERT INTO history_nodes(id, parent, op_json, actor, ts, label, depth) VALUES (?1, ?2, ?3, 'user', 0, NULL, ?4)",
                rusqlite::params![id, id - 1, op, id - 1],
            )
            .unwrap();
        }
        // An old-format snapshot in the middle (must be dropped).
        c.execute(
            "INSERT INTO snapshots(node_id, state_blob) VALUES (3, ?1)",
            [old_state.as_bytes()],
        )
        .unwrap();
        c.execute("UPDATE meta SET value='5' WHERE key='head'", [])
            .unwrap();
    }
    let mut p = Project::open(&path).unwrap();
    assert_eq!(
        p.meta("migrated_from_schema").unwrap().as_deref(),
        Some("2")
    );
    let st = p.state().clone();
    assert!(st.legacy_pending);
    assert_eq!(st.settings.threads, Some(2));
    assert_eq!(st.sources.len(), 2);
    assert_eq!(st.base, Some(0));
    assert_eq!(st.fits.keys().cloned().collect::<Vec<_>>(), ["1:"]);
    assert_eq!(st.fits["1:"].reference, "0:jpn");
    assert_eq!(st.edl(None).unwrap().items.len(), 2);
    // The probe-on-open migration (built by the core from probing).
    p.apply(
        Op::MigrateLegacy {
            sources: vec![base(), dub(1, "/m/dub.mkv")],
            renames: vec![("1:".into(), "1:1".into()), ("0:jpn".into(), "0:3".into())],
            add: vec![
                OutputTrack::new(
                    "0:0".into(),
                    Treatment::PassThrough,
                    StreamKind::Video,
                    "und",
                ),
                OutputTrack::new(
                    "0:3".into(),
                    Treatment::PassThrough,
                    StreamKind::Audio,
                    "jpn",
                ),
            ],
        },
        Actor::Auto,
        Some("schema migration"),
    )
    .unwrap();
    let st = p.state();
    assert!(!st.legacy_pending);
    assert_eq!(st.fits["1:1"].reference, "0:3");
    assert_eq!(st.edl(Some("1:1")).unwrap().items.len(), 2);
    let order: Vec<&str> = st.layout.iter().map(|t| t.track.as_str()).collect();
    assert_eq!(order, ["1:1", "0:0", "0:3"]);
    // Reopening replays the whole history to the same state.
    let state = st.clone();
    drop(p);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.state(), &state);
}

/// Adding fits and subtitle state needs little stack: `im`'s B-tree moved
/// whole nodes of 64 values on the stack, and with an 800-byte `Fit` one
/// insert took over 2 MB in a debug build (the MCP tests overflowed a
/// 2 MiB thread). The values are behind an `Arc` now.
#[test]
fn adding_fits_needs_little_stack() {
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| {
            let mut st = ProjectState::default();
            for i in 0..200 {
                let t = format!("{i}:1");
                st.fits.insert(t.clone(), Fit::new("0:1".into()).into());
                st.sub_syncs
                    .insert(t.clone(), SubSync::new(SubSyncMethod::Auto).into());
                st.sub_ads.insert(t, SubAds::default().into());
            }
            let mut copy = st.clone();
            std::sync::Arc::make_mut(copy.fits.get_mut("7:1").unwrap()).reference = "0:2".into();
            assert_eq!(st.fits["7:1"].reference, "0:1");
            assert_eq!(copy.fits["7:1"].reference, "0:2");
            assert_eq!(copy.fits.len(), 200);
        })
        .unwrap()
        .join()
        .unwrap();
}
