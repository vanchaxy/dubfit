//! Golden tests: every naming/title example from the utp rules (from
//! utp pages/33 and pages/40) round-trips through the generator, the
//! parser and the validator; the pages/33 "common mistakes" are caught.

use mux::name::{self, ReleaseName};
use mux::*;

#[test]
fn pages40_audio_titles_round_trip() {
    for s in [
        "Ukrainian | AC-3 | 2.0 | 192 kbps | MVO | ICTV | Студія «Пілот»",
        "English | E-AC-3 | 5.1 | 640 kbps",
        "English | AC-3 | 2.0 | 192 kbps | Commentary by John Carpenter",
        "Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA",
        "Japanese | AAC | 2.0 | 116 kbps",
        "Ukrainian | E-AC-3 | 5.1 | 1024 kbps | DUB | Netflix",
        "Ukrainian | DTS-HD MA | 5.1 | 3913 kbps | DUB | Blu-ray | Студія «Le Doyen»",
        "Ukrainian | TrueHD Atmos | 7.1 | 4500 kbps | DUB",
    ] {
        let t = AudioTitle::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert_eq!(t.to_string(), s);
    }
    let t = AudioTitle::parse("Ukrainian | AC-3 | 2.0 | 192 kbps | MVO | ICTV | Студія «Пілот»")
        .unwrap();
    assert_eq!(t.voice, Some(VoiceType::Mvo));
    assert_eq!(t.source.as_deref(), Some("ICTV"));
    assert_eq!(t.studio.as_deref(), Some("Студія «Пілот»"));
    let t = AudioTitle::parse("English | AC-3 | 2.0 | 192 kbps | Commentary by John Carpenter")
        .unwrap();
    assert_eq!(t.commentary.as_deref(), Some("John Carpenter"));
}

/// A Dolby frame of `size` bytes: the header fields as (bits, value), an
/// empty payload and valid CRCs.
fn dolby_frame(size: usize, fields: &[(u32, u32)]) -> Vec<u8> {
    let mut w = bitstream::bits::BitWriter::new();
    for &(n, v) in fields {
        w.put(n, v);
    }
    let mut frame = w.into_bytes();
    frame.resize(size, 0);
    bitstream::ac3::fix_crc(&mut frame).unwrap();
    frame
}

/// AC-3 2.0, 192 kbps, 48 kHz: sync, crc1, fscod, frmsizecod, bsid, bsmod,
/// acmod, dsurmod, lfeon, dialnorm.
fn ac3_20_192() -> Vec<u8> {
    dolby_frame(
        768,
        &[
            (16, 0x0B77),
            (16, 0),
            (2, 0),
            (6, 20),
            (5, 8),
            (3, 0),
            (3, 2),
            (2, 0),
            (1, 0),
            (5, 27),
        ],
    )
}

/// E-AC-3 5.1, 640 kbps, 48 kHz: sync, strmtyp, substreamid, frmsiz, fscod,
/// numblkscod, acmod, lfeon, bsid, dialnorm.
fn eac3_51_640() -> Vec<u8> {
    dolby_frame(
        2560,
        &[
            (16, 0x0B77),
            (2, 0),
            (3, 0),
            (11, 2560 / 2 - 1),
            (2, 0),
            (2, 3),
            (3, 7),
            (1, 1),
            (5, 16),
            (5, 27),
        ],
    )
}

#[test]
fn pages40_titles_are_generated_from_stream_facts() {
    let facts = StreamFacts {
        format: "AC-3".into(),
        channels: "2.0".into(),
        bitrate_kbps: Some(192),
    };
    let t = AudioTitle::new("ukr", &facts).with_voice(
        VoiceType::Mvo,
        Some("ICTV"),
        Some("Студія «Пілот»"),
    );
    assert_eq!(
        t.to_string(),
        "Ukrainian | AC-3 | 2.0 | 192 kbps | MVO | ICTV | Студія «Пілот»"
    );
    let o = AudioTitle::new(
        "eng",
        &StreamFacts {
            format: "E-AC-3".into(),
            channels: "5.1".into(),
            bitrate_kbps: Some(640),
        },
    );
    assert_eq!(o.to_string(), "English | E-AC-3 | 5.1 | 640 kbps");
    // A DTS dub retimed to E-AC-3 1024 gets the rendered stream's facts.
    let ix = bitstream::scan(&eac3_51_640().repeat(32)).unwrap();
    let f = StreamFacts::from_index(&ix).unwrap();
    assert_eq!((f.format.as_str(), f.channels.as_str()), ("E-AC-3", "5.1"));
    assert!((f.bitrate_kbps.unwrap() as i64 - 640).abs() <= 1, "{f:?}");
    let ix = bitstream::scan(&ac3_20_192().repeat(32)).unwrap();
    let f = StreamFacts::from_index(&ix).unwrap();
    assert_eq!(
        AudioTitle::new("ukr", &f)
            .with_voice(VoiceType::Mvo, Some("ICTV"), None)
            .to_string(),
        "Ukrainian | AC-3 | 2.0 | 192 kbps | MVO | ICTV"
    );
}

