//! EDL derivation and ops on synthetic MatchMaps.

use edl::*;
use sync::*;

const R: f64 = 48_000.0;
const N: i64 = 1024;

fn boundary(t: f64, review: bool) -> Boundary {
    Boundary {
        dub_t: t,
        coarse_dub_t: t,
        refined: true,
        contrast: if review { 0.05 } else { 0.5 },
        needs_review: review,
        note: None,
    }
}

fn seg(dub_start: f64, dub_end: f64, offset: f64) -> Segment {
    Segment {
        dub_start,
        dub_end,
        ref_start: dub_start + offset,
        ref_end: dub_end + offset,
        speed: 1.0,
        ratio: None,
        measured_speed: None,
        speed_confidence: None,
        pitch: None,
        offset,
        offset_coarse: offset,
        offset_refined: true,
        n_anchors: 100,
        n_strong: 100,
        median_psr: 50.0,
        mad_ms: 0.01,
        confidence: 1.0,
        start: boundary(dub_start, false),
        end: boundary(dub_end, false),
        weak_spans: vec![],
    }
}

fn track(label: &str, dur: f64) -> TrackInfo {
    TrackInfo {
        label: label.into(),
        stream_index: 1,
        rate: 48_000,
        frame_samples: Some(1024),
        frame_count: Some((dur * R / N as f64).ceil() as u64),
        lead_samples: 0,
        container_delay_secs: 0.0,
        duration_secs: dur,
    }
}

fn map(segments: Vec<Segment>, gaps: Vec<Gap>, ref_dur: f64, dub_dur: f64) -> MatchMap {
    MatchMap {
        version: MATCHMAP_VERSION,
        time_base: TimeBase::StreamFrame,
        reference: track("ref", ref_dur),
        dub: track("dub", dub_dur),
        speed: SpeedModel {
            kind: SpeedKind::Same,
            applied: 1.0,
            ratio_name: None,
            measured: 1.0,
            search_speed: 1.0,
            anchors_used: 100,
            needs_confirmation: false,
        },
        segments,
        gaps,
        anchors: vec![],
        coarse: vec![],
        warnings: vec![],
        timings: Timings::default(),
        params: SyncParams::default(),
    }
}

fn gap(kind: GapKind, action: GapAction, before: Option<usize>, after: Option<usize>) -> Gap {
    Gap {
        kind,
        action,
        before,
        after,
        dub_start: 0.0,
        dub_end: 0.0,
        ref_start: 0.0,
        ref_end: 0.0,
        overlap_secs: 0.0,
        needs_review: action == GapAction::Ask,
    }
}

fn opts(m: &MatchMap) -> DeriveOptions {
    DeriveOptions::for_map(m, 2).unwrap()
}

/// −19.667 ms, tail cut only.
#[test]
fn cut_only_rounds_to_one_frame() {
    let dub_dur = 65_652.0 * 1024.0 / R;
    let m = map(
        vec![seg(0.021333, 1400.340, -0.019667)],
        vec![gap(GapKind::Outro, GapAction::CutDub, Some(0), None)],
        65_640.0 * 1024.0 / R,
        dub_dur,
    );
    let d = derive(&m, &opts(&m)).unwrap();
    println!("{}", d.edl.describe());
    assert_eq!(d.edl.items.len(), 1);
    let EdlItem::Dub {
        out_start,
        dub_start,
        len,
        ..
    } = d.edl.items[0]
    else {
        panic!()
    };
    assert_eq!(out_start, 0);
    assert_eq!(dub_start, 1024, "one whole frame cut at the head");
    assert_eq!(len, 65_640 * 1024);
    assert!(d.review.is_empty());
    // ideal 944 samples, realised 1024: +1.667 ms.
    assert!(
        (d.residuals[0].error_ms - 1.6667).abs() < 0.01,
        "{:?}",
        d.residuals
    );
    d.edl.validate().unwrap();
}

/// +230.5 ms → intro fill from the reference.
#[test]
fn positive_offset_gives_intro_fill() {
    let m = map(
        vec![seg(0.021333, 1400.425, 0.2305)],
        vec![
            gap(GapKind::Intro, GapAction::FillFromRef, None, Some(0)),
            gap(GapKind::Outro, GapAction::CutDub, Some(0), None),
        ],
        1400.655,
        1400.70,
    );
    let d = derive(&m, &opts(&m)).unwrap();
    println!("{}", d.edl.describe());
    let items: Vec<_> = d.edl.items.iter().collect();
    assert_eq!(items[0].kind(), "fill");
    assert_eq!(items[0].out_start(), 0);
    assert_eq!(items[0].len(), 12 * N);
    assert_eq!(items[1].kind(), "dub");
    // 11064 ideal → 11 frames; dub unit 1 lands at output unit 12.
    assert_eq!(items[1].dub_offset(), Some(-11 * N));
    assert!((d.residuals[0].error_ms + 4.1667).abs() < 0.01);
    assert_eq!(d.edl.out_len() % N, 0);
}

