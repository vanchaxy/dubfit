//! The rules validator on synthetic `mkvmerge -J` descriptions, and the
//! mkvmerge command builder.

use std::path::{Path, PathBuf};

use mux::*;
use serde_json::{Value, json};

struct T {
    kind: &'static str,
    codec: &'static str,
    codec_id: &'static str,
    lang: &'static str,
    name: Option<&'static str>,
    default: bool,
    forced: bool,
    channels: u16,
    bps: Option<u64>,
}

fn audio(
    codec: &'static str,
    lang: &'static str,
    name: &'static str,
    default: bool,
    ch: u16,
    bps: u64,
) -> T {
    T {
        kind: "audio",
        codec,
        codec_id: match codec {
            "AAC" => "A_AAC",
            "AC-3" => "A_AC3",
            "E-AC-3" => "A_EAC3",
            "TrueHD" => "A_TRUEHD",
            "FLAC" => "A_FLAC",
            _ => "A_DTS",
        },
        lang,
        name: Some(name),
        default,
        forced: false,
        channels: ch,
        bps: Some(bps),
    }
}

fn sub(lang: &'static str, name: &'static str, default: bool, forced: bool) -> T {
    T {
        kind: "subtitles",
        codec: "SubStationAlpha",
        codec_id: "S_TEXT/ASS",
        lang,
        name: Some(name),
        default,
        forced,
        channels: 0,
        bps: None,
    }
}

fn file(path: &str, title: &str, tracks: Vec<T>, attachments: Value) -> MkvFile {
    let mut ts = vec![
        json!({"id": 0, "type": "video", "codec": "HEVC/H.265/MPEG-H",
        "properties": {"codec_id": "V_MPEGH/ISO/HEVC", "language": "und", "default_track": true,
        "forced_track": false, "tag_bps": "3000000", "tag__statistics_tags": "BPS",
        "pixel_dimensions": "1920x1080"}}),
    ];
    for (i, t) in tracks.iter().enumerate() {
        let mut p = json!({"codec_id": t.codec_id, "language": t.lang, "default_track": t.default,
            "forced_track": t.forced});
        if let Some(n) = t.name {
            p["track_name"] = json!(n);
        }
        if t.kind == "audio" {
            p["audio_channels"] = json!(t.channels);
            p["tag__statistics_tags"] = json!("BPS DURATION");
        }
        if let Some(b) = t.bps {
            p["tag_bps"] = json!(b.to_string());
        }
        ts.push(json!({"id": i + 1, "type": t.kind, "codec": t.codec, "properties": p}));
    }
    let j = json!({"container": {"type": "Matroska", "properties": {"title": title}},
        "tracks": ts, "attachments": attachments, "chapters": [{"num_entries": 5}], "global_tags": []});
    parse_identify(&j.to_string(), Path::new(path)).unwrap()
}

fn show_release(ep: u32) -> ReleaseName {
    ReleaseName {
        name: "Owl's Example Show".into(),
        season: Some(1),
        episode: Some(ep),
        year: 2012,
        kind: "BDRip".into(),
        resolution: "1080p".into(),
        vcodec: Some("x265".into()),
        ..Default::default()
    }
}

fn ctx(ep: u32) -> RulesContext {
    RulesContext {
        original_lang: Some("jpn".into()),
        release: Some(show_release(ep)),
        fitted_audio: vec![1],
        is_remux: false,
    }
}

fn good(ep: u32) -> MkvFile {
    file(
        &format!("/out/{}", show_release(ep).file_name("mkv")),
        &format!("S01E{ep:02}"),
        vec![
            audio(
                "AAC",
                "ukr",
                "Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA",
                true,
                2,
                211_800,
            ),
            audio(
                "AAC",
                "jpn",
                "Japanese | AAC | 2.0 | 116 kbps",
                false,
                2,
                116_300,
            ),
            sub("ukr", "Ukrainian | Forced", true, true),
            sub("eng", "English | Forced", false, false),
            sub("eng", "English | Full", false, false),
        ],
        json!([{"id": 1, "content_type": "application/x-truetype-font", "file_name": "a.ttf", "size": 10}]),
    )
}

fn messages(r: &Report) -> String {
    r.describe()
}