#[test]
fn pages40_subtitle_titles_round_trip() {
    for s in [
        "Ukrainian | Forced",
        "Ukrainian | Full",
        "Ukrainian | SDH",
        "English | Full",
        "Ukrainian | Full | Netflix | Переклад: Олена Петренко",
        "Ukrainian | Forced | Переклад: TranslatorA",
        "English | Commentary by John Carpenter",
    ] {
        let t = SubTitle::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert_eq!(t.to_string(), s);
    }
    assert!(SubTitle::parse("Ukrainian").is_err());
    assert!(SubTitle::parse("Ukrainian | Signs").is_err());
}

#[test]
fn bad_titles_are_rejected() {
    for s in [
        "Ukrainian|AC-3|2.0|192 kbps",
        "Ukrainian | AC3 | 2.0 | 192 kbps",
        "Українська | AC-3 | 2.0 | 192 kbps",
        "Ukrainian | AC-3 | stereo | 192 kbps",
        "Ukrainian | AC-3 | 2.0 | 192kbps | MVO",
    ] {
        assert!(AudioTitle::parse(s).is_err(), "{s} should be rejected");
    }
}

fn golden_names() -> Vec<(&'static str, &'static str)> {
    vec![
        // utp pages/33 (2026-07-29) "Приклади": real catalog names.
        (
            "Home Alone 1990 BDRemux 2160p HDR",
            "Home.Alone.1990.BDRemux.2160p.HDR.mkv",
        ),
        (
            "Die Hard 1988 BDRemux 2160p DV HDR10+",
            "Die.Hard.1988.BDRemux.2160p.DV.HDR10+.mkv",
        ),
        (
            "Fist of the North Star AKA Hokuto no Ken 1986 Theatrical Cut BDRemux 1080p",
            "Fist.of.the.North.Star.AKA.Hokuto.no.Ken.1986.Theatrical.Cut.BDRemux.1080p.mkv",
        ),
        (
            "Tenet 2020 IMAX BDRip 1080p x265-StarLord",
            "Tenet.2020.IMAX.BDRip.1080p.x265-StarLord.mkv",
        ),
        (
            "Vanity Fair 2004 Open Matte AMZN WEB-DL 1080p-SPiLNO",
            "Vanity.Fair.2004.Open.Matte.AMZN.WEB-DL.1080p-SPiLNO.mkv",
        ),
        (
            "Wonka 2023 REPACK BDRemux 2160p DV HDR",
            "Wonka.2023.REPACK.BDRemux.2160p.DV.HDR.mkv",
        ),
        (
            "Hitler: The Rise of Evil 2003 BDRemux 1080i DTS-HD MA 5.1",
            "Hitler.The.Rise.of.Evil.2003.BDRemux.1080i.DTS-HD.MA.5.1.mkv",
        ),
        (
            "72 Hours 2026 NF WEB-DL 2160p DV HDR10 DD+ 5.1 Atmos-HDM",
            "72.Hours.2026.NF.WEB-DL.2160p.DV.HDR10.DD+.5.1.Atmos-HDM.mkv",
        ),
        (
            "Helix S02 2015 BDRemux 1080p",
            "Helix.S02.2015.BDRemux.1080p.mkv",
        ),
        (
            "Cape Fear S01E09 2026 ATVP WEB-DL 2160p DV HDR10+-AMA",
            "Cape.Fear.S01E09.2026.ATVP.WEB-DL.2160p.DV.HDR10+-AMA.mkv",
        ),
        (
            "Home Before Dark S01 2020 WEBRip 2160p HDR",
            "Home.Before.Dark.S01.2020.WEBRip.2160p.HDR.mkv",
        ),
        // Region with the publisher (pages/33 "Region").
        (
            "Excalibur 1981 Arrow USA BDRemux 2160p",
            "Excalibur.1981.Arrow.USA.BDRemux.2160p.mkv",
        ),
        // ACodec examples (lossless / Atmos only).
        (
            "Example Film 2022 BDRemux 1080p AVC DTS-HD MA 5.1-Tag",
            "Example.Film.2022.BDRemux.1080p.AVC.DTS-HD.MA.5.1-Tag.mkv",
        ),
        (
            "Example Film 2022 AMZN WEB-DL 2160p DV HDR H.265 DD+ 5.1 Atmos-BTBN",
            "Example.Film.2022.AMZN.WEB-DL.2160p.DV.HDR.H.265.DD+.5.1.Atmos-BTBN.mkv",
        ),
        // An apostrophe in the name: dropped from the file name.
        (
            "Owl's Example Show S01E01 2012 BDRip 1080p x265",
            "Owls.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv",
        ),
        (
            "Owl's Example Show S01E02 2012 BDRip 1080p x265",
            "Owls.Example.Show.S01E02.2012.BDRip.1080p.x265.mkv",
        ),
        // A year inside the title; AKA; cut/repack/edition fields; season pack.
        (
            "Blade Runner 2049 2017 BDRemux 2160p HDR HEVC",
            "Blade.Runner.2049.2017.BDRemux.2160p.HDR.HEVC.mkv",
        ),
        (
            "Spirited Away AKA Sen to Chihiro no Kamikakushi 2001 BDRip 1080p x264",
            "Spirited.Away.AKA.Sen.to.Chihiro.no.Kamikakushi.2001.BDRip.1080p.x264.mkv",
        ),
        (
            "Aliens 1986 Theatrical Cut REPACK BDRemux 1080p AVC TrueHD 5.1-Tag",
            "Aliens.1986.Theatrical.Cut.REPACK.BDRemux.1080p.AVC.TrueHD.5.1-Tag.mkv",
        ),
        (
            "Shogun S01 2024 DSNP WEB-DL 2160p DV HDR H.265",
            "Shogun.S01.2024.DSNP.WEB-DL.2160p.DV.HDR.H.265.mkv",
        ),
        // The other values and forms pages/33 lists.
        (
            "The Office US S02E01 2005 PCOK WEB-DL 1080p H.264",
            "The.Office.US.S02E01.2005.PCOK.WEB-DL.1080p.H.264.mkv",
        ),
        (
            "Brazil 1985 Director's Cut Hybrid MAR PROPER2 Criterion BDRemux 1080p VC-1 LPCM 2.0",
            "Brazil.1985.Directors.Cut.Hybrid.MAR.PROPER2.Criterion.BDRemux.1080p.VC-1.LPCM.2.0.mkv",
        ),
        (
            "Avatar 2009 Extended Cut RERip2 3D BDRip 1080p x264 DTS-HD HRA 7.1 Atmos",
            "Avatar.2009.Extended.Cut.RERip2.3D.BDRip.1080p.x264.DTS-HD.HRA.7.1.Atmos.mkv",
        ),
        (
            "Dune 2021 GBR UHD Blu-ray 2160p DV HDR10+ HEVC TrueHD 7.1 Atmos",
            "Dune.2021.GBR.UHD.Blu-ray.2160p.DV.HDR10+.HEVC.TrueHD.7.1.Atmos.mkv",
        ),
        (
            "Gravity 2013 USA 3D Blu-ray 1080p AVC DD EX 5.1",
            "Gravity.2013.USA.3D.Blu-ray.1080p.AVC.DD.EX.5.1.mkv",
        ),
        (
            "Planet Earth S01E01 2006 HDTV 1080i MPEG-2",
            "Planet.Earth.S01E01.2006.HDTV.1080i.MPEG-2.mkv",
        ),
        (
            "Eurovision 2026-05-16 2026 UHDTV 2160p HLG H.265",
            "Eurovision.2026-05-16.2026.UHDTV.2160p.HLG.H.265.mkv",
        ),
        (
            "Doctor Who S00E01 The Christmas Invasion 2005 BDRip 1080p x265",
            "Doctor.Who.S00E01.The.Christmas.Invasion.2005.BDRip.1080p.x265.mkv",
        ),
        (
            "Helix S02 Extras 2015 BDRemux 1080p",
            "Helix.S02.Extras.2015.BDRemux.1080p.mkv",
        ),
        (
            "Helix S00 Making Of 2015 BDRip 1080p x264",
            "Helix.S00.Making.Of.2015.BDRip.1080p.x264.mkv",
        ),
        (
            "Hellsing Ultimate S01 OVA 2006 BDRip 2160p PQ10 x265 FLAC 2.0",
            "Hellsing.Ultimate.S01.OVA.2006.BDRip.2160p.PQ10.x265.FLAC.2.0.mkv",
        ),
        (
            "Sound City 2013 HDDVDRemux 1080p VC-1 DD+ EX 7.1 Auro3D",
            "Sound.City.2013.HDDVDRemux.1080p.VC-1.DD+.EX.7.1.Auro3D.mkv",
        ),
        (
            "Big Show 2025 WEBRip 4320p HDR x265 ALAC 11.1",
            "Big.Show.2025.WEBRip.4320p.HDR.x265.ALAC.11.1.mkv",
        ),
    ]
}