/// The ref runs past the dub → Ask with alternatives.
#[test]
fn outro_ask_and_resolution() {
    let dub_dur = 1514.9;
    let m = map(
        vec![seg(0.021333, 1513.597, 0.189)],
        vec![
            gap(GapKind::Intro, GapAction::FillFromRef, None, Some(0)),
            gap(GapKind::Outro, GapAction::Ask, Some(0), None),
        ],
        1513.597 + 0.189 + 7.09,
        dub_dur,
    );
    let mut d = derive(&m, &opts(&m)).unwrap();
    assert_eq!(d.review.len(), 1);
    let mut item = d.review[0].clone();
    assert!(item.tail);
    // The recommended ending is the dub's own end, then silence: the
    // derived EDL already has it.
    assert_eq!(item.default_option, "keep_silence");
    assert_eq!(
        item.option_names(),
        ["keep", "keep_silence", "fill", "silence", "cut"]
    );
    let full = item.out_end;
    assert_eq!(d.edl.out_len(), full);
    assert_eq!(d.edl.items.back().unwrap().kind(), "silence");
    let keep_len = d.edl.items.back().unwrap().out_start();
    assert!(keep_len < full);
    assert_eq!(
        item.option("keep_silence").unwrap().items.last(),
        d.edl.items.back()
    );

    // Resolving the default first is a no-op (the EDL already has it).
    ops::resolve_review(&mut d.edl, &item, "keep_silence").unwrap();
    assert_eq!(d.edl.out_len(), full);
    // "keep": the output ends at the dub's end (shorter than the ref).
    item.resolved = Some("keep_silence".into());
    ops::resolve_review(&mut d.edl, &item, "keep").unwrap();
    assert_eq!(d.edl.out_len(), keep_len);
    // Re-resolution: the op records the previous choice (`resolved`).
    item.resolved = Some("keep".into());
    ops::resolve_review(&mut d.edl, &item, "fill").unwrap();
    assert_eq!(d.edl.out_len(), full);
    assert_eq!(d.edl.items.last().unwrap().kind(), "fill");
    ops::resolve_review(&mut d.edl, &item, "cut").unwrap();
    assert_eq!(d.edl.out_len(), item.out_start);
    ops::resolve_review(&mut d.edl, &item, "keep").unwrap();
    assert_eq!(d.edl.out_len(), keep_len);
    ops::resolve_review(&mut d.edl, &item, "silence").unwrap();
    assert_eq!(d.edl.items.last().unwrap().kind(), "silence");
    // The dub's own end, then silence to the reference end: full length,
    // the kept dub unchanged before it.
    item.resolved = Some("silence".into());
    ops::resolve_review(&mut d.edl, &item, "keep_silence").unwrap();
    assert_eq!(d.edl.out_len(), full);
    let n = d.edl.items.len();
    assert_eq!(d.edl.items[n - 1].kind(), "silence");
    assert_eq!(d.edl.items[n - 2].kind(), "dub");
    assert_eq!(d.edl.items[n - 1].out_start(), keep_len);
    assert!(ops::resolve_review(&mut d.edl, &item, "bogus").is_err());
}

/// Ten ad breaks: offsets are realised per segment against their absolute
/// ideals, so errors never pile up.
#[test]
fn many_cuts_do_not_accumulate_error() {
    let mut segs = Vec::new();
    let mut gaps = Vec::new();
    let mut dub_t = 1.0;
    let mut off = 0.0123;
    for k in 0..10 {
        segs.push(seg(dub_t, dub_t + 100.0, off));
        if k > 0 {
            gaps.push(gap(GapKind::Cut, GapAction::CutDub, Some(k - 1), Some(k)));
        }
        dub_t += 100.0 + 30.4567; // 30.46 s ad
        off -= 30.4567;
    }
    let last = segs.last().unwrap().ref_end;
    let m = map(segs, gaps, last, dub_t + 10.0);
    let d = derive(&m, &opts(&m)).unwrap();
    assert_eq!(d.residuals.len(), 10);
    let half_frame_ms = 512.0 / R * 1000.0;
    for r in &d.residuals {
        assert!(r.error_ms.abs() <= half_frame_ms + 1e-9, "{r:?}");
    }
    // Ten dub items back to back plus an intro fill.
    assert_eq!(d.edl.items.iter().filter(|i| i.kind() == "dub").count(), 10);
    d.edl.validate().unwrap();
}

