//! QC checks on synthetic inputs.

use qc::*;
use sync::*;

fn anchor(t: f64, off_ms: f64, strong: bool) -> Anchor {
    Anchor {
        dub_t: t,
        ref_t: t + off_ms / 1000.0,
        psr: if strong { 50.0 } else { 3.0 },
        beta: 1.0,
        strong,
    }
}

fn map(anchors: Vec<Anchor>, seg_offsets_ms: &[f64]) -> MatchMap {
    let n = seg_offsets_ms.len() as f64;
    let segs = seg_offsets_ms
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (a, b) = (i as f64 * 1000.0 / n, (i + 1) as f64 * 1000.0 / n);
            let bd = |t| Boundary {
                dub_t: t,
                coarse_dub_t: t,
                refined: true,
                contrast: 0.5,
                needs_review: false,
                note: None,
            };
            Segment {
                dub_start: a,
                dub_end: b,
                ref_start: a + o / 1000.0,
                ref_end: b + o / 1000.0,
                speed: 1.0,
                ratio: None,
                measured_speed: None,
                speed_confidence: None,
                pitch: None,
                offset: o / 1000.0,
                offset_coarse: o / 1000.0,
                offset_refined: true,
                n_anchors: 10,
                n_strong: 10,
                median_psr: 50.0,
                mad_ms: 0.0,
                confidence: 1.0,
                start: bd(a),
                end: bd(b),
                weak_spans: vec![],
            }
        })
        .collect();
    MatchMap {
        version: MATCHMAP_VERSION,
        time_base: TimeBase::StreamFrame,
        reference: TrackInfo::default(),
        dub: TrackInfo::default(),
        speed: SpeedModel {
            kind: SpeedKind::Same,
            applied: 1.0,
            ratio_name: None,
            measured: 1.0,
            search_speed: 1.0,
            anchors_used: 0,
            needs_confirmation: false,
        },
        segments: segs,
        gaps: vec![],
        anchors,
        coarse: vec![],
        warnings: vec![],
        timings: Timings::default(),
        params: SyncParams::default(),
    }
}

#[test]
fn final_sync_tolerances() {
    // AAC: ½ frame + 2 ms = 12.67 ms.
    let good: Vec<_> = (0..100)
        .map(|i| anchor(i as f64 * 9.0, 1.6, true))
        .collect();
    let (c, s) = final_sync(&map(good.clone(), &[1.667]), 1024, 48_000, Some(1.667));
    assert_eq!(c.status, Status::Pass, "{}", c.message);
    assert!((s.tolerance_ms - 12.667).abs() < 0.01);
    // One wild PHAT peak is an outlier, not a failure.
    let mut one_wild = good.clone();
    one_wild.push(anchor(500.0, -1481.0, true));
    let (c, s) = final_sync(&map(one_wild, &[1.667]), 1024, 48_000, None);
    assert_eq!(c.status, Status::Pass, "{}", c.message);
    assert_eq!(s.outlier_anchors, 1);
    // A region 15 ms off inside the segment: outside tolerance → warn.
    let mut drift = good.clone();
    for a in drift.iter_mut().take(5) {
        *a = anchor(a.dub_t, 15.0, true);
    }
    let (c, _) = final_sync(&map(drift, &[1.667]), 1024, 48_000, None);
    assert_eq!(c.status, Status::Warn, "{}", c.message);
    // A shifted region that forms its own segment at 25 ms fails.
    let mut seg2: Vec<_> = (0..50).map(|i| anchor(i as f64 * 9.0, 1.6, true)).collect();
    seg2.extend((0..50).map(|i| anchor(500.0 + i as f64 * 9.0, 25.0, true)));
    let (c, _) = final_sync(&map(seg2, &[1.6, 25.0]), 1024, 48_000, None);
    assert_eq!(c.status, Status::Fail, "{}", c.message);
    // Weak anchors are ignored; none strong → fail.
    let weak: Vec<_> = (0..10).map(|i| anchor(i as f64, 0.0, false)).collect();
    assert_eq!(
        final_sync(&map(weak, &[0.0]), 1536, 48_000, None).0.status,
        Status::Fail
    );
}