#[test]
fn pages33_names_round_trip_and_validate() {
    for (rel, file) in golden_names() {
        let r = ReleaseName::parse(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert_eq!(r.release(), rel, "release round trip");
        assert_eq!(r.file_name("mkv"), file, "file name of {rel}");
        let findings = name::check(rel);
        assert!(findings.is_empty(), "{rel}: {findings:?}");
        // The file name parses back to the same fields (punctuation lost).
        let back = ReleaseName::parse_file_name(file).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(back.file_name("mkv"), file, "file round trip");
        let mut a = r.clone();
        a.name = name::dotted(&a.name).replace('.', " ");
        a.aka = a.aka.map(|x| name::dotted(&x).replace('.', " "));
        assert_eq!(back, a, "{file}");
    }
}

#[test]
fn pages33_fields_from_struct() {
    let r = ReleaseName {
        name: "Owl's Example Show".into(),
        season: Some(1),
        episode: Some(1),
        year: 2012,
        kind: "BDRip".into(),
        resolution: "1080p".into(),
        vcodec: Some("x265".into()),
        ..Default::default()
    };
    assert_eq!(
        r.release(),
        "Owl's Example Show S01E01 2012 BDRip 1080p x265"
    );
    assert_eq!(
        r.file_name("mkv"),
        "Owls.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv"
    );
    assert_eq!(r.episode_label().as_deref(), Some("S01E01"));
    let p = ReleaseName::parse(&r.release()).unwrap();
    assert_eq!(p, r);
}

#[test]
fn pages33_common_mistakes_are_flagged() {
    let cases = [
        (
            "Cape Fear 2026 S01E09 ATVP WEB-DL 2160p",
            "year before the season",
        ),
        (
            "Die Hard 1988 1080p BluRay REMUX",
            "TYPE comes before the resolution",
        ),
        ("Die Hard 1988 1080p BluRay REMUX", "BluRay"),
        (
            "Die Hard 1988 BDRip 1080p x264 DD 5.1-Tag",
            "without lossless or Atmos",
        ),
        (
            "Die Hard 1988 BDRip 1080p x264 DTS 5.1",
            "without lossless or Atmos",
        ),
        (
            "Die Hard 1988 BDRip 1080p x264 -Tag",
            "space before the tag",
        ),
        ("Міцний горішок 1988 BDRip 1080p x264", "localized"),
        ("Die Hard 1988 NF BDRip 1080p x264", "WEB releases only"),
    ];
    for (s, want) in cases {
        let f = name::check(s);
        assert!(
            f.iter().any(|x| x.message.contains(want)),
            "{s}: expected '{want}' in {f:?}"
        );
    }
}

/// pages/33's own breakdown example writes Hybrid before the Ratio (the
/// template puts the Ratio first): both orders read and pass; generated
/// names follow the example.
#[test]
fn pages33_hybrid_before_ratio_example() {
    let s = "Oblivion 2013 Hybrid Open Matte BDRip 1080p x264-SPiLNO";
    let r = ReleaseName::parse(s).unwrap();
    assert!(r.hybrid);
    assert_eq!(r.ratio.as_deref(), Some("Open Matte"));
    assert_eq!(r.tag.as_deref(), Some("SPiLNO"));
    assert!(name::check(s).is_empty(), "{:?}", name::check(s));
    assert_eq!(
        r.release(),
        "Oblivion 2013 Hybrid Open Matte BDRip 1080p x264-SPiLNO"
    );
    let t = "Oblivion 2013 Open Matte Hybrid BDRip 1080p x264-SPiLNO";
    assert_eq!(ReleaseName::parse(t).unwrap(), r);
    assert!(name::check(t).is_empty(), "{:?}", name::check(t));
}

#[test]
fn pages33_forms_and_labels() {
    let r = ReleaseName::parse("Doctor Who S00E01 The Christmas Invasion 2005 BDRip 1080p x265")
        .unwrap();
    assert_eq!(r.season, Some(0));
    assert_eq!(r.special.as_deref(), Some("The Christmas Invasion"));
    assert_eq!(r.episode_form(), "special");
    assert_eq!(
        r.episode_label().as_deref(),
        Some("S00E01 The Christmas Invasion")
    );
    let r = ReleaseName::parse("Eurovision 2026-05-16 2026 UHDTV 2160p HLG H.265").unwrap();
    assert_eq!(r.daily.as_deref(), Some("2026-05-16"));
    assert!(r.is_series());
    assert_eq!(r.episode_form(), "daily");
    assert_eq!(r.form(), name::Form::Broadcast);
    assert_eq!(r.type_choice(), "HDTV");
    assert!(r.kind.is_empty());
    let r = ReleaseName::parse("Helix S02 Extras 2015 BDRemux 1080p").unwrap();
    assert_eq!(r.episode_form(), "extras");
    let r = ReleaseName::parse("Hellsing Ultimate S01 OVA 2006 BDRip 2160p PQ10 x265 FLAC 2.0")
        .unwrap();
    assert_eq!(r.episode_form(), "ova");
    let r = ReleaseName::parse("Dune 2021 GBR UHD Blu-ray 2160p DV HDR10+ HEVC TrueHD 7.1 Atmos")
        .unwrap();
    assert_eq!(r.form(), name::Form::DiscImage);
    assert_eq!(r.type_choice(), "Disc image");
    assert_eq!(r.source.as_deref(), Some("UHD Blu-ray"));
    // The tag is optional: no tag, no hyphen, no finding.
    let r = ReleaseName {
        tag: Some(String::new()),
        ..ReleaseName::parse("Helix S02 2015 BDRemux 1080p").unwrap()
    };
    assert_eq!(r.release(), "Helix S02 2015 BDRemux 1080p");
    assert_eq!(r.file_name("mkv"), "Helix.S02.2015.BDRemux.1080p.mkv");
    // Labelled parts for the preview.
    let r = ReleaseName::parse("Tenet 2020 IMAX BDRip 1080p x265-StarLord").unwrap();
    let keys: Vec<&str> = r.labelled_fields().iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        ["name", "year", "ratio", "kind", "resolution", "vcodec"]
    );
}