#[test]
fn a_correct_episode_passes() {
    let r = validate(&good(1), &ctx(1));
    println!("{}", r.describe());
    assert!(r.passes());
    assert!(
        r.findings.iter().all(|f| f.severity < Severity::Warn),
        "{}",
        messages(&r)
    );
}

#[test]
fn order_and_flags() {
    // Japanese first, both Default, Forced on audio.
    let mut f = good(1);
    f.tracks.swap(1, 2);
    f.tracks[1].default = true;
    f.tracks[2].forced = true;
    let r = validate(&f, &ctx(1));
    let m = messages(&r);
    assert!(m.contains("not Ukrainian"), "{m}");
    assert!(m.contains("first audio track only"), "{m}");
    assert!(m.contains("never set on audio"), "{m}");
    // English before Ukrainian subtitles; Default on English Full.
    let mut f = good(1);
    f.tracks.swap(3, 5);
    f.tracks[3].default = true;
    let m = messages(&validate(&f, &ctx(1)));
    assert!(m.contains("subtitle order"), "{m}");
    assert!(m.contains("first Ukrainian Forced"), "{m}");
    // Voice-type order within Ukrainian: SVO before DUB.
    let f = file(
        &format!("/out/{}", show_release(1).file_name("mkv")),
        "S01E01",
        vec![
            audio(
                "AAC",
                "ukr",
                "Ukrainian | AAC | 2.0 | 212 kbps | SVO | Cool",
                true,
                2,
                212_000,
            ),
            audio(
                "AAC",
                "ukr",
                "Ukrainian | AAC | 2.0 | 212 kbps | DUB | Netflix",
                false,
                2,
                212_000,
            ),
        ],
        json!([]),
    );
    let m = messages(&validate(&f, &ctx(1)));
    assert!(m.contains("DUB → MVO → DVO → SVO"), "{m}");
}

#[test]
fn codecs_and_compatibility_tracks() {
    let f = file(
        "/out/x.mkv",
        "",
        vec![
            audio(
                "TrueHD",
                "ukr",
                "Ukrainian | TrueHD | 5.1 | 3000 kbps | DUB | Blu-ray",
                true,
                6,
                3_000_000,
            ),
            audio(
                "FLAC",
                "ukr",
                "Ukrainian | FLAC | 5.1 | 2000 kbps | MVO | TV",
                false,
                6,
                2_000_000,
            ),
            audio(
                "AAC",
                "ukr",
                "Ukrainian | AAC | 5.1 | 384 kbps | SVO | Web",
                false,
                6,
                384_000,
            ),
        ],
        json!([{"id": 1, "content_type": "image/jpeg", "file_name": "poster.jpg", "size": 10}]),
    );
    let mut c = ctx(1);
    c.release = None;
    c.fitted_audio = vec![3];
    let m = messages(&validate(&f, &c));
    assert!(m.contains("compatibility track"), "{m}");
    assert!(m.contains("multichannel FLAC"), "{m}");
    assert!(m.contains("AAC above 2.0"), "{m}");
    assert!(m.contains("junk attachment 'poster.jpg'"), "{m}");
    // With the compatibility track it passes the compat rule.
    let f = file(
        "/out/x.mkv",
        "",
        vec![
            audio(
                "TrueHD",
                "ukr",
                "Ukrainian | TrueHD | 5.1 | 3000 kbps | DUB | Blu-ray",
                true,
                6,
                3_000_000,
            ),
            audio(
                "AC-3",
                "ukr",
                "Ukrainian | AC-3 | 5.1 | 640 kbps | DUB | Blu-ray",
                false,
                6,
                640_000,
            ),
        ],
        json!([]),
    );
    let r = validate(&f, &c);
    assert!(r.passes(), "{}", r.describe());
}

#[test]
fn titles_must_match_the_stream() {
    let mut f = good(1);
    f.tracks[1].bps = Some(320_000);
    f.tracks[1].channels = Some(6);
    let m = messages(&validate(&f, &ctx(1)));
    assert!(
        m.contains("bitrate 212 kbps but the stream averages 320"),
        "{m}"
    );
    assert!(m.contains("channels '2.0' but the stream is 5.1"), "{m}");
    let mut f = good(1);
    f.tracks[1].has_statistics = false;
    let m = messages(&validate(&f, &ctx(1)));
    assert!(m.contains("statistics"), "{m}");
}

