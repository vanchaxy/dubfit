//! Silence frames (the EDL's `Silence(n)`).
//!
//! AC3/E-AC3: one frame of DEE-encoded digital silence with the stream's
//! exact parameters. AAC: the same idea with the AAC encoder (qaac) at the
//! source profile/bitrate/mode/rate. In both cases a steady-state unit from
//! the middle of a 1.5 s encode is taken (no priming or flush state) and
//! cached per encoder identity + parameters. DTS uses copied frames instead
//! (`bitstream::select_copied_frame`).

use std::path::Path;

use pcm::CacheDir;
use sha2::{Digest, Sha256};

use crate::calibrate::EsDecoder;
use crate::encoders::Encoder;
use crate::error::{EncodeError, io_err};
use crate::params::{EncodeParams, TargetCodec};
use crate::wav::write_f32;

#[derive(Debug, Clone)]
pub struct SilenceFrame {
    /// Exactly one access unit.
    pub bytes: Vec<u8>,
    pub from_cache: bool,
    /// Peak of the decoded unit in dBFS, when it was verified.
    pub peak_dbfs: Option<f32>,
}

/// Returns the cached silence unit for `p`, encoding it on first use.
/// With a `decoder`, the encode is decoded and the chosen unit must be
/// digital silence (peak < −90 dBFS).
pub fn silence_unit(
    enc: &dyn Encoder,
    p: &EncodeParams,
    decoder: Option<&dyn EsDecoder>,
    cache: &CacheDir,
) -> Result<SilenceFrame, EncodeError> {
    if p.codec == TargetCodec::Dts {
        return Err(EncodeError::Unsupported(
            "DTS silence uses copied frames (select_copied_frame), not an encode".into(),
        ));
    }
    let id = enc.identity(p);
    let name = format!(
        "{}-v1.bin",
        hex::encode(&Sha256::digest(id.as_bytes())[..10])
    );
    if let Some(path) = cache.get("silence", &name) {
        let bytes = std::fs::read(&path).map_err(io_err(&path))?;
        return Ok(SilenceFrame {
            bytes,
            from_cache: true,
            peak_dbfs: None,
        });
    }
    let scratch = cache.scratch_dir("silence")?;
    let res = make(enc, p, decoder, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    let (bytes, peak) = res?;
    cache.get_or_produce("silence", &name, |tmp: &Path| {
        std::fs::write(tmp, &bytes).map_err(io_err(tmp))
    })?;
    Ok(SilenceFrame {
        bytes,
        from_cache: false,
        peak_dbfs: peak,
    })
}

fn make(
    enc: &dyn Encoder,
    p: &EncodeParams,
    decoder: Option<&dyn EsDecoder>,
    scratch: &Path,
) -> Result<(Vec<u8>, Option<f32>), EncodeError> {
    let ch = p.channels.max(1) as usize;
    let frames = p.sample_rate as usize * 3 / 2;
    let wav = scratch.join("silence.wav");
    write_f32(&wav, p.sample_rate, ch as u16, &vec![0f32; frames * ch])?;
    let es = scratch.join(format!("silence.{}", p.codec.extension()));
    enc.encode(&wav, &es, p)?;
    let data = std::fs::read(&es).map_err(io_err(&es))?;
    let index = bitstream::scan(&data)?;
    if index.units.len() < 5 || !index.is_clean() {
        return Err(EncodeError::Output(format!(
            "silence encode gave {} units (clean: {})",
            index.units.len(),
            index.is_clean()
        )));
    }
    let mid = index.units.len() / 2;
    let unit = index.unit_bytes(&data, mid).to_vec();
    let mut peak = None;
    if let Some(dec) = decoder {
        let d = dec.decode(&es, scratch)?;
        let n = p.frame_samples as usize;
        let lead = index.total_samples() as i64 - d.frames() as i64;
        let start = (mid * n) as i64 - lead;
        if start >= 0 {
            let s = start as usize * d.channels;
            let e = (s + n * d.channels).min(d.samples.len());
            let pk = pcm::peak_dbfs(&d.samples[s..e]);
            if pk > -90.0 {
                return Err(EncodeError::Output(format!(
                    "silence unit decodes to {pk:.1} dBFS"
                )));
            }
            peak = Some(pk);
        }
    }
    Ok((unit, peak))
}

/// DTS silence by the copied-frame method.
#[derive(Debug, Clone)]
pub struct DtsSilence {
    pub copied: bitstream::CopiedFrame,
    /// The unit's bytes (core + extension substreams).
    pub bytes: Vec<u8>,
    /// Peak of 8 repeats of the unit decoded on their own (the decode-peak
    /// check), dBFS.
    pub decoded_peak_dbfs: Option<f32>,
}

/// Picks the unit with `bitstream::select_copied_frame` (`peak_dbfs(unit)`
/// comes from decoded PCM of the stream) and, with a decoder, verifies that
/// a run of the copied unit decodes below the silence threshold.
/// `NotFound` is returned as is: the caller falls back to a container delay
/// (leading delay) or a patch from the reference (mid-stream gap).
pub fn dts_copied_silence(
    index: &bitstream::FrameIndex,
    data: &[u8],
    peak_dbfs: impl FnMut(usize) -> Option<f32>,
    decoder: Option<&dyn EsDecoder>,
    scratch: &Path,
) -> Result<DtsSilence, EncodeError> {
    let search = bitstream::CopiedFrameSearch::default();
    let copied = bitstream::select_copied_frame(index, &search, peak_dbfs)
        .map_err(|e| EncodeError::Unsupported(format!("DTS copied-frame silence: {e}")))?;
    let bytes = index.unit_bytes(data, copied.unit).to_vec();
    let mut decoded_peak_dbfs = None;
    if let Some(dec) = decoder {
        let es = scratch.join("dts-silence-check.dts");
        let run: Vec<u8> = bytes
            .iter()
            .copied()
            .cycle()
            .take(bytes.len() * 8)
            .collect();
        std::fs::write(&es, &run).map_err(io_err(&es))?;
        let d = dec.decode(&es, scratch)?;
        let _ = std::fs::remove_file(&es);
        let pk = d.samples.iter().fold(0f32, |m, v| m.max(v.abs()));
        let db = 20.0 * pk.max(1e-12).log10();
        if db >= search.silence_threshold_dbfs {
            return Err(EncodeError::Output(format!(
                "copied DTS unit {} decodes to {db:.1} dBFS, not silence",
                copied.unit
            )));
        }
        decoded_peak_dbfs = Some(db);
    }
    Ok(DtsSilence {
        copied,
        bytes,
        decoded_peak_dbfs,
    })
}