#[test]
fn pages33_values_not_allowed_are_flagged() {
    let cases = [
        (
            "Die Hard 1988 BDRip 720p x264",
            "resolution",
            "720p is not accepted",
        ),
        ("Die Hard 1988 DVDRip 1080p x264", "kind", "no DVD types"),
        ("Die Hard 1988 BDRemux 1080p AVC PCM 2.0", "acodec", "LPCM"),
        (
            "Die Hard 1988 BDRemux 2160p HDR10 HEVC",
            "hdr",
            "not on the list",
        ),
        (
            "Die Hard 1988 BDRemux 1080p x264",
            "vcodec",
            "not used for BDRemux",
        ),
        ("Die Hard 1988 BDRip 1080p AVC", "vcodec", "x264, x265"),
        ("Die Hard 1988 NF WEB-DL 1080p x264", "vcodec", "H.264"),
        (
            "Die Hard 1988 USA NF WEB-DL 1080p H.264",
            "region",
            "not used for WEB-DL",
        ),
        (
            "Die Hard 1988 Blu-ray 1080p AVC DD 5.1",
            "region",
            "required for disc images",
        ),
        (
            "Die Hard 1988 USA BDRemux 1080p AVC TrueHD 3.1",
            "channels",
            "not on the list",
        ),
        (
            "Die Hard 1988 HDTV BDRip 1080p x264",
            "source",
            "WEB releases only",
        ),
        (
            "Helix S02E03 Pilot 2015 BDRemux 1080p",
            "episode",
            "only specials",
        ),
        ("Die Hard 1988 BDRip 1080p x264-", "tag", "no tag after it"),
    ];
    for (s, field, want) in cases {
        let f = name::check(s);
        assert!(
            f.iter()
                .any(|x| x.message.contains(want) && x.field.as_deref() == Some(field)),
            "{s}: expected '{want}' on {field} in {f:?}"
        );
    }
    // Disc images always carry the audio field, even lossy.
    assert!(name::check("Gravity 2013 USA 3D Blu-ray 1080p AVC DD EX 5.1").is_empty());
}

