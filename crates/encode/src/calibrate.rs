//! Encoder delay calibration with an impulse and the
//! elementary-stream decoder used for it.
//!
//! The delay `D` is defined in stream-frame terms: input sample `i` comes
//! out at **stream sample** `i + D` of the encoded stream (unit `u` spans
//! `[u·N, (u+1)·N)`), independent of what a particular decoder drops at
//! the head. It is measured by encoding a windowed burst at a known
//! position, decoding, locating the burst by cross-correlation and adding
//! the decoder's own lead (`units·N − decoded samples`). qaac (Apple AAC)
//! measures 2112; deew compensates DEE's 256 and should give 0.

use std::path::{Path, PathBuf};
use std::time::Duration;

use pcm::CacheDir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tools::{ToolId, Tools};

use crate::encoders::Encoder;
use crate::error::{EncodeError, io_err};
use crate::params::EncodeParams;
use crate::wav::write_f32;

/// Decodes an elementary stream to interleaved f32 at its native rate.
pub trait EsDecoder: Send + Sync {
    fn decode(&self, es: &Path, scratch: &Path) -> Result<DecodedEs, EncodeError>;
}

#[derive(Debug, Clone)]
pub struct DecodedEs {
    pub channels: usize,
    pub rate: u32,
    pub samples: Vec<f32>,
}

impl DecodedEs {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }
}

/// ffmpeg (`-drc_scale 0`, float output).
pub struct FfmpegEsDecoder {
    tools: Tools,
}

impl FfmpegEsDecoder {
    pub fn new(tools: Tools) -> Self {
        Self { tools }
    }
}

impl EsDecoder for FfmpegEsDecoder {
    fn decode(&self, es: &Path, scratch: &Path) -> Result<DecodedEs, EncodeError> {
        let out = scratch.join(format!(
            "{}.dec.wav",
            es.file_name().unwrap_or_default().to_string_lossy()
        ));
        self.tools
            .command(ToolId::Ffmpeg)?
            .args(["-nostdin", "-y", "-v", "error", "-drc_scale", "0", "-i"])
            .path_arg(es)
            .args(["-c:a", "pcm_f32le", "-f", "wav"])
            .path_arg(&out)
            .timeout(Duration::from_secs(600))
            .run_checked()?;
        let f = pcm::PcmFile::open(&out)?;
        let d = DecodedEs {
            channels: f.channels(),
            rate: f.sample_rate(),
            samples: f.read_interleaved(0, f.frames()),
        };
        drop(f);
        let _ = std::fs::remove_file(&out);
        Ok(d)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub encoder: String,
    /// Input sample `i` → encoded stream sample `i + delay_samples`.
    pub delay_samples: i64,
    /// Samples the decoder dropped at the head of the calibration stream.
    pub decoder_lead: i64,
    /// `impulse` or `known` (test doubles).
    pub method: String,
    /// Normalised correlation of the located burst (impulse method).
    pub match_score: f64,
}

impl Calibration {
    /// Whole units the encoder emits before input sample 0's unit:
    /// `ceil(D / N)`.
    pub fn lead_units(&self, frame_samples: u32) -> i64 {
        let n = frame_samples as i64;
        (self.delay_samples + n - 1).div_euclid(n)
    }
}

const BURST_LEN: usize = 96;
/// Burst position: not frame-aligned for 1024/1536/512 grids.
const BURST_AT: usize = 9_000 + 337;

fn burst() -> Vec<f32> {
    (0..BURST_LEN)
        .map(|i| {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / BURST_LEN as f64).cos();
            (w * (2.0 * std::f64::consts::PI * i as f64 / 6.0).sin() * 0.5) as f32
        })
        .collect()
}

/// Locates `pattern` in `x`: (index, normalised correlation).
pub fn locate(x: &[f32], pattern: &[f32]) -> Option<(usize, f64)> {
    if x.len() < pattern.len() {
        return None;
    }
    let pe: f64 = pattern.iter().map(|v| (*v as f64).powi(2)).sum();
    let mut best = (0usize, f64::MIN);
    for i in 0..=x.len() - pattern.len() {
        let w = &x[i..i + pattern.len()];
        let c: f64 = w
            .iter()
            .zip(pattern)
            .map(|(a, b)| *a as f64 * *b as f64)
            .sum();
        if c > best.1 {
            let we: f64 = w.iter().map(|v| (*v as f64).powi(2)).sum();
            let score = c / (pe * we).sqrt().max(1e-30);
            if score > 0.5 {
                best = (i, c);
            }
        }
    }
    if best.1 == f64::MIN {
        return None;
    }
    let w = &x[best.0..best.0 + pattern.len()];
    let we: f64 = w.iter().map(|v| (*v as f64).powi(2)).sum();
    Some((best.0, best.1 / (pe * we).sqrt().max(1e-30)))
}

