//! SRT / ASS / PGS shifting on the synthetic fixtures in `testdata/subs`.

use std::path::{Path, PathBuf};

use edl::{Edl, EdlItem, Gains, Mode};
use subs::pgs::{self, SEG_PCS};
use subs::*;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/subs")
        .join(name)
}

/// Fill 0–1 s, out 1–11 s ← dub 0–10 s, out 11–21 s ← dub 20–30 s (a
/// 10 s cut at 10–20 s); muxed at +20 ms.
fn cut_map() -> TimeMap {
    let mut e = Edl::new(48000, 1024, 2);
    e.items.push_back(EdlItem::Fill {
        out_start: 0,
        ref_start: 0,
        len: 48000,
        gain: Gains::unity(2),
        xfade_in_ms: 0.0,
        xfade_out_ms: 30.0,
    });
    e.items.push_back(EdlItem::Dub {
        out_start: 48000,
        dub_start: 0,
        len: 480000,
        speed: None,
    });
    e.items.push_back(EdlItem::Dub {
        out_start: 528000,
        dub_start: 960000,
        len: 480000,
        speed: None,
    });
    TimeMap::from_edl(&e, 0.0, 0.02)
}

#[test]
fn srt_piecewise() {
    let text = std::fs::read_to_string(fixture("sample.srt")).unwrap();
    let (out, rep) = shift_srt(&text, &cut_map());
    println!("{out}\n{}", rep.describe());
    assert_eq!(
        (rep.events_in, rep.events_out, rep.dropped, rep.clamped),
        (4, 3, 1, 1)
    );
    assert!(out.contains("1\r\n00:00:06,020 --> 00:00:08,520\r\nПривіт, світе!\r\n"));
    assert!(
        out.contains("2\r\n00:00:10,020 --> 00:00:11,020\r\nStraddles the cut\r\nsecond line\r\n")
    );
    assert!(out.contains(
        "3\r\n00:00:16,270 --> 00:00:18,020 X1:10 X2:20 Y1:30 Y2:40\r\n<i>After the cut</i>"
    ));
    assert!(!out.contains("Inside the cut"));
}

#[test]
fn ass_piecewise_keeps_everything_else() {
    let text = std::fs::read_to_string(fixture("sample.ass")).unwrap();
    let (out, rep) = shift_ass(&text, &cut_map());
    println!("{out}\n{}", rep.describe());
    assert_eq!(
        (rep.events_in, rep.events_out, rep.dropped, rep.clamped),
        (4, 3, 1, 1)
    );
    assert!(out.contains(
        "Dialogue: 0,0:00:06.02,0:00:08.52,Default,,0,0,0,,Привіт, {\\i1}світе{\\i0}!\n"
    ));
    assert!(out.contains(
        "Comment: 0,0:00:10.02,0:00:11.02,Default,,0,0,0,,straddles, with commas, in text\n"
    ));
    assert!(out.contains(
        "Dialogue: 1,0:00:16.27,0:00:18.02,Default,Sign,0,0,0,,{\\pos(960,100)}After the cut\n"
    ));
    // Header and styles untouched.
    let head = |s: &str| s[..s.find("[Events]").unwrap()].to_string();
    assert_eq!(head(&out), head(&text));
}