#[test]
fn base_names_in_foreign_and_scene_orders() {
    use name::{NameOrder, guess};
    let g = guess("Example.Show.S05E03.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GROUP.mkv");
    assert_eq!(g.order, NameOrder::Scene);
    assert_eq!(g.name.as_deref(), Some("Example Show"));
    assert_eq!((g.season, g.episode), (Some(5), Some(3)));
    assert_eq!(g.kind.as_deref(), Some("BDRemux"));
    assert_eq!(
        g.kind_reason.as_deref(),
        Some("'1080p BluRay REMUX' → BDRemux")
    );
    assert_eq!(g.resolution.as_deref(), Some("1080p"));
    assert_eq!(g.vcodec.as_deref(), Some("AVC"));
    assert_eq!(g.tag.as_deref(), Some("GROUP"));
    assert_eq!(g.year, None);

    let g = guess("The.Matrix.1999.2160p.UHD.BluRay.x265.10bit.HDR.DTS-HD.MA.5.1-SWTYBLZ.mkv");
    assert_eq!(g.name.as_deref(), Some("The Matrix"));
    assert_eq!(g.year, Some(1999));
    assert_eq!(g.kind.as_deref(), Some("BDRip"));
    assert_eq!(g.hdr.as_deref(), Some("HDR"));
    assert_eq!(g.vcodec.as_deref(), Some("x265"));

    let g = guess("Vanity.Fair.2004.Open.Matte.1080p.AMZN.WEB-DL.DDP5.1.H.264-NTb.mkv");
    assert_eq!(g.kind.as_deref(), Some("WEB-DL"));
    assert_eq!(g.source.as_deref(), Some("AMZN"));
    assert_eq!(g.ratio.as_deref(), Some("Open Matte"));
    assert_eq!(g.vcodec.as_deref(), Some("H.264"));
    assert_eq!(g.tag.as_deref(), Some("NTb"));

    let g = guess("Some.Show.S01E02.The.Pilot.1080i.HDTV.MPEG2-GRP.mkv");
    assert_eq!(g.kind.as_deref(), Some("HDTV"));
    assert_eq!(g.source.as_deref(), Some("HDTV"));
    assert_eq!(g.episode_name.as_deref(), Some("The Pilot"));
    assert_eq!(g.resolution.as_deref(), Some("1080i"));

    let g = guess(
        "Blade.Runner.1982.Final.Cut.REPACK.Hybrid.2160p.DoVi.HDR10+.BluRay.REMUX.HEVC-X.mkv",
    );
    assert_eq!(g.name.as_deref(), Some("Blade Runner"));
    assert_eq!(g.cut.as_deref(), Some("Final Cut"));
    assert_eq!(g.repack.as_deref(), Some("REPACK"));
    assert!(g.hybrid);
    assert_eq!(g.hdr.as_deref(), Some("DV HDR10+"));
    assert_eq!(g.kind.as_deref(), Some("BDRemux"));

    let g = guess("Movie.2010.COMPLETE.UHD.BLURAY-GRP.mkv");
    assert_eq!(g.kind.as_deref(), Some("Disc image"));
    assert_eq!(g.source.as_deref(), Some("UHD Blu-ray"));

    // Nothing to read: no title guess either.
    let g = guess("Movie_final_ukr.mkv");
    assert_eq!(g.name, None);
    assert_eq!(g.kind, None);

    // The utp order is read strictly, punctuation as in the file name.
    let g = guess("Owl's.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv");
    assert_eq!(g.order, NameOrder::Utp);
    assert_eq!(g.name.as_deref(), Some("Owl's Example Show"));
    assert_eq!(g.year, Some(2012));
}

