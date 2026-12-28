//! The retime pipeline on synthetic signals with the ffmpeg stand-in
//! encoder (no DEE needed): one encode per output, frame-aligned to
//! output sample 0, the codec table rows, the clip guard with dialnorm,
//! and the TrueHD compatibility track. Skips without ffmpeg.

use std::path::Path;

use ::encode::EsDecoder;
use edl::{Edl, EdlItem, Gains, Mode};
use fps::*;
use patch::{FilePcm, PcmSource, VecPcm};
use pcm::CacheDir;
use probe::AudioCodec;
use tools::{ToolId, Tools};

/// The dev tools (`testkit`).
fn dev_tools() -> Tools {
    testkit::tools()
}

/// Deterministic noise bursts (good for alignment by correlation).
fn noise(frames: usize, ch: usize, seed: u64, amp: f32) -> Vec<f32> {
    let mut x = seed;
    (0..frames * ch)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let f = i / ch;
            let env = if (f / 4800).is_multiple_of(2) {
                1.0
            } else {
                0.15
            };
            ((x >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32 * amp * env
        })
        .collect()
}

struct Case {
    codec: AudioCodec,
    ch: u16,
    kbps: Option<u32>,
    dialnorm: Option<i8>,
    amp: f32,
}

/// Retimes `secs` of noise by 25025/24000 with a fill in the middle and
/// runs the whole job; returns the record and the stage-equivalent model.
fn run_case(c: &Case, dir: &Path, tools: &Tools) -> (RetimeRecord, Vec<f32>) {
    let ch = c.ch as usize;
    let rate = 48_000u32;
    let raw = VecPcm {
        channels: ch,
        rate,
        lead: 0,
        data: noise(rate as usize * 6, ch, 7, c.amp),
    };
    let cache = CacheDir::new(dir.join("cache")).unwrap();
    let rpath = dir.join("retimed.rf64");
    let ratio = Ratio::new(25025, 24000);
    let stats = retime_to_file(&raw, ratio, &rpath).unwrap();
    let retimed = FilePcm::new(pcm::PcmFile::open(&rpath).unwrap(), 0);
    let reference = VecPcm {
        channels: ch,
        rate,
        lead: 0,
        data: noise(rate as usize * 7, ch, 99, c.amp * 0.5),
    };
    let len = retimed.frames();
    let mut edl = Edl::new(rate, 1, c.ch);
    edl.mode = Mode::Retime {
        num: 25025,
        den: 24000,
    };
    let a = 48_000 * 2 + 17;
    let b = a + 24_000 + 5;
    edl.items = vec![
        EdlItem::Dub {
            out_start: 0,
            dub_start: 0,
            len: a,
            speed: None,
        },
        EdlItem::Fill {
            out_start: a,
            ref_start: a,
            len: b - a,
            gain: Gains::constant(vec![-3.0; ch]),
            xfade_in_ms: 30.0,
            xfade_out_ms: 30.0,
        },
        EdlItem::Dub {
            out_start: b,
            dub_start: b + 4800,
            len: len - b - 4800,
            speed: None,
        },
    ]
    .into_iter()
    .collect();
    edl.validate().unwrap();
    let src = SourceDesc {
        codec: c.codec.clone(),
        channels: c.ch,
        sample_rate: rate,
        bitrate_kbps: c.kbps,
        dialnorm_db: c.dialnorm,
        aac_object_type: None,
        vbr: false,
    };
    let out = dir.join(format!(
        "out.{}",
        choose_output(&src).unwrap().main.codec.extension()
    ));
    let p = plan(
        &edl,
        &src,
        "synthetic",
        &EncoderChoice::StandIn,
        tools,
        &out,
    )
    .unwrap();
    println!("{}", p.describe());
    let job = RetimeJob {
        edl: &edl,
        plan: &p,
        retimed: &retimed,
        retime_stats: stats,
        retimed_from_cache: false,
        reference: &reference,
        tools,
        cache: &cache,
        out: &out,
        pitch: None,
        tempo: vec![],
    };
    let rec = run(&job).unwrap();
    let model = patch::OutputModel::new(&edl, &retimed, &reference).unwrap();
    let intended = model.render(0, edl.out_len() as usize);
    (rec, intended)
}

/// Lag (in samples) at which `y` best matches `x` (channel 0), searching
/// ±`r`, using a window in the middle.
fn best_lag(x: &[f32], xc: usize, y: &[f32], yc: usize, r: i64) -> (i64, f64) {
    let at = 96_000usize;
    let w = 9_600usize;
    let mut best = (0i64, f64::MIN);
    for lag in -r..=r {
        let mut s = 0.0;
        let (mut ex, mut ey) = (0.0, 0.0);
        for i in 0..w {
            let j = (at + i) as i64 + lag;
            if j < 0 || (j as usize) * yc >= y.len() {
                continue;
            }
            let a = x[(at + i) * xc] as f64;
            let b = y[j as usize * yc] as f64;
            s += a * b;
            ex += a * a;
            ey += b * b;
        }
        let c = s / (ex * ey).sqrt().max(1e-12);
        if c > best.1 {
            best = (lag, c);
        }
    }
    best
}

fn decode(tools: &Tools, p: &Path, dir: &Path) -> ::encode::DecodedEs {
    ::encode::FfmpegEsDecoder::new(tools.clone())
        .decode(p, dir)
        .unwrap()
}

