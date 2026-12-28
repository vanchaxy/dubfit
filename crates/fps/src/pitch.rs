//! Pitch check of a retime render (QC "Pitch (retime)").
//!
//! The measurement itself lives in [`sync::pitch`] (variable speed also uses it to
//! classify variable-speed segments); this wraps it for PCM sources on a
//! common timeline.

use patch::PcmSource;
pub use sync::pitch::{PitchParams, PitchResult};
use sync::pitch::{measure, mono};

/// Pitch offset of `dub` vs `reference` over the given ranges of their
/// common timeline (stream-frame samples; for a retime render both are
/// output-timeline sources).
pub fn pitch_check(
    dub: &dyn PcmSource,
    reference: &dyn PcmSource,
    ranges: &[(i64, i64)],
    p: &PitchParams,
) -> PitchResult {
    let rate = dub.rate();
    let mut starts: Vec<i64> = Vec::new();
    for &(a, b) in ranges {
        let mut s = a;
        while s + p.fft as i64 <= b {
            starts.push(s);
            s += p.hop as i64;
        }
    }
    if starts.len() > p.max_frames {
        let step = starts.len() as f64 / p.max_frames as f64;
        starts = (0..p.max_frames)
            .map(|i| starts[(i as f64 * step) as usize])
            .collect();
    }
    let frames = starts.into_iter().map(|s| {
        (
            mono(&dub.read(s, p.fft), dub.channels()),
            mono(&reference.read(s, p.fft), reference.channels()),
        )
    });
    measure(frames, rate, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use patch::VecPcm;

    /// A "melody" of harmonic tones; the dub is the same melody shifted by
    /// `cents`, plus an unrelated "voice".
    fn signal(cents: f64, voice: bool) -> Vec<f32> {
        let rate = 48000.0;
        let k = 2f64.powf(cents / 1200.0);
        let notes = [220.0, 246.9, 261.6, 293.7, 329.6, 349.2, 392.0, 440.0];
        let n = 48000 * 30;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let f0 = notes[(t / 0.75) as usize % notes.len()] * k;
                let mut v = 0.0;
                for h in 1..6 {
                    v += (2.0 * std::f64::consts::PI * f0 * h as f64 * t).sin() / h as f64;
                }
                if voice {
                    let fv = 150.0 + 40.0 * (t * 1.3).sin();
                    v += 0.6 * (2.0 * std::f64::consts::PI * fv * t * (1.0 + 0.1 * t.sin())).sin();
                }
                (0.2 * v) as f32
            })
            .collect()
    }

    fn src(x: Vec<f32>) -> VecPcm {
        VecPcm {
            channels: 1,
            rate: 48000,
            lead: 0,
            data: x,
        }
    }

    #[test]
    fn finds_a_known_shift() {
        let r = src(signal(0.0, false));
        let n = r.data.len() as i64;
        for cents in [0.0, 73.0, -40.0] {
            let d = src(signal(cents, true));
            let res = pitch_check(&d, &r, &[(0, n)], &PitchParams::default());
            assert!(
                (res.offset_semitones * 100.0 - cents).abs() < 4.0,
                "{cents}: {}",
                res.message
            );
            assert_eq!(res.pass, cents.abs() < 30.0);
        }
    }
}