#[test]
fn fill_between_segments_and_edit_ops() {
    let m = map(
        vec![seg(0.0, 100.0, 0.0), seg(100.0, 200.0, 20.0)],
        vec![gap(GapKind::Fill, GapAction::FillFromRef, Some(0), Some(1))],
        220.0,
        200.0,
    );
    let d = derive(&m, &opts(&m)).unwrap();
    let mut edl = d.edl.clone();
    assert_eq!(
        edl.items.iter().map(|i| i.kind()).collect::<Vec<_>>(),
        ["dub", "fill", "dub"]
    );
    let fill_len = edl.items[1].len();
    // Move the fill start 3 frames earlier.
    EdlOp::MoveBoundary {
        boundary: 1,
        delta: -3 * N,
    }
    .apply(&mut edl)
    .unwrap();
    assert_eq!(edl.items[1].len(), fill_len + 3 * N);
    assert_eq!(edl.items[1].ref_offset(), Some(0));
    // An off-grid move is accepted (its frames are re-encoded) and keeps
    // the dub's frame phase; moving it back restores the grid.
    let before = edl.clone();
    EdlOp::MoveBoundary {
        boundary: 1,
        delta: 100,
    }
    .apply(&mut edl)
    .unwrap();
    edl.validate().unwrap();
    EdlOp::MoveBoundary {
        boundary: 1,
        delta: -100,
    }
    .apply(&mut edl)
    .unwrap();
    assert_eq!(edl, before);
    EdlOp::SetGain {
        item: 1,
        start_db: vec![-6.0, -6.5],
        end_db: Some(vec![-3.0, -3.0]),
    }
    .apply(&mut edl)
    .unwrap();
    let g = edl.items[1].gain().unwrap();
    assert!(g.is_ramp());
    assert!((g.linear(0, 0.0) - 0.501).abs() < 0.001);
    assert!(
        EdlOp::SetCrossfade {
            item: 1,
            in_ms: 100.0,
            out_ms: 30.0
        }
        .apply(&mut edl)
        .is_err()
    );
    EdlOp::InsertSilence {
        out_start: 10 * N,
        len: 5 * N,
    }
    .apply(&mut edl)
    .unwrap();
    assert_eq!(edl.items[1].kind(), "silence");
    assert_eq!(edl.items[2].dub_offset(), edl.items[0].dub_offset());
    edl.validate().unwrap();
    // Serde round trip.
    let json = serde_json::to_string(&edl).unwrap();
    let back: Edl = serde_json::from_str(&json).unwrap();
    assert_eq!(back, edl);
}

/// 25 → 23.976: segment offsets and edges in the retimed-dub domain at
/// sample precision; the EDL carries the exact ratio.
#[test]
fn retime_derive_is_sample_exact() {
    let k = 25025.0 / 24000.0;
    let dub_dur = 1300.0;
    // Dub: 0..600 s matched, a 30 s ad, 630..1300 s matched.
    // ref_t = k·dub_t + offset.
    let mut s1 = seg(0.0, 600.0, 0.0123);
    s1.ref_start = 0.0123;
    s1.ref_end = 600.0 * k + 0.0123;
    let mut s2 = seg(630.0, 1300.0, 0.0123 - 30.0 * k);
    s2.ref_start = 630.0 * k + s2.offset;
    s2.ref_end = 1300.0 * k + s2.offset;
    let mut g = gap(GapKind::Cut, GapAction::CutDub, Some(0), Some(1));
    g.dub_start = 600.0;
    g.dub_end = 630.0;
    let mut m = map(vec![s1, s2], vec![g], 1270.0 * k + 0.0123, dub_dur);
    m.speed = SpeedModel {
        kind: SpeedKind::Standard,
        applied: k,
        ratio_name: Some("25/23.976".into()),
        measured: k,
        search_speed: k,
        anchors_used: 100,
        needs_confirmation: false,
    };
    let o = opts(&m);
    assert_eq!(o.retime, Some((25025, 24000)));
    assert_eq!(o.frame_samples, 1);
    let d = derive(&m, &o).unwrap();
    println!("{}", d.edl.describe());
    assert_eq!(
        d.edl.mode,
        Mode::Retime {
            num: 25025,
            den: 24000
        }
    );
    d.edl.validate().unwrap();
    let dubs: Vec<_> = d.edl.items.iter().filter(|i| i.kind() == "dub").collect();
    assert_eq!(dubs.len(), 2);
    // Second segment: retimed dub position 630·k s maps to ref 630·k + off2.
    let off2 = dubs[1].dub_offset().unwrap();
    let want = -(0.0123 - 30.0 * k) * R;
    assert!((off2 as f64 - want).abs() <= 0.5, "{off2} vs {want}");
    for r in &d.residuals {
        assert!(r.error_ms.abs() < 0.011, "{r:?}");
    }
}
