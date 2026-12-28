//! Streaming DSP of the retime path: libsoxr retime of a whole track into
//! a cache file, rendering the sample-level EDL, the 4× true-peak meter and
//! the clip guard.

use std::path::Path;
use std::time::Instant;

use patch::{OutputModel, PcmSource};
use pcm::Rf64Writer;
use resample::{Quality, Ratio, Resampler};
use serde::{Deserialize, Serialize};

use crate::error::FpsError;

/// Frames per processing block.
pub const BLOCK: usize = 1 << 16;

/// 4× oversampled true-peak meter (BS.1770-style),
/// using libsoxr for the interpolation.
pub struct TruePeakMeter {
    up: Resampler,
    buf: Vec<f32>,
    pub true_peak: f32,
    pub sample_peak: f32,
}

impl TruePeakMeter {
    pub fn new(channels: usize) -> Result<Self, FpsError> {
        Ok(Self {
            up: Resampler::new(Ratio::new(4, 1), channels, Quality::High)?,
            buf: Vec::new(),
            true_peak: 0.0,
            sample_peak: 0.0,
        })
    }

    pub fn push(&mut self, x: &[f32]) -> Result<(), FpsError> {
        self.sample_peak = x.iter().fold(self.sample_peak, |m, v| m.max(v.abs()));
        self.buf.clear();
        self.up.process(x, &mut self.buf)?;
        self.true_peak = self.buf.iter().fold(self.true_peak, |m, v| m.max(v.abs()));
        Ok(())
    }

    /// Flushes and returns `(true peak dBTP, sample peak dBFS)`.
    pub fn finish(mut self) -> Result<(f64, f64), FpsError> {
        self.buf.clear();
        self.up.finish(&mut self.buf)?;
        self.true_peak = self.buf.iter().fold(self.true_peak, |m, v| m.max(v.abs()));
        let tp = self.true_peak.max(self.sample_peak);
        Ok((db(tp), db(self.sample_peak)))
    }
}