#[test]
fn mkv_title_and_season_rules() {
    let mut f = good(2);
    f.title = Some("Owl's Example Show".into());
    let m = messages(&validate(&f, &ctx(2)));
    assert!(m.contains("series MKV Title"), "{m}");
    let ok = validate(&good(2), &ctx(2));
    assert!(ok.passes(), "{}", ok.describe());
    // Same title on every episode.
    let mut a = good(1);
    let mut b = good(2);
    a.title = Some("Example Show".into());
    b.title = Some("Example Show".into());
    let s = validate_season(&[(a, Some(show_release(1))), (b, Some(show_release(2)))]);
    assert!(s.iter().any(|f| f.message.contains("repeats")), "{s:?}");
    // Different schemes and folders.
    let mut r2 = show_release(2);
    r2.vcodec = Some("x264".into());
    let mut b = good(2);
    b.path = PathBuf::from("/other/x.mkv");
    let s = validate_season(&[(good(1), Some(show_release(1))), (b, Some(r2))]);
    assert!(
        s.iter().any(|f| f.message.contains("naming schemes")),
        "{s:?}"
    );
    assert!(s.iter().any(|f| f.message.contains("flat folder")), "{s:?}");
    assert!(
        validate_season(&[
            (good(1), Some(show_release(1))),
            (good(2), Some(show_release(2)))
        ])
        .is_empty()
    );
    // Wrong file name.
    let mut f = good(1);
    f.path = PathBuf::from("/out/Owl's.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv");
    let m = messages(&validate(&f, &ctx(1)));
    assert!(m.contains("should be 'Owls.Example"), "{m}");
}

#[test]
fn builder_arguments() {
    let spec = MuxSpec {
        output: PathBuf::from("/tmp/out.mkv"),
        title: Some("S01E01".into()),
        inputs: vec![
            MuxInput {
                path: PathBuf::from("/tmp/base.mkv"),
                tracks: vec![
                    MuxTrack {
                        id: 0,
                        kind: TrackKind::Video,
                        lang: "und".into(),
                        name: None,
                        default: true,
                        forced: false,
                        commentary: false,
                        sync_ms: None,
                    },
                    MuxTrack {
                        id: 3,
                        kind: TrackKind::Audio,
                        lang: "jpn".into(),
                        name: Some("Japanese | AAC | 2.0 | 116 kbps".into()),
                        default: false,
                        forced: false,
                        commentary: false,
                        sync_ms: None,
                    },
                ],
                chapters: true,
                attachments: Attachments::Ids(vec![1, 2]),
                global_tags: true,
                track_tags_off: vec![],
                track_tags: vec![],
            },
            MuxInput {
                path: PathBuf::from("/tmp/dub.aac"),
                tracks: vec![MuxTrack {
                    id: 0,
                    kind: TrackKind::Audio,
                    lang: "ukr".into(),
                    name: Some("Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA".into()),
                    default: true,
                    forced: false,
                    commentary: false,
                    sync_ms: Some(20),
                }],
                chapters: false,
                attachments: Attachments::None,
                global_tags: false,
                track_tags_off: vec![],
                track_tags: vec![],
            },
        ],
        order: vec![(0, 0), (1, 0), (0, 3)],
        global_tags: None,
        chapters: None,
        attach: vec![],
    };
    let tools = tools::Tools::new(tools::ToolSettings::default());
    let args: Vec<String> = spec
        .args()
        .unwrap()
        .iter()
        .map(|a| match a {
            tools::Arg::Str(s) => s.to_string_lossy().into_owned(),
            tools::Arg::Path(p) => p.display().to_string(),
            tools::Arg::PrefixedPath(x, p) => format!("{x}{}", p.display()),
        })
        .collect();
    let s = args.join(" ");
    println!("{s}");
    assert!(s.starts_with("-o /tmp/out.mkv --title S01E01 --video-tracks 0 --audio-tracks 3 --no-subtitles --attachments 1,2"));
    assert!(s.contains("--sync 0:20 /tmp/dub.aac"));
    assert!(s.contains(
        "--no-video --audio-tracks 0 --no-subtitles --no-chapters --no-global-tags --no-attachments"
    ));
    assert!(s.ends_with("--track-order 0:0,1:0,0:3"));
    let _ = tools;
    let mut bad = spec.clone();
    bad.order.pop();
    assert!(bad.args().is_err());
}