/// One sync tolerance. A stretch of 31 ms warns at 40 ms and fails
/// at 20 ms; 45 ms fails at 40 ms. The summary keeps the limit.
#[test]
fn the_sync_tolerance_judges_the_final_sync() {
    let with = |ms: f64| -> Vec<_> {
        let mut v: Vec<_> = (0..100)
            .map(|i| anchor(i as f64 * 9.0, 9.6, true))
            .collect();
        for a in v.iter_mut().skip(90) {
            *a = anchor(a.dub_t, ms, true);
        }
        v
    };
    let at40 = SyncLimits::tolerance(1024, 48_000, 40.0);
    assert!((at40.tol_ms - 12.667).abs() < 0.01);
    let (c, s) = final_sync_with(&map(with(31.0), &[9.6]), 1024, 48_000, None, Some(at40));
    assert_eq!(c.status, Status::Warn, "{}", c.message);
    assert_eq!(s.limit_ms, Some(40.0));
    let at20 = SyncLimits::tolerance(1024, 48_000, 20.0);
    let (c, _) = final_sync_with(&map(with(31.0), &[9.6]), 1024, 48_000, None, Some(at20));
    assert_eq!(c.status, Status::Fail, "{}", c.message);
    let (c, _) = final_sync_with(&map(with(45.0), &[9.6]), 1024, 48_000, None, Some(at40));
    assert_eq!(c.status, Status::Fail, "{}", c.message);
    // A tolerance under ½ frame + 2 ms is also the pass limit.
    assert_eq!(SyncLimits::tolerance(1024, 48_000, 5.0).tol_ms, 5.0);
}

/// A retimed track that keeps 29 s of the dub's own tail past the last
/// match: 7 of 636 strong anchors there land at +1596 ms. They are outside
/// every segment, so the sync passes; the same share of outliers inside a
/// segment still warns.
#[test]
fn outliers_past_the_last_segment_do_not_warn() {
    let mut a: Vec<_> = (0..629)
        .map(|i| anchor(i as f64 * 1.5, 0.0, true))
        .collect();
    a.extend((0..7).map(|i| anchor(1000.0 + i as f64 * 4.0, 1596.5, true)));
    let (c, s) = final_sync(&map(a, &[0.0]), 1536, 48_000, Some(0.0));
    assert_eq!(c.status, Status::Pass, "{}", c.message);
    assert_eq!(s.outlier_anchors, 7);
    assert!(
        c.message.contains("7 of them outside the matched content"),
        "{}",
        c.message
    );
    let mut b: Vec<_> = (0..629)
        .map(|i| anchor(i as f64 * 1.5, 0.0, true))
        .collect();
    b.extend((0..7).map(|i| anchor(100.0 + i as f64 * 4.0, 1596.5, true)));
    let (c, _) = final_sync(&map(b, &[0.0]), 1536, 48_000, Some(0.0));
    assert_eq!(c.status, Status::Warn, "{}", c.message);
}

/// A 192 kbps AC-3 2.0 frame at 48 kHz: a valid header and CRCs around an
/// empty payload.
fn ac3_frame() -> Vec<u8> {
    let mut w = bitstream::bits::BitWriter::new();
    for (n, v) in [
        (16, 0x0B77), // sync word
        (16, 0),      // crc1, set below
        (2, 0),       // 48 kHz
        (6, 20),      // 192 kbps
        (5, 8),       // bsid
        (3, 0),       // bsmod
        (3, 2),       // 2/0
        (2, 0),       // no Dolby Surround flag
        (1, 0),       // no LFE
        (5, 27),      // dialnorm
    ] {
        w.put(n, v);
    }
    let mut frame = w.into_bytes();
    frame.resize(768, 0);
    bitstream::ac3::fix_crc(&mut frame).unwrap();
    frame
}

#[test]
fn duration_and_integrity() {
    assert_eq!(
        duration(1024 * 100, 1024 * 100 + 500, 1024, 48_000, None).status,
        Status::Pass
    );
    assert_eq!(
        duration(1024 * 100, 1024 * 110, 1024, 48_000, None).status,
        Status::Warn
    );
    assert_eq!(
        duration(1024 * 100, 1024 * 110, 1024, 48_000, Some("keep")).status,
        Status::Info
    );
    let data = ac3_frame().repeat(188);
    let ix = bitstream::scan(&data).unwrap();
    assert_eq!(integrity(&ix, 188 * 1536).status, Status::Pass);
    assert_eq!(integrity(&ix, 187 * 1536).status, Status::Fail);
    assert_eq!(continuity(&ix).status, Status::Pass);
    let mut bad = data.clone();
    bad[768 * 10 + 100] ^= 0x10;
    let ix = bitstream::scan(&bad).unwrap();
    let c = integrity(&ix, 188 * 1536);
    assert_eq!(c.status, Status::Fail);
    assert!((c.at_secs[0] - 10.0 * 0.032).abs() < 1e-9);
}