pub fn db(x: f32) -> f64 {
    20.0 * (x.max(1e-12) as f64).log10()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetimeStats {
    pub ratio: String,
    pub engine: String,
    pub input_frames: i64,
    pub output_frames: i64,
    pub secs: f64,
}

/// Resamples `src` (addressed in stream-frame samples, so its decoder lead
/// becomes leading silence) by `ratio` into an f32 RF64 at `out`: output
/// sample `j` is stream time `j / ratio`.
pub fn retime_to_file(
    src: &dyn PcmSource,
    ratio: Ratio,
    out: &Path,
) -> Result<RetimeStats, FpsError> {
    let t = Instant::now();
    let ch = src.channels();
    let total = src.frames() + src.lead().max(0);
    let mut rs = Resampler::new(ratio, ch, Quality::VeryHighSteep)?;
    let engine = rs.engine();
    let mut w = Rf64Writer::create(out, ch as u16, src.rate(), None)?;
    let mut buf = Vec::with_capacity(BLOCK * ch * 2);
    let mut s = 0i64;
    let mut written = 0i64;
    while s < total {
        let n = (total - s).min(BLOCK as i64) as usize;
        let x = src.read(s, n);
        buf.clear();
        rs.process(&x, &mut buf)?;
        w.write(&buf)?;
        written += (buf.len() / ch) as i64;
        s += n as i64;
    }
    buf.clear();
    rs.finish(&mut buf)?;
    w.write(&buf)?;
    written += (buf.len() / ch) as i64;
    w.finish()?;
    Ok(RetimeStats {
        ratio: ratio.to_string(),
        engine,
        input_frames: total,
        output_frames: written,
        secs: t.elapsed().as_secs_f64(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageStats {
    pub frames: i64,
    pub true_peak_dbtp: f64,
    pub sample_peak_dbfs: f64,
    pub secs: f64,
}

/// Renders the EDL's intended output `[0, out_len)` (sample precision,
/// crossfades and fill gains) into an f32 RF64, metering true peak.
pub fn render_stage(
    model: &OutputModel<'_>,
    out_len: i64,
    out: &Path,
) -> Result<StageStats, FpsError> {
    let t = Instant::now();
    let ch = model.channels();
    let mut w = Rf64Writer::create(out, ch as u16, model.edl.rate, None)?;
    let mut meter = TruePeakMeter::new(ch)?;
    let mut s = 0i64;
    while s < out_len {
        let n = (out_len - s).min(BLOCK as i64) as usize;
        let x = model.render(s, n);
        meter.push(&x)?;
        w.write(&x)?;
        s += n as i64;
    }
    w.finish()?;
    let (tp, sp) = meter.finish()?;
    Ok(StageStats {
        frames: out_len,
        true_peak_dbtp: tp,
        sample_peak_dbfs: sp,
        secs: t.elapsed().as_secs_f64(),
    })
}

/// The clip-guard decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipGuard {
    pub true_peak_dbtp: f64,
    /// Static gain applied (0 when the peak is ≤ −0.3 dBTP).
    pub gain_db: f64,
    pub dialnorm_before: Option<i8>,
    pub dialnorm_after: Option<i8>,
    pub notes: Vec<String>,
}

/// Trigger and target of the clip guard.
pub const CLIP_TRIGGER_DBTP: f64 = -0.3;
pub const CLIP_TARGET_DBTP: f64 = -1.0;

/// Smallest static gain bringing a true peak above −0.3 dBTP to −1 dBTP;
/// dialnorm moves by the same amount so the dialogue playback level stays.
/// With a dialnorm the gain is a whole dB (rounded towards more
/// attenuation), because dialnorm is an integer; DTS/AAC/FLAC get the
/// exact value.
pub fn clip_guard(true_peak_dbtp: f64, dialnorm: Option<i8>) -> ClipGuard {
    let mut notes = Vec::new();
    if true_peak_dbtp <= CLIP_TRIGGER_DBTP {
        return ClipGuard {
            true_peak_dbtp,
            gain_db: 0.0,
            dialnorm_before: dialnorm,
            dialnorm_after: dialnorm,
            notes,
        };
    }
    let exact = CLIP_TARGET_DBTP - true_peak_dbtp;
    let (gain, dn_after) = match dialnorm {
        Some(dn) => {
            let g = exact.floor();
            let want = dn as f64 + g;
            let after = want.max(-31.0) as i8;
            if want < -31.0 {
                notes.push(format!(
                    "dialnorm cannot go below −31: {dn} → −31; dialogue plays {:.0} dB quieter",
                    -31.0 - want
                ));
            }
            (g, Some(after))
        }
        None => {
            notes.push(format!(
                "no dialnorm in this format: the playback level drops by {:.2} dB",
                -exact
            ));
            (exact, None)
        }
    };
    notes.insert(
        0,
        format!(
            "true peak {true_peak_dbtp:+.2} dBTP > {CLIP_TRIGGER_DBTP} dBTP: static gain {gain:+.2} dB"
        ),
    );
    ClipGuard {
        true_peak_dbtp,
        gain_db: gain,
        dialnorm_before: dialnorm,
        dialnorm_after: dn_after,
        notes,
    }
}

/// Writes the encoder input: `pad_front` zero frames, the stage file × gain,
/// then `pad_back` zero frames (f32 RF64).
pub fn write_encoder_input(
    stage: &Path,
    gain_db: f64,
    pad_front: usize,
    pad_back: usize,
    out: &Path,
) -> Result<i64, FpsError> {
    let f = pcm::PcmFile::open(stage)?;
    let ch = f.channels();
    let g = 10f64.powf(gain_db / 20.0) as f32;
    let mut w = Rf64Writer::create(out, ch as u16, f.sample_rate(), None)?;
    w.write(&vec![0.0; pad_front * ch])?;
    let mut err = None;
    let mut scaled: Vec<f32> = Vec::new();
    f.for_each_chunk(BLOCK as u64, |start, x| {
        if err.is_some() {
            return;
        }
        // Stream: drop the stage pages behind us (bounded RSS).
        let n = (x.len() / ch) as u64;
        let r = if g == 1.0 {
            w.write(x)
        } else {
            scaled.clear();
            scaled.extend(x.iter().map(|v| v * g));
            w.write(&scaled)
        };
        if let Err(e) = r {
            err = Some(e);
        }
        f.release(start, n);
    });
    if let Some(e) = err {
        return Err(e.into());
    }
    w.write(&vec![0.0; pad_back * ch])?;
    w.finish()?;
    Ok(f.frames() as i64 + (pad_front + pad_back) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard() {
        let g = clip_guard(-0.5, Some(-27));
        assert_eq!(g.gain_db, 0.0);
        assert_eq!(g.dialnorm_after, Some(-27));
        let g = clip_guard(0.4, Some(-27));
        assert_eq!(g.gain_db, -2.0);
        assert_eq!(g.dialnorm_after, Some(-29));
        let g = clip_guard(-0.2, None);
        assert!((g.gain_db + 0.8).abs() < 1e-9);
        let g = clip_guard(0.5, Some(-30));
        assert_eq!(g.dialnorm_after, Some(-31));
        assert!(g.notes.iter().any(|n| n.contains("−31")));
    }

    #[test]
    fn true_peak_of_intersample_over() {
        // fs/4 sine with 45° phase: samples at ±0.707·A, true peak A.
        let a = 0.99f32;
        let x: Vec<f32> = (0..48000)
            .map(|i| {
                a * (std::f64::consts::PI / 2.0 * i as f64 + std::f64::consts::PI / 4.0).sin()
                    as f32
            })
            .collect();
        let mut m = TruePeakMeter::new(1).unwrap();
        for c in x.chunks(5000) {
            m.push(c).unwrap();
        }
        let (tp, sp) = m.finish().unwrap();
        assert!(
            (sp - db(a * std::f32::consts::FRAC_1_SQRT_2)).abs() < 0.01,
            "sample peak {sp}"
        );
        assert!((tp - db(a)).abs() < 0.1, "true peak {tp}");
    }
}
