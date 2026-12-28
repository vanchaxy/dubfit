//! Variable speed: EDL derivation of variable-speed MatchMaps (synthetic maps).

use edl::*;
use sync::*;

const N: i64 = 1024;

fn boundary(t: f64) -> Boundary {
    Boundary {
        dub_t: t,
        coarse_dub_t: t,
        refined: true,
        contrast: 0.5,
        needs_review: false,
        note: None,
    }
}

fn track(label: &str, dur: f64, rate: u32) -> TrackInfo {
    TrackInfo {
        label: label.into(),
        stream_index: 1,
        rate,
        frame_samples: Some(1024),
        frame_count: Some((dur * rate as f64 / N as f64).ceil() as u64),
        lead_samples: 0,
        container_delay_secs: 0.0,
        duration_secs: dur,
    }
}

/// A segment on the line `ref = speed·dub + offset` over dub `[a, b)`.
fn seg(a: f64, b: f64, ratio: (u64, u64), offset: f64, class: Option<PitchClass>) -> Segment {
    let speed = ratio.0 as f64 / ratio.1 as f64;
    Segment {
        dub_start: a,
        dub_end: b,
        ref_start: speed * a + offset,
        ref_end: speed * b + offset,
        speed,
        ratio: Some(SegmentRatio {
            num: ratio.0,
            den: ratio.1,
            name: None,
        }),
        measured_speed: Some(speed),
        speed_confidence: Some(0.9),
        pitch: class.map(|class| SegmentPitch {
            class,
            measured_semitones: 0.0,
            expected_semitones: 12.0 * speed.log2(),
            frames_used: 100,
            peak: 0.4,
            confidence: 0.9,
        }),
        offset,
        offset_coarse: offset,
        offset_refined: true,
        n_anchors: 50,
        n_strong: 50,
        median_psr: 20.0,
        mad_ms: 1.0,
        confidence: 0.9,
        start: boundary(a),
        end: boundary(b),
        weak_spans: vec![],
    }
}

fn vmap(segments: Vec<Segment>, ref_dur: f64, dub_dur: f64, dub_rate: u32) -> MatchMap {
    MatchMap {
        version: MATCHMAP_VERSION,
        time_base: TimeBase::StreamFrame,
        reference: track("ref", ref_dur, 48_000),
        dub: track("dub", dub_dur, dub_rate),
        speed: SpeedModel {
            kind: SpeedKind::Variable,
            applied: 1.0,
            ratio_name: None,
            measured: 1.0,
            search_speed: 1.0,
            anchors_used: 100,
            needs_confirmation: false,
        },
        segments,
        gaps: vec![],
        anchors: vec![],
        coarse: vec![],
        warnings: vec![],
        timings: Timings::default(),
        params: SyncParams::default(),
    }
}

/// 600 s dub: [0,100) ×1, [100,140) ×1.05 (seamless), [140,600) ×1 +2 s.
fn short_speed_map(class: Option<PitchClass>, dub_rate: u32) -> MatchMap {
    vmap(
        vec![
            seg(0.0, 100.0, (1, 1), 0.0, None),
            seg(100.0, 140.0, (21, 20), -5.0, class),
            seg(140.0, 600.0, (1, 1), 2.0, None),
        ],
        602.0,
        600.0,
        dub_rate,
    )
}

fn derive_map(m: &MatchMap) -> Derived {
    let o = DeriveOptions::for_map(m, 2).unwrap();
    let d = derive(m, &o).unwrap();
    println!("{}\n{:?}", d.edl.describe(), d.notes);
    d
}

#[test]
fn short_resampled_segment_becomes_a_patch_item_on_the_frame_grid() {
    let d = derive_map(&short_speed_map(Some(PitchClass::Resampled), 48_000));
    let plan = d.speed_plan.as_ref().unwrap();
    assert!(!plan.whole_track, "{plan:?}");
    assert_eq!(plan.joins, 2);
    assert_eq!(d.edl.mode, Mode::SameFps);
    assert_eq!(d.edl.frame_samples, 1024);
    let speed: Vec<&EdlItem> = d.edl.items.iter().filter(|i| i.speed().is_some()).collect();
    assert_eq!(speed.len(), 1);
    let it = speed[0];
    assert_eq!(it.speed(), Some(Speed::new(21, 20)));
    // Output edges on the frame grid, dub position exact.
    assert_eq!(it.out_start() % N, 0);
    assert_eq!(it.out_end() % N, 0);
    let t_out = it.out_start() as f64 / 48_000.0;
    let want_dub = (t_out + 5.0) / 1.05;
    let got_dub = it.dub_pos(it.out_start()).unwrap() / 48_000.0;
    assert!(
        (got_dub - want_dub).abs() < 1.0 / 48_000.0,
        "{got_dub} {want_dub}"
    );
    // Resampled with a clear class: no review item.
    assert!(d.review.iter().all(|r| r.kind != ReviewKind::Speed));
    assert!(d.edl.validate().is_ok());
}

#[test]
fn mostly_off_speed_is_one_whole_track_encode() {
    let m = vmap(
        vec![
            seg(0.0, 300.0, (20, 19), 0.0, Some(PitchClass::Resampled)),
            seg(
                300.0,
                600.0,
                (20, 21),
                315.789_473_684_210_5 - 285.714_285_714_285_7,
                Some(PitchClass::Resampled),
            ),
        ],
        601.0,
        600.0,
        48_000,
    );
    let d = derive_map(&m);
    assert!(d.speed_plan.as_ref().unwrap().whole_track);
    assert_eq!(d.edl.mode, Mode::Variable);
    assert_eq!(d.edl.frame_samples, 1);
    assert_eq!(
        d.edl.items.iter().filter(|i| i.speed().is_some()).count(),
        2
    );
    for r in &d.residuals {
        assert!(r.error_ms.abs() < 0.03, "{r:?}");
    }
}