#[test]
fn retime_outputs_are_frame_aligned_and_follow_the_table() {
    let tools = dev_tools();
    if !tools.is_available(ToolId::Ffmpeg) {
        eprintln!("skipping: no ffmpeg");
        return;
    }
    let cases = [
        // AAC 2.0 → AAC (stand-in for qaac), hot: clip guard without dialnorm.
        Case {
            codec: AudioCodec::Aac {
                profile: Some("LC".into()),
            },
            ch: 2,
            kbps: Some(160),
            dialnorm: None,
            amp: 1.0,
        },
        // AC3 2.0 → DD (stand-in for DEE), hot: whole-dB gain, dialnorm moved.
        Case {
            codec: AudioCodec::Ac3,
            ch: 2,
            kbps: Some(224),
            dialnorm: Some(-27),
            amp: 1.0,
        },
        // FLAC 2.0 → FLAC (sample exact).
        Case {
            codec: AudioCodec::Flac,
            ch: 2,
            kbps: None,
            dialnorm: None,
            amp: 0.3,
        },
        // PCM 5.1 → TrueHD (stand-in) + DD 640 compatibility track.
        Case {
            codec: AudioCodec::Pcm,
            ch: 6,
            kbps: None,
            dialnorm: None,
            amp: 0.3,
        },
    ];
    for c in &cases {
        let dir = tempfile::tempdir().unwrap();
        let (rec, intended) = run_case(c, dir.path(), &tools);
        let g = 10f32.powf(rec.guard.gain_db as f32 / 20.0);
        println!(
            "{:?}: guard {:?}, tracks {:?}",
            c.codec,
            rec.guard,
            rec.tracks
                .iter()
                .map(|t| (t.target.codec, t.dropped_units, t.kept_units))
                .collect::<Vec<_>>()
        );
        if c.amp >= 1.0 {
            assert!(rec.guard.true_peak_dbtp > -0.3);
            assert!(rec.guard.gain_db < 0.0);
            assert!(rec.guard.true_peak_dbtp + rec.guard.gain_db <= -1.0 + 1e-9);
            if c.dialnorm.is_some() {
                assert_eq!(rec.guard.gain_db.fract(), 0.0);
                assert_eq!(
                    rec.guard.dialnorm_after,
                    Some((-27.0 + rec.guard.gain_db).max(-31.0) as i8)
                );
            }
        } else {
            assert_eq!(rec.guard.gain_db, 0.0);
        }
        for t in &rec.tracks {
            let d = decode(&tools, &t.path, dir.path());
            let ch = c.ch as usize;
            // Decoder lead (frame codecs drop nothing or one frame).
            let lead = if t.kept_units > 0 {
                let n = if t.target.codec == OutCodec::Aac {
                    1024
                } else {
                    1536
                };
                t.kept_units * n - d.frames() as i64
            } else {
                0
            };
            let scaled: Vec<f32> = intended.iter().map(|v| v * g).collect();
            let (lag, corr) = best_lag(&scaled, ch, &d.samples, d.channels, 64);
            println!(
                "  {:?} {:?}: decoded {} frames, lead {lead}, lag {lag}, corr {corr:.3}",
                t.target.role,
                t.target.codec,
                d.frames()
            );
            assert_eq!(d.channels, ch);
            if t.aligned {
                assert_eq!(lag + lead, 0, "{:?} not frame-aligned", t.target.codec);
                // Lossy codecs low-pass the white noise; alignment is the lag.
                assert!(corr > 0.6, "{:?}: corr {corr}", t.target.codec);
            }
            if t.target.codec == OutCodec::Flac {
                assert_eq!(d.frames() as i64, rec.stage.frames);
                assert!(corr > 0.99999);
            }
        }
        if c.ch == 6 {
            assert_eq!(rec.tracks.len(), 2);
            assert_eq!(rec.tracks[1].target.role, Role::Compatibility);
            assert_eq!(rec.tracks[1].target.codec, OutCodec::Dd);
            assert_eq!(rec.tracks[1].target.bitrate_kbps, Some(640));
        }
    }
}

#[test]
fn plan_is_blocked_without_dee_for_real_dolby() {
    let tools = dev_tools();
    let mut edl = Edl::new(48_000, 1, 6);
    edl.mode = Mode::Retime {
        num: 25025,
        den: 24000,
    };
    edl.items.push_back(EdlItem::Dub {
        out_start: 0,
        dub_start: 0,
        len: 48_000,
        speed: None,
    });
    let src = SourceDesc {
        codec: AudioCodec::Dts {
            hd: Some("DTS-HD MA".into()),
        },
        channels: 6,
        sample_rate: 48_000,
        bitrate_kbps: Some(3000),
        dialnorm_db: None,
        aac_object_type: None,
        vbr: false,
    };
    let p = plan(
        &edl,
        &src,
        "eac3to",
        &EncoderChoice::Real,
        &tools,
        Path::new("/tmp/x.ec3"),
    )
    .unwrap();
    println!("{}", p.describe());
    assert_eq!(p.output.main.codec, OutCodec::Ddp);
    assert_eq!(p.output.main.bitrate_kbps, Some(1024));
    if !tools.is_available(ToolId::Deew) {
        assert!(
            p.blocked
                .iter()
                .any(|b| b.contains("Dolby encoder not set up")),
            "{:?}",
            p.blocked
        );
    }
}