#[test]
fn naming_form_per_release_type() {
    let get = |t: &str, f: &str| {
        name::field_rules(t)
            .into_iter()
            .find(|r| r.field == f)
            .unwrap()
    };
    let s = get("BDRip", "source");
    assert!(!s.shown);
    assert!(s.reason.contains("not used for BDRip"), "{}", s.reason);
    assert!(get("Disc image", "region").required);
    assert!(!get("WEB-DL", "region").shown);
    assert_eq!(
        get("WEB-DL", "vcodec").values,
        ["H.264", "H.265", "VP9", "MPEG-2"]
    );
    assert_eq!(get("BDRip", "vcodec").values, ["x264", "x265"]);
    assert_eq!(
        get("BDRemux", "vcodec").values,
        ["MPEG-2", "VC-1", "AVC", "HEVC"]
    );
    assert_eq!(get("HDTV", "source").values, ["HDTV", "UHDTV"]);
    assert!(get("Disc image", "source").required);
    assert!(get("WEB-DL", "source").shown && !get("WEB-DL", "source").required);
    assert!(get("", "kind").values.iter().all(|v| !v.starts_with("DVD")));
    assert_eq!(
        get("", "resolution").values,
        ["1080i", "1080p", "2160p", "4320p"]
    );
    let aac = name::AudioField {
        codec: "AAC".into(),
        channels: "2.0".into(),
        object: None,
    };
    let (need, why) = name::audio_needed(name::Form::Rip, Some(&aac));
    assert!(!need);
    assert!(why.contains("AAC 2.0"), "{why}");
    assert!(name::audio_needed(name::Form::DiscImage, Some(&aac)).0);
    let joc = name::AudioField {
        codec: "DD+".into(),
        channels: "5.1".into(),
        object: Some("Atmos".into()),
    };
    assert!(name::audio_needed(name::Form::WebDl, Some(&joc)).0);
    assert_eq!(name::acodec_of("E-AC-3 JOC"), Some(("DD+", Some("Atmos"))));
    assert_eq!(name::acodec_of("PCM"), Some(("LPCM", None)));
}