#[test]
fn a_44k1_dub_always_renders_as_one_encode_at_48k() {
    let d = derive_map(&short_speed_map(Some(PitchClass::Resampled), 44_100));
    assert!(d.speed_plan.as_ref().unwrap().whole_track);
    assert_eq!(d.edl.rate, 48_000);
    assert_eq!(d.edl.mode, Mode::Variable);
    // Unit-speed items address the dub on the 48 kHz grid.
    let last = d.edl.items.last().unwrap();
    assert_eq!(last.dub_offset(), Some(-2 * 48_000));
}

#[test]
fn tempo_changed_segment_is_fixed_by_tempo_and_listed() {
    let d = derive_map(&short_speed_map(Some(PitchClass::TempoChanged), 48_000));
    // Speed/tempo split: S = 1, T = R.
    let it = d
        .edl
        .items
        .iter()
        .find(|i| i.speed().is_some())
        .expect("fixed");
    let sp = it.speed().unwrap();
    assert_eq!(sp.tempo, Some((21, 20)));
    assert_eq!(sp.resample_part(), (1, 1));
    let r: Vec<&ReviewItem> = d
        .review
        .iter()
        .filter(|r| r.kind == ReviewKind::Speed)
        .collect();
    assert_eq!(r.len(), 1);
    let r = r[0];
    // Applied, listed, overridable; it does not block the render.
    assert_eq!(r.default_option, "tempo");
    assert_eq!(r.resolved.as_deref(), Some("tempo"));
    let names: Vec<&str> = r.options.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, vec!["tempo", "resample", "keep", "fill"]);
    // Override: resample only.
    let mut e = d.edl.clone();
    let opt = r.options.iter().find(|o| o.name == "resample").unwrap();
    e.replace_range(r.out_start, Some(r.out_end), &opt.items)
        .unwrap();
    let sp = e.items.iter().find_map(|i| i.speed()).unwrap();
    assert_eq!(sp.tempo, None);
    // Keep: unit speed from the segment start, then a fill.
    let keep = &r.options.iter().find(|o| o.name == "keep").unwrap().items;
    assert!(keep[0].speed().is_none());
    assert!(matches!(keep.last(), Some(EdlItem::Fill { .. })));
    assert!(e.validate().is_ok());
}

#[test]
fn mixed_chain_splits_by_the_measured_pitch() {
    // Dub bed +0.40 st while a resample by 1.05 would show +0.845: part
    // speed (pitch to +0.40 → 0), part tempo.
    let mut m = short_speed_map(Some(PitchClass::Uncertain), 48_000);
    if let Some(p) = &mut m.segments[1].pitch {
        p.measured_semitones = 0.40;
    }
    let d = derive_map(&m);
    let sp = d.edl.items.iter().find_map(|i| i.speed()).unwrap();
    let (sn, sd) = sp.resample_part();
    let s = sn as f64 / sd as f64;
    assert!((12.0 * s.log2() - 0.40).abs() < 1e-3, "{}", sp.label());
    assert!((s * sp.tempo_value() - 1.05).abs() < 1e-9);
}

#[test]
fn unclear_pitch_defaults_to_resample_but_asks() {
    // No usable pitch measurement (too few frames): resample, reviewed.
    let mut m = short_speed_map(Some(PitchClass::Uncertain), 48_000);
    if let Some(p) = &mut m.segments[1].pitch {
        p.frames_used = 3;
    }
    let d = derive_map(&m);
    assert!(d.edl.has_speed_items());
    let r = d
        .review
        .iter()
        .find(|r| r.kind == ReviewKind::Speed)
        .expect("review item");
    assert_eq!(r.default_option, "resample");
    assert!(r.resolved.is_none(), "an open item: the user must decide");
}

#[test]
fn intro_before_the_first_segment_can_extend_its_line() {
    // The first match starts at dub 20 s; its line reaches ref 0 at dub
    // 5 s, so the dub has content for the whole intro.
    let mut m = vmap(
        vec![
            seg(20.0, 300.0, (21, 20), -5.25, Some(PitchClass::Resampled)),
            seg(300.0, 600.0, (1, 1), 9.75, None),
        ],
        609.75,
        600.0,
        48_000,
    );
    m.gaps.push(Gap {
        kind: GapKind::Intro,
        action: GapAction::CutAndFill,
        before: None,
        after: Some(0),
        dub_start: 0.0,
        dub_end: 20.0,
        ref_start: 0.0,
        ref_end: 15.75,
        overlap_secs: 0.0,
        needs_review: true,
    });
    let d = derive_map(&m);
    let first = &d.edl.items[0];
    assert_eq!(first.out_start(), 0);
    assert!(first.speed().is_some(), "{}", d.edl.describe());
    let intro = d.review.iter().find(|r| r.out_start == 0).unwrap();
    assert_eq!(intro.default_option, "extend");
}

#[test]
fn speed_items_survive_serde_and_old_items_load() {
    let it = EdlItem::Dub {
        out_start: 0,
        dub_start: 10,
        len: 100,
        speed: Some(Speed::new(42, 40)),
    };
    let j = serde_json::to_string(&it).unwrap();
    assert!(j.contains("\"num\":21"), "{j}");
    let back: EdlItem = serde_json::from_str(&j).unwrap();
    assert_eq!(back, it);
    let old: EdlItem =
        serde_json::from_str(r#"{"type":"dub","out_start":0,"dub_start":5,"len":7}"#).unwrap();
    assert_eq!(old.dub_offset(), Some(5));
}
