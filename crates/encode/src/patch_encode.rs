//! Encoding a frame-aligned patch.
//!
//! The patch keeps output frames `[a, b)`. The encoder input is the
//! intended output PCM from `(a − pre − c)·N + D` to `(b + post)·N`, where
//! `D` is the calibrated delay and `c = ceil(D/N)`: encoder unit `m` then
//! covers exactly output frame `a − pre − c + m`, so units
//! `[c + pre, c + pre + (b − a))` are the kept frames, on the source frame
//! grid. The `pre`/`post` roll frames give the kept frames their MDCT
//! history and future and are dropped.

use std::path::Path;

use bitstream::FrameIndex;
use serde::{Deserialize, Serialize};

use crate::calibrate::Calibration;
use crate::encoders::{EncodeLog, Encoder};
use crate::error::{EncodeError, io_err};
use crate::params::EncodeParams;
use crate::wav::write_f32;

/// Frame range and roll of one patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchSpan {
    /// First kept output frame.
    pub a: i64,
    /// End (exclusive) of kept output frames.
    pub b: i64,
    pub pre: i64,
    pub post: i64,
}

impl PatchSpan {
    /// Encoder input range in output samples: `(start, frames)`.
    pub fn input_range(&self, cal: &Calibration, n: u32) -> (i64, usize) {
        let n = n as i64;
        let c = cal.lead_units(n as u32);
        let start = (self.a - self.pre - c) * n + cal.delay_samples;
        let end = (self.b + self.post) * n;
        (start, (end - start).max(0) as usize)
    }

    /// Kept encoder units.
    pub fn kept_units(&self, cal: &Calibration, n: u32) -> std::ops::Range<usize> {
        let first = (cal.lead_units(n) + self.pre) as usize;
        first..first + (self.b - self.a) as usize
    }
}

#[derive(Debug, Clone)]
pub struct EncodedPatch {
    pub span: PatchSpan,
    /// The kept units, back to back.
    pub bytes: Vec<u8>,
    pub index: FrameIndex,
    pub log: EncodeLog,
    /// Units the encoder produced in total.
    pub produced_units: usize,
}

/// Renders the input with `render(out_start, frames) -> interleaved`,
/// encodes it in `scratch` and cuts out the kept units.
pub fn encode_patch(
    enc: &dyn Encoder,
    cal: &Calibration,
    p: &EncodeParams,
    span: PatchSpan,
    render: &dyn Fn(i64, usize) -> Vec<f32>,
    scratch: &Path,
    tag: &str,
) -> Result<EncodedPatch, EncodeError> {
    let (start, frames) = span.input_range(cal, p.frame_samples);
    let pcm = render(start, frames);
    if pcm.len() != frames * p.channels as usize {
        return Err(EncodeError::Output(format!(
            "patch PCM has {} samples, expected {}",
            pcm.len(),
            frames * p.channels as usize
        )));
    }
    let wav = scratch.join(format!("{tag}.wav"));
    write_f32(&wav, p.sample_rate, p.channels, &pcm)?;
    let es = scratch.join(format!("{tag}.{}", p.codec.extension()));
    let log = enc.encode(&wav, &es, p)?;
    let data = std::fs::read(&es).map_err(io_err(&es))?;
    let index = bitstream::scan(&data)?;
    let keep = span.kept_units(cal, p.frame_samples);
    if index.units.len() < keep.end {
        return Err(EncodeError::Output(format!(
            "{tag}: encoder produced {} units, need {}",
            index.units.len(),
            keep.end
        )));
    }
    if !index.is_clean() {
        return Err(EncodeError::Output(format!(
            "{tag}: encoder output is not clean"
        )));
    }
    let r = index.units_byte_range(keep.clone());
    let bytes = data[r.start as usize..r.end as usize].to_vec();
    let kept_index = bitstream::scan_as(index.codec, &bytes)?;
    let _ = std::fs::remove_file(&wav);
    let _ = std::fs::remove_file(&es);
    Ok(EncodedPatch {
        span,
        bytes,
        index: kept_index,
        log,
        produced_units: index.units.len(),
    })
}
