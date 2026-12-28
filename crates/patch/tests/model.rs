//! Output model: mapping, gains, equal-power crossfades, placement.

use edl::{Edl, EdlItem, EdlOp, Gains};
use patch::*;

const N: i64 = 1024;

fn ramp_pcm(frames: usize, ch: usize, scale: f32, lead: i64) -> VecPcm {
    VecPcm {
        channels: ch,
        rate: 48_000,
        lead,
        data: (0..frames * ch).map(|i| (i / ch) as f32 * scale).collect(),
    }
}

fn const_pcm(frames: usize, ch: usize, v: f32) -> VecPcm {
    VecPcm {
        channels: ch,
        rate: 48_000,
        lead: 0,
        data: vec![v; frames * ch],
    }
}

fn edl(items: Vec<EdlItem>) -> Edl {
    let mut e = Edl::new(48_000, 1024, 2);
    e.items = items.into_iter().collect();
    e.validate().unwrap();
    e
}

#[test]
fn dub_mapping_respects_offset_and_lead() {
    // Dub decoded index = stream sample − 1024.
    let dub = ramp_pcm(100_000, 2, 1.0, 1024);
    let r = const_pcm(100_000, 2, 0.0);
    let e = edl(vec![EdlItem::Dub {
        out_start: 0,
        dub_start: 3 * N,
        len: 50 * N,
        speed: None,
    }]);
    let m = OutputModel::new(&e, &dub, &r).unwrap();
    let v = m.render(100, 4);
    // out 100 → dub stream 3172 → decoded 2148.
    assert_eq!(&v[..4], &[2148.0, 2148.0, 2149.0, 2149.0]);
}

#[test]
fn crossfade_is_equal_power_and_gain_applies() {
    let dub = const_pcm(200_000, 2, 1.0);
    let r = const_pcm(200_000, 6, 0.5);
    let e = edl(vec![
        EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: 40 * N,
            speed: None,
        },
        EdlItem::Fill {
            out_start: 40 * N,
            ref_start: 40 * N,
            len: 40 * N,
            gain: Gains::constant(vec![-6.0206, -6.0206]),
            xfade_in_ms: 30.0,
            xfade_out_ms: 30.0,
        },
        EdlItem::Dub {
            out_start: 80 * N,
            dub_start: 80 * N,
            len: 40 * N,
            speed: None,
        },
    ]);
    let m = OutputModel::new(&e, &dub, &r).unwrap();
    assert!(m.map.description.contains("Lo/Ro"));
    // Fill level: 5.1 at 0.5 → Lo = 0.5·(1 + 2·0.7071) = 1.207, × 0.5 gain.
    let fill = 0.5 * (1.0 + 2.0 * std::f32::consts::FRAC_1_SQRT_2) * 0.5;
    let v = m.render(60 * N, 1);
    assert!((v[0] - fill).abs() < 1e-3, "{}", v[0]);
    // Across the 30 ms (1440-sample) fade weights obey sin² + cos² = 1.
    let b = 40 * N;
    for p in [b - 720, b - 300, b, b + 300, b + 719] {
        let w0 = m.weight(0, p);
        let w1 = m.weight(1, p);
        assert!((w0 * w0 + w1 * w1 - 1.0).abs() < 1e-5, "{p}: {w0} {w1}");
    }
    assert_eq!(m.weight(0, b + 720), 0.0);
    assert_eq!(m.weight(1, b - 721), 0.0);
    assert_eq!(m.weight(1, b + 720), 1.0);
}

#[test]
fn quiet_point_moves_fill_boundary() {
    // Dub is loud except a quiet notch 100 ms after the fill end.
    let frames = 300 * 1024;
    let mut d = const_pcm(frames, 2, 0.5);
    let notch = 61 * 1024 + 4800;
    for f in notch - 1500..notch + 1500 {
        d.data[f * 2] = 0.001;
        d.data[f * 2 + 1] = 0.001;
    }
    let r = const_pcm(frames, 2, 0.1);
    let mut e = edl(vec![
        EdlItem::Fill {
            out_start: 0,
            ref_start: 0,
            len: 61 * N,
            gain: Gains::unity(2),
            xfade_in_ms: 0.0,
            xfade_out_ms: 30.0,
        },
        EdlItem::Dub {
            out_start: 61 * N,
            dub_start: 61 * N,
            len: 200 * N,
            speed: None,
        },
    ]);
    let moves = {
        let m = OutputModel::new(&e, &d, &r).unwrap();
        place_fill_boundaries(&m, &PlaceParams::default())
    };
    assert_eq!(moves.len(), 1);
    let (op, pl) = &moves[0];
    assert!(
        pl.to > pl.from && (pl.to - notch as i64).abs() <= 512,
        "{pl:?}"
    );
    op.apply(&mut e).unwrap();
    assert_eq!(e.items[1].dub_offset(), Some(0));
    let _ = EdlOp::MoveBoundary {
        boundary: 1,
        delta: 0,
    };
}

#[test]
fn channel_maps() {
    assert!(ChannelMap::new(2, 6).unwrap().warning.is_some());
    assert!(ChannelMap::new(6, 4).is_err());
    let dm = ChannelMap::dual_mono(2);
    assert_eq!(dm.apply(&[1.0, 0.0]), vec![0.5, 0.5]);
}