/// Empty or blank fields leave no gap in the release name, the file name
/// or the labelled parts.
#[test]
fn empty_fields_leave_no_gap() {
    let r = ReleaseName {
        name: "Show".into(),
        season: Some(1),
        episode: Some(2),
        year: 2012,
        kind: "BDRip".into(),
        resolution: "1080p".into(),
        hdr: Some(String::new()),
        vcodec: Some("  ".into()),
        edition: Some(" Remastered ".into()),
        region: Some(String::new()),
        audio: Some(name::AudioField {
            codec: "TrueHD".into(),
            channels: String::new(),
            object: Some(String::new()),
        }),
        tag: Some(" ".into()),
        ..Default::default()
    };
    assert_eq!(
        r.release(),
        "Show S01E02 2012 Remastered BDRip 1080p TrueHD"
    );
    assert!(!r.release().contains("  "));
    assert_eq!(
        r.file_name("mkv"),
        "Show.S01E02.2012.Remastered.BDRip.1080p.TrueHD.mkv"
    );
    let parts = r.labelled_fields();
    assert!(parts.iter().all(|(_, x)| !x.is_empty()), "{parts:?}");
    // A missing resolution stays as the placeholder's anchor, not a gap.
    let r = ReleaseName {
        resolution: String::new(),
        ..r
    };
    assert_eq!(r.release(), "Show S01E02 2012 Remastered BDRip TrueHD");
    assert!(r.labelled_fields().iter().any(|(k, _)| *k == "resolution"));
}