#[test]
fn pgs_per_epoch() {
    let bytes = std::fs::read(fixture("sample.sup")).unwrap();
    let before = pgs::parse(&bytes).unwrap();
    assert_eq!(pgs::epochs(&before).len(), 3);
    let (out, rep) = shift_pgs(&bytes, &cut_map()).unwrap();
    println!("{}", rep.describe());
    assert_eq!(
        (rep.events_in, rep.events_out, rep.dropped, rep.epochs),
        (6, 4, 2, 2)
    );
    let after = pgs::parse(&out).unwrap();
    let eps = pgs::epochs(&after);
    assert_eq!(
        eps.len(),
        2,
        "epoch structure kept, the one in the cut dropped"
    );
    // Epoch 1: +1.02 s; epoch 3: 25.25 → 16.27 s. PTS−DTS kept, DTS 0 kept.
    let shifts = [(5.0, 6.02), (25.25, 16.27)];
    let old_eps = pgs::epochs(&before);
    for (k, (o, n)) in [(0usize, (0usize, shifts[0])), (1, (2, shifts[1]))] {
        let (old, new) = (&old_eps[o], &eps[k]);
        assert_eq!(old.len(), new.len());
        let d = ((n.1 - n.0) * 90000.0f64).round() as i64;
        for (a, b) in old.iter().flatten().zip(new.iter().flatten()) {
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.data, b.data);
            assert_eq!(b.pts as i64 - a.pts as i64, d);
            if a.dts == 0 {
                assert_eq!(b.dts, 0);
            } else {
                assert_eq!(a.pts - a.dts, b.pts - b.dts);
            }
        }
    }
    assert_eq!(eps[0][0][0].kind, SEG_PCS);
    assert_eq!(eps[0][0][0].composition_state(), Some(0x80));
}

#[test]
fn retime_scales_pgs_and_srt() {
    let mut e = Edl::new(48000, 1, 2);
    e.mode = Mode::Retime {
        num: 25025,
        den: 24000,
    };
    e.items.push_back(EdlItem::Dub {
        out_start: 0,
        dub_start: 0,
        len: 48000 * 60,
        speed: None,
    });
    let m = TimeMap::from_edl(&e, 0.0, 0.0);
    assert!(m.constant_shift().is_none());
    let k = 25025.0 / 24000.0;
    let (out, _) = shift_pgs(&std::fs::read(fixture("sample.sup")).unwrap(), &m).unwrap();
    let segs = pgs::parse(&out).unwrap();
    let first = &segs[0];
    assert_eq!(first.pts, (5.0f64 * k * 90000.0).round() as u32);
    let text = std::fs::read_to_string(fixture("sample.srt")).unwrap();
    let (s, _) = shift_srt(&text, &m);
    assert!(s.contains(&format!(
        "{} --> {}",
        text::format_srt_time(5.0 * k),
        text::format_srt_time(7.5 * k)
    )));
}

#[test]
fn constant_shift_is_reported_and_files_round_trip() {
    let mut e = Edl::new(48000, 1024, 2);
    e.items.push_back(EdlItem::Dub {
        out_start: 0,
        dub_start: 1024,
        len: 48000 * 100,
        speed: None,
    });
    let m = TimeMap::from_edl(&e, 0.0, 0.02);
    let c = m.constant_shift().unwrap();
    assert!((c - (0.02 - 1024.0 / 48000.0)).abs() < 1e-12, "{c}");
    let dir = tempfile::tempdir().unwrap();
    for f in ["sample.srt", "sample.ass", "sample.sup"] {
        let out = dir.path().join(f);
        let rep = shift_file(&fixture(f), &out, &TimeMap::shift(0.0)).unwrap();
        assert_eq!(rep.dropped, 0, "{f}");
        assert_eq!(
            std::fs::read(&out).unwrap(),
            std::fs::read(fixture(f)).unwrap(),
            "{f}: a zero shift is the identity"
        );
    }
}

/// Ad removal runs before the shift; everything else is kept.
#[test]
fn removal_then_shift() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.srt");
    std::fs::write(
        &src,
        "1\n00:00:02,000 --> 00:00:03,000\nOne\n\n2\n00:00:04,000 --> 00:00:05,000\nt.me/x\n\n3\n00:00:06,000 --> 00:00:07,000\nThree · www.x.ua\n",
    )
    .unwrap();
    let out = dir.path().join("b.srt");
    let r = Removal {
        drop: [1].into(),
        trim: [(2, vec![1])].into(),
        ..Default::default()
    };
    let rep = shift_file_with(&src, &out, &TimeMap::shift(1.0), &r).unwrap();
    assert_eq!(rep.events_out, 2);
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "1\n00:00:03,000 --> 00:00:04,000\nOne\n\n2\n00:00:07,000 --> 00:00:08,000\nThree\n\n"
    );
}