fn key_hash(s: &str) -> String {
    hex::encode(&Sha256::digest(s.as_bytes())[..10])
}

/// Measures (or loads the cached) encoder delay for `p`.
pub fn calibrate(
    enc: &dyn Encoder,
    p: &EncodeParams,
    decoder: &dyn EsDecoder,
    cache: &CacheDir,
) -> Result<Calibration, EncodeError> {
    let identity = enc.identity(p);
    if let Some(d) = enc.known_delay(p) {
        return Ok(Calibration {
            encoder: identity,
            delay_samples: d,
            decoder_lead: 0,
            method: "known".into(),
            match_score: 1.0,
        });
    }
    let name = format!("{}-v1.json", key_hash(&identity));
    if let Some(path) = cache.get("calibration", &name)
        && let Ok(b) = std::fs::read(&path)
        && let Ok(c) = serde_json::from_slice::<Calibration>(&b)
    {
        return Ok(c);
    }
    let scratch = cache.scratch_dir("calibrate")?;
    let res = measure(enc, p, decoder, &scratch, identity);
    let _ = std::fs::remove_dir_all(&scratch);
    let cal = res?;
    let json = serde_json::to_vec_pretty(&cal)?;
    cache.get_or_produce("calibration", &name, |tmp: &Path| {
        std::fs::write(tmp, &json).map_err(io_err(tmp))
    })?;
    Ok(cal)
}

fn measure(
    enc: &dyn Encoder,
    p: &EncodeParams,
    decoder: &dyn EsDecoder,
    scratch: &Path,
    identity: String,
) -> Result<Calibration, EncodeError> {
    let ch = p.channels.max(1) as usize;
    let frames = (p.sample_rate as usize).max(BURST_AT * 2);
    let mut x = vec![0f32; frames * ch];
    for (frame, v) in x[BURST_AT * ch..].chunks_exact_mut(ch).zip(burst()) {
        frame.fill(v);
    }
    let wav = scratch.join("impulse.wav");
    write_f32(&wav, p.sample_rate, ch as u16, &x)?;
    let es: PathBuf = scratch.join(format!("impulse.{}", p.codec.extension()));
    enc.encode(&wav, &es, p)?;
    let data = std::fs::read(&es).map_err(io_err(&es))?;
    let index = bitstream::scan(&data)?;
    let dec = decoder.decode(&es, scratch)?;
    let ch0: Vec<f32> = dec
        .samples
        .iter()
        .step_by(dec.channels.max(1))
        .copied()
        .collect();
    let (pos, score) = locate(&ch0, &burst()).ok_or_else(|| {
        EncodeError::Calibration(format!("burst not found in {} decoded samples", ch0.len()))
    })?;
    let lead = index.total_samples() as i64 - ch0.len() as i64;
    let delay = pos as i64 + lead - BURST_AT as i64;
    if !(-8192..=16384).contains(&delay) {
        return Err(EncodeError::Calibration(format!(
            "implausible delay {delay} (burst at {pos}, lead {lead})"
        )));
    }
    Ok(Calibration {
        encoder: identity,
        delay_samples: delay,
        decoder_lead: lead,
        method: "impulse".into(),
        match_score: score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_finds_shifted_burst() {
        let b = burst();
        let mut x = vec![0f32; 20_000];
        for (i, v) in b.iter().enumerate() {
            x[12_345 + i] = v * 0.7;
        }
        // Mild noise.
        for (i, v) in x.iter_mut().enumerate() {
            *v += ((i * 7919) % 97) as f32 * 1e-5;
        }
        let (pos, score) = locate(&x, &b).unwrap();
        assert_eq!(pos, 12_345);
        assert!(score > 0.99);
        assert!(locate(&vec![0f32; 1000], &b).is_none());
    }

    #[test]
    fn lead_units_rounds_up() {
        let c = |d| Calibration {
            encoder: String::new(),
            delay_samples: d,
            decoder_lead: 0,
            method: String::new(),
            match_score: 1.0,
        };
        assert_eq!(c(2112).lead_units(1024), 3);
        assert_eq!(c(0).lead_units(1024), 0);
        assert_eq!(c(1024).lead_units(1024), 1);
        assert_eq!(c(256).lead_units(1536), 1);
    }
}
