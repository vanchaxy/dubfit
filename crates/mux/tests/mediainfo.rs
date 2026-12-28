//! MediaInfo JSON: the parsed view, the formats MediaInfo tells apart
//! (JOC, Atmos, HE-AAC, DTS:X), HDR detection for naming, the cross-check
//! against titles and names, and title bitrates from statistics tags.

use std::path::Path;

use mux::mediainfo::{self, MediaInfo};
use mux::name::{Form, ReleaseName};
use mux::{Severity, parse_identify};
use serde_json::{Value, json};

/// A MediaInfo JSON document from track objects (General first).
fn doc(tracks: Vec<Value>) -> String {
    let mut all = vec![
        json!({"@type": "General", "FileSize": "500000000", "Duration": "1400.000",
        "OverallBitRate": "2847000", "Movie": "S01E01"}),
    ];
    all.extend(tracks);
    json!({"creatingLibrary": {"name": "MediaInfoLib", "version": "26.01"},
        "media": {"@ref": "x.mkv", "track": all}})
    .to_string()
}

fn video(extra: Value) -> Value {
    let mut v = json!({"@type": "Video", "StreamOrder": "0", "ID": "1", "Format": "HEVC",
        "Format_Profile": "Main 10", "Width": "1920", "Height": "1080", "FrameRate": "23.976",
        "ScanType": "Progressive", "BitRate": "2400134", "Encoded_Library_Name": "x265",
        "Default": "Yes", "Forced": "No"});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn audio(order: u32, extra: Value) -> Value {
    let mut v = json!({"@type": "Audio", "StreamOrder": order.to_string(), "ID": (order + 1).to_string(),
        "Channels": "2", "Language": "uk", "Default": "No", "Forced": "No"});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn parse(tracks: Vec<Value>) -> MediaInfo {
    mediainfo::parse_json(&doc(tracks)).unwrap()
}

/// An episode as MediaInfo 26.01 reads it (trimmed).
fn sample() -> MediaInfo {
    parse(vec![
        video(json!({})),
        audio(
            1,
            json!({"Format": "AAC", "Format_AdditionalFeatures": "LC", "BitRate": "211800",
            "Title": "Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA", "Default": "Yes"}),
        ),
        audio(
            2,
            json!({"Format": "AAC", "Format_AdditionalFeatures": "LC", "BitRate": "115700",
            "Title": "Japanese | AAC | 2.0 | 116 kbps", "Language": "ja"}),
        ),
        json!({"@type": "Text", "StreamOrder": "3", "ID": "4", "Format": "ASS", "Title": "Ukrainian | Forced",
            "Language": "uk", "Default": "Yes", "Forced": "Yes"}),
        json!({"@type": "Menu"}),
    ])
}

/// The same file as mkvmerge -J reads it.
fn sample_mkv(titles: [&str; 2], bps: [u64; 2]) -> mux::MkvFile {
    let a = |id: u32, lang: &str, name: &str, bps: u64| {
        json!({"id": id, "type": "audio", "codec": "AAC", "properties": {"codec_id": "A_AAC",
            "language": lang, "track_name": name, "audio_channels": 2, "tag_bps": bps.to_string()}})
    };
    let j = json!({"container": {"type": "Matroska", "properties": {"title": "S01E01"}},
        "tracks": [
            {"id": 0, "type": "video", "codec": "HEVC", "properties": {"codec_id": "V_MPEGH/ISO/HEVC", "pixel_dimensions": "1920x1080"}},
            a(1, "ukr", titles[0], bps[0]),
            a(2, "jpn", titles[1], bps[1]),
            {"id": 3, "type": "subtitles", "codec": "SubStationAlpha", "properties": {"codec_id": "S_TEXT/ASS", "language": "ukr", "track_name": "Ukrainian | Forced"}},
        ], "attachments": [], "chapters": [{"num_entries": 5}], "global_tags": []});
    parse_identify(
        &j.to_string(),
        Path::new("Owls.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv"),
    )
    .unwrap()
}

#[test]
fn parses_the_summary() {
    let mi = sample();
    assert_eq!(mi.version.as_deref(), Some("26.01"));
    assert_eq!(mi.file_size, Some(500_000_000));
    let s = mediainfo::summary(&mi, &[]);
    assert_eq!(s.overall_kbps, Some(2847));
    assert!(s.chapters);
    assert_eq!(s.rows.len(), 4);
    assert_eq!(
        s.rows[0].detail.as_deref(),
        Some("1920×1080 · 23.976 fps · Main 10")
    );
    assert_eq!(s.rows[1].format, "AAC LC");
    assert_eq!(s.rows[1].channels.as_deref(), Some("2.0"));
    assert_eq!(s.rows[1].bitrate_kbps, Some(212));
    assert_eq!(s.rows[1].language.as_deref(), Some("Ukrainian"));
    assert!(s.rows[1].default);
    assert!(s.rows[3].forced);
    let v = mediainfo::video_facts(&mi).unwrap();
    assert_eq!(v.resolution.as_deref(), Some("1080p"));
    assert_eq!(v.hdr, None);
    assert_eq!(v.encoder.as_deref(), Some("x265"));
    assert_eq!(
        mediainfo::vcodec_for(Form::Rip, &v).map(|x| x.0).as_deref(),
        Some("x265")
    );
    assert_eq!(
        mediainfo::vcodec_for(Form::WebDl, &v)
            .map(|x| x.0)
            .as_deref(),
        Some("H.265")
    );
    assert_eq!(
        mediainfo::vcodec_for(Form::Remux, &v)
            .map(|x| x.0)
            .as_deref(),
        Some("HEVC")
    );
}

#[test]
fn formats_mkvmerge_cannot_tell_apart() {
    let fmt = |x: Value| parse(vec![audio(1, x)]).tracks[0].title_format();
    let f = |a: &str, b: Option<&str>, c: Option<&str>| {
        let mut v = json!({"Format": a});
        if let Some(b) = b {
            v["Format_AdditionalFeatures"] = json!(b);
        }
        if let Some(c) = c {
            v["Format_Commercial_IfAny"] = json!(c);
        }
        fmt(v)
    };
    let jo = f(
        "E-AC-3",
        Some("JOC"),
        Some("Dolby Digital Plus with Dolby Atmos"),
    );
    assert_eq!(jo.as_deref(), Some("E-AC-3 JOC"));
    assert_eq!(
        f("E-AC-3", None, Some("Dolby Digital Plus")).as_deref(),
        Some("E-AC-3")
    );
    assert_eq!(
        f(
            "MLP FBA",
            Some("16-ch"),
            Some("Dolby TrueHD with Dolby Atmos")
        )
        .as_deref(),
        Some("TrueHD Atmos")
    );
    assert_eq!(
        f("MLP FBA", None, Some("Dolby TrueHD")).as_deref(),
        Some("TrueHD")
    );
    assert_eq!(
        f("DTS", Some("XLL X"), Some("DTS:X")).as_deref(),
        Some("DTS:X")
    );
    assert_eq!(
        f("DTS", Some("XLL"), Some("DTS-HD Master Audio")).as_deref(),
        Some("DTS-HD MA")
    );
    assert_eq!(
        f("DTS", Some("XBR"), Some("DTS-HD High Resolution Audio")).as_deref(),
        Some("DTS-HD HRA")
    );
    assert_eq!(
        f("DTS", Some("ES Matrix"), Some("DTS-ES")).as_deref(),
        Some("DTS-ES")
    );
    assert_eq!(f("DTS", None, None).as_deref(), Some("DTS"));
    assert_eq!(f("AAC", Some("LC SBR"), None).as_deref(), Some("HE-AAC"));
    assert_eq!(f("AAC", Some("LC"), None).as_deref(), Some("AAC"));
}

#[test]
fn hdr_formats_for_the_name() {
    let hdr = |x: Value| mediainfo::video_facts(&parse(vec![video(x)])).unwrap();
    let pq = json!("PQ");
    let v = hdr(
        json!({"HDR_Format": "Dolby Vision / SMPTE ST 2094 App 4 / SMPTE ST 2086",
        "HDR_Format_Profile": "dvhe.08.06 / ", "HDR_Format_Compatibility": "HDR10+ Profile A / HDR10",
        "transfer_characteristics": pq}),
    );
    assert_eq!(v.hdr.as_deref(), Some("DV HDR10+"));
    assert!(v.hdr_reason.contains("profile 8"), "{}", v.hdr_reason);
    let v = hdr(
        json!({"HDR_Format": "Dolby Vision / SMPTE ST 2086", "HDR_Format_Profile": "dvhe.07.06 / ",
        "HDR_Format_Compatibility": "Blu-ray / HDR10", "transfer_characteristics": pq}),
    );
    assert_eq!(v.hdr.as_deref(), Some("DV HDR"));
    let v = hdr(json!({"HDR_Format": "Dolby Vision", "HDR_Format_Profile": "dvhe.05.06"}));
    assert_eq!(v.hdr.as_deref(), Some("DV"));
    let v = hdr(json!({"HDR_Format": "SMPTE ST 2094 App 4 / SMPTE ST 2086",
        "HDR_Format_Compatibility": "HDR10+ Profile B / HDR10", "transfer_characteristics": pq}));
    assert_eq!(v.hdr.as_deref(), Some("HDR10+"));
    let v = hdr(
        json!({"HDR_Format": "SMPTE ST 2086", "HDR_Format_Compatibility": "HDR10",
        "transfer_characteristics": pq, "MasteringDisplay_Luminance": "min: 0.0050 cd/m2, max: 1000 cd/m2"}),
    );
    assert_eq!(v.hdr.as_deref(), Some("HDR"));
    let v = hdr(json!({"transfer_characteristics": pq}));
    assert_eq!(v.hdr.as_deref(), Some("PQ10"));
    let v = hdr(json!({"transfer_characteristics": "HLG"}));
    assert_eq!(v.hdr.as_deref(), Some("HLG"));
    // Interlaced 1080 is 1080i; a cropped frame still 1080p; UHD 2160p.
    let v = hdr(json!({"ScanType": "Interlaced", "Format": "AVC"}));
    assert_eq!(v.resolution.as_deref(), Some("1080i"));
    let v = hdr(json!({"Height": "800"}));
    assert_eq!(v.resolution.as_deref(), Some("1080p"));
    let v = hdr(json!({"Width": "3840", "Height": "2160"}));
    assert_eq!(v.resolution.as_deref(), Some("2160p"));
}

#[test]
fn cross_check_against_titles_and_the_name() {
    let mi = sample();
    let file = sample_mkv(
        [
            "Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA",
            "Japanese | AAC | 2.0 | 116 kbps",
        ],
        [211_800, 115_700],
    );
    let rel = ReleaseName::parse_file_name(file.path.to_str().unwrap()).unwrap();
    let c = mediainfo::cross_check(&mi, &file, Some(&rel));
    assert!(c.is_empty(), "{c:?}");

    // Wrong family member, channels and bitrate: one finding each.
    let mi = parse(vec![
        video(json!({})),
        audio(
            1,
            json!({"Format": "E-AC-3", "Format_Commercial_IfAny": "Dolby Digital Plus",
            "Channels": "6", "BitRate": "640000"}),
        ),
        audio(
            2,
            json!({"Format": "AAC", "Format_AdditionalFeatures": "LC", "Channels": "2",
            "BitRate": "195000", "Language": "ja"}),
        ),
    ]);
    let mut file = sample_mkv(
        [
            "Ukrainian | E-AC-3 JOC | 5.1 | 640 kbps | DUB",
            "Japanese | AAC | 5.1 | 160 kbps",
        ],
        [640_000, 195_000],
    );
    file.tracks[1].codec = "E-AC-3".into();
    let c = mediainfo::cross_check(&mi, &file, Some(&rel));
    let msgs: Vec<&str> = c.iter().map(|f| f.message.as_str()).collect();
    assert!(
        msgs.iter().any(
            |m| m.contains("'E-AC-3 JOC', MediaInfo finds plain E-AC-3, no JOC")
                && m.contains("should read 'Ukrainian | E-AC-3 | 5.1 | 640 kbps | DUB'")
        ),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("'5.1', MediaInfo finds 2 channels")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("160 kbps, MediaInfo reads 195 kbps")),
        "{msgs:?}"
    );
    assert!(
        c.iter()
            .all(|f| f.severity == Severity::Error && f.rule == "MediaInfo")
    );
    assert_eq!(c[0].track, Some(1));

    // The name against the video: HDR and resolution.
    let rel = ReleaseName::parse("Show S01E01 2012 BDRip 2160p HDR x265").unwrap();
    let c = mediainfo::cross_check(&sample(), &file, Some(&rel));
    assert!(c.iter().any(|f| {
        f.message
            .contains("the name says 2160p, MediaInfo reads 1920×1080")
    }));
    assert!(c.iter().any(|f| {
        f.message
            .contains("the name says HDR, MediaInfo finds no HDR")
    }));
}

#[test]
fn title_bitrates_from_the_final_tags() {
    let file = sample_mkv(
        [
            "Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA",
            "Japanese | AAC | 2.0 | 116 kbps",
        ],
        [209_400, 115_700],
    );
    let r = mediainfo::retitles(&file);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].id, 1);
    assert_eq!((r[0].from_kbps, r[0].to_kbps), (212, 209));
    assert_eq!(
        r[0].title,
        "Ukrainian | AAC | 2.0 | 209 kbps | MVO | StudioA"
    );
    assert_eq!(
        mediainfo::retitle_words(&r).as_deref(),
        Some("Titles updated from the final file: Ukrainian MVO 212 → 209 kbps")
    );
    assert_eq!(mediainfo::retitle_words(&[]), None);
}

#[test]
fn text_view_names_only_the_file() {
    let t = "General\r\nComplete name                            : D:\\work\\out\\A.mkv\r\nFormat                                   : Matroska\r\n\r\n\r\n";
    assert_eq!(
        mediainfo::clean_text(t, "A.mkv"),
        "General\nComplete name                            : A.mkv\nFormat                                   : Matroska\n"
    );
}