/// Covers are not junk; other attachments still are.
#[test]
fn covers_are_not_junk() {
    use mux::MkvAttachment;
    let a = |name: &str, mime: &str| MkvAttachment {
        id: 1,
        content_type: mime.into(),
        file_name: name.into(),
        size: 10,
    };
    assert!(!a("cover.jpg", "image/jpeg").is_junk());
    assert!(!a("cover_land.png", "image/png").is_junk());
    assert!(!a("small_cover.jpg", "image/jpeg").is_junk());
    assert!(!a("Font.ttf", "font/ttf").is_junk());
    assert!(a("poster.jpg", "image/jpeg").is_junk());
    assert!(a("cover.jpg", "text/plain").is_junk());
    assert!(a("info.txt", "text/plain").is_junk());
}

/// The codec list of pages/4 §5.1: Opus allowed, MP3 only on auxiliary tracks,
/// PCM only in untouched disc images, other unlisted codecs only untouched.
#[test]
fn audio_codecs_follow_pages4_5_1() {
    let f = file(
        "/out/x.mkv",
        "",
        vec![
            audio(
                "Opus",
                "ukr",
                "Ukrainian | Opus | 2.0 | 128 kbps | DUB | Web",
                true,
                2,
                128_000,
            ),
            audio(
                "MP3",
                "ukr",
                "Ukrainian | MP3 | 2.0 | 192 kbps | MVO | TV",
                false,
                2,
                192_000,
            ),
            audio(
                "MP3",
                "ukr",
                "Ukrainian | MP3 | 2.0 | 128 kbps | Commentary by Автор",
                false,
                2,
                128_000,
            ),
            audio(
                "MP2",
                "jpn",
                "Japanese | MP2 | 2.0 | 256 kbps",
                false,
                2,
                256_000,
            ),
            audio(
                "Vorbis",
                "ukr",
                "Ukrainian | Vorbis | 2.0 | 160 kbps | SVO | Web",
                false,
                2,
                160_000,
            ),
            audio(
                "PCM",
                "jpn",
                "Japanese | PCM | 2.0 | 1536 kbps",
                false,
                2,
                1_536_000,
            ),
        ],
        json!([]),
    );
    let mut c = ctx(1);
    c.release = None;
    c.fitted_audio = vec![1, 2, 5];
    let r = validate(&f, &c);
    let on = |id: u32| -> Vec<&Finding> {
        r.findings
            .iter()
            .filter(|x| x.track == Some(id) && x.rule == "pages/4 §5.1")
            .collect()
    };
    assert!(on(1).is_empty(), "Opus is allowed: {:?}", on(1));
    assert!(
        on(2)
            .iter()
            .any(|x| x.severity == Severity::Error && x.message.contains("MP3")),
        "{:?}",
        on(2)
    );
    assert!(on(3).is_empty(), "MP3 commentary is allowed: {:?}", on(3));
    assert!(
        on(4)
            .iter()
            .any(|x| x.severity == Severity::Warn && x.message.contains("MP2")),
        "{:?}",
        on(4)
    );
    assert!(
        on(5)
            .iter()
            .any(|x| x.severity == Severity::Error && x.message.contains("Vorbis")),
        "{:?}",
        on(5)
    );
    assert!(
        on(6)
            .iter()
            .any(|x| x.severity == Severity::Error && x.message.contains("PCM")),
        "{:?}",
        on(6)
    );
    // In an untouched disc image a kept PCM track is fine.
    c.release = Some(ReleaseName {
        kind: name::DISC_IMAGE.into(),
        ..show_release(1)
    });
    let r = validate(&f, &c);
    assert!(
        !r.findings
            .iter()
            .any(|x| x.track == Some(6) && x.rule == "pages/4 §5.1"),
        "{}",
        r.describe()
    );
}
