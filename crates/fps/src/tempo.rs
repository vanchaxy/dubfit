//! The tempo part of the speed/tempo split: every EDL
//! item with a tempo part T gets its dub stretch rendered through
//! `sox tempo T` (WSOLA, pitch preserved), float32 WAV in and out at the
//! dub's native rate. The libsoxr resample by the rest (S = R/T) happens in
//! the stage render (`patch::OutputModel` with [`patch::TempoSource`]).
//! Order: tempo first, then speed — one decode, one PCM chain, one encode.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;

use edl::{Edl, EdlItem};
use patch::{FilePcm, PcmSource};
use serde::{Deserialize, Serialize};
use tools::{ToolId, Tools};

use crate::error::FpsError;

/// Output seconds of dub rendered beyond each item edge (crossfades,
/// quiet-point moves).
const MARGIN_SECS: f64 = 2.0;

/// One `sox tempo` render: its sample `m` is dub native sample
/// `n0 + m/T` (T = `tempo.0/tempo.1`, the stretch).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempoRecord {
    pub item: usize,
    /// T as `num/den` and its decimal as passed to sox.
    pub tempo: (i64, i64),
    pub factor: String,
    /// Native dub sample of the render's first sample, and its length.
    pub n0: i64,
    pub frames: i64,
    pub command: String,
    pub from_cache: bool,
    pub secs: f64,
    /// Measured render latency, compensated in the mapping (ms).
    #[serde(default)]
    pub latency_ms: f64,
}

/// A prepared tempo render (owned PCM).
pub struct TempoPcm {
    pub pcm: FilePcm,
    pub n0: i64,
    pub t: (i64, i64),
    /// Measured latency of the render (its samples), see [`latency`].
    pub lag: i64,
}

impl TempoPcm {
    pub fn source(&self) -> patch::TempoSource<'_> {
        patch::TempoSource {
            pcm: &self.pcm,
            n0: self.n0,
            t: self.t,
            lag: self.lag,
        }
    }
}

/// The latency of a `sox tempo` render (samples of the render): WSOLA
/// places its output a few ms off the linear map, in a direction that
/// depends on T. Measured, not assumed: onset envelopes (1 ms) of the
/// input, time-scaled by T, against the render over up to 120 s in the
/// middle, cross-correlated within ±60 ms.
pub fn latency(input: &dyn PcmSource, n0: i64, render: &dyn PcmSource, t: f64) -> i64 {
    let rate = render.rate();
    let sr = rate as f64;
    let frames = render.frames();
    let len = ((120.0 * sr) as i64).min(frames / 2);
    if len < (10.0 * sr) as i64 {
        return 0;
    }
    let m0 = (frames - len) / 2;
    let mono = |x: Vec<f32>, ch: usize| -> Vec<f32> {
        x.chunks(ch)
            .map(|f| f.iter().sum::<f32>() / ch as f32)
            .collect()
    };
    let out = mono(render.read_decoded(m0, len as usize), render.channels());
    let i0 = n0 + (m0 as f64 / t) as i64;
    let ilen = (len as f64 / t) as usize;
    let inp = mono(input.read(i0, ilen), input.channels());
    let eo = sync::onset::envelope(&sync::Signal::mono(&out, rate), 0.0, len as f64 / sr);
    let ei = sync::onset::envelope(&sync::Signal::mono(&inp, rate), 0.0, ilen as f64 / sr);
    // Input envelope on the output's time axis.
    let scaled: Vec<f32> = (0..eo.len())
        .map(|k| {
            let x = k as f64 / t;
            let a = x.floor() as usize;
            let f = (x - a as f64) as f32;
            match (ei.get(a), ei.get(a + 1)) {
                (Some(p), Some(q)) => p + (q - p) * f,
                (Some(p), None) => *p,
                _ => 0.0,
            }
        })
        .collect();
    let lag = 60i64;
    let mut best = (f64::MIN, 0i64);
    for l in -lag..=lag {
        let mut acc = 0.0f64;
        for (k, &v) in scaled.iter().enumerate() {
            let j = k as i64 + l;
            if j >= 0 && (j as usize) < eo.len() {
                acc += v as f64 * eo[j as usize] as f64;
            }
        }
        if acc > best.0 {
            best = (acc, l);
        }
    }
    // Render content is `best.1` ms late.
    (best.1 as f64 * sync::onset::HOP * sr).round() as i64
}

/// The sox factor for a tempo part T: T is the out/in duration ratio (the
/// stretch, like R = ref/dub), while `sox tempo f` plays f times *faster*,
/// so f = 1/T (17 significant digits: sox parses a double).
pub fn factor(t: (i64, i64)) -> String {
    format!("{:.15}", t.1 as f64 / t.0 as f64)
}

/// Renders the tempo part of every item that has one. Returns one entry
/// per EDL item (None without a tempo part) and the records. Files are
/// cached in `dir` by content key.
pub fn prepare_tempo(
    edl: &Edl,
    dub: &dyn PcmSource,
    dub_key: &str,
    tools: &Tools,
    dir: &Path,
) -> Result<(Vec<Option<TempoPcm>>, Vec<TempoRecord>), FpsError> {
    struct Job {
        item: usize,
        t: (i64, i64),
        n0: i64,
        frames: i64,
        path: PathBuf,
    }
    let r = edl.rate as f64;
    let rn = dub.rate() as f64;
    let margin = (MARGIN_SECS * r) as i64;
    let mut jobs = Vec::new();
    for (i, it) in edl.items.iter().enumerate() {
        let tempo = match it {
            EdlItem::Dub {
                speed: Some(sp), ..
            } => sp.tempo,
            _ => None,
        };
        let Some(t) = tempo else { continue };
        let a = it.dub_pos(it.out_start() - margin).unwrap_or(0.0) * rn / r;
        let b = it.dub_pos(it.out_end() + margin).unwrap_or(0.0) * rn / r;
        let n0 = a.floor() as i64;
        let frames = (b.ceil() as i64 - n0).max(1);
        let mut h = DefaultHasher::new();
        (dub_key, n0, frames, t, dub.channels(), dub.rate(), 2u32).hash(&mut h);
        let path = dir.join(format!("tempo-{:016x}.wav", h.finish()));
        jobs.push(Job {
            item: i,
            t,
            n0,
            frames,
            path,
        });
    }
    if !jobs.is_empty() {
        std::fs::create_dir_all(dir)
            .map_err(|e| FpsError::Plan(format!("{}: {e}", dir.display())))?;
    }
    // One sox per tempo item, in parallel (rayon, ≤ RAYON_NUM_THREADS);
    // each streams its input in blocks.
    let results: Vec<Result<TempoRecord, FpsError>> = jobs
        .par_iter()
        .map(|j| {
            let t0 = Instant::now();
            let tmp = j.path.with_extension("tmp.wav");
            let input = j.path.with_extension("in.wav");
            let cmd = tools
                .command(ToolId::Sox)?
                .args(["-V1"])
                .path_arg(&input)
                .args(["-e", "floating-point", "-b", "32"])
                .path_arg(&tmp)
                .args(["tempo", &factor(j.t)]);
            let command = cmd.display();
            let cached = j.path.is_file();
            if !cached {
                write_float_wav_from(&input, dub, j.n0, j.frames)?;
                let res = cmd.run_checked();
                let _ = std::fs::remove_file(&input);
                res?;
                std::fs::rename(&tmp, &j.path)
                    .map_err(|e| FpsError::Plan(format!("{}: {e}", j.path.display())))?;
            }
            let frames = pcm::PcmFile::open(&j.path)?.frames() as i64;
            Ok(TempoRecord {
                item: j.item,
                tempo: j.t,
                factor: factor(j.t),
                n0: j.n0,
                frames,
                command,
                from_cache: cached,
                secs: t0.elapsed().as_secs_f64(),
                latency_ms: 0.0,
            })
        })
        .collect();
    let mut recs = Vec::new();
    for r in results {
        recs.push(r?);
    }
    let mut out: Vec<Option<TempoPcm>> = (0..edl.items.len()).map(|_| None).collect();
    for (j, rec) in jobs.iter().zip(recs.iter_mut()) {
        let pcm = FilePcm::new(pcm::PcmFile::open(&j.path)?, 0);
        let lag = latency(dub, j.n0, &pcm, j.t.0 as f64 / j.t.1 as f64);
        rec.latency_ms = lag as f64 / dub.rate() as f64 * 1000.0;
        out[j.item] = Some(TempoPcm {
            pcm: pcm.streaming(),
            n0: j.n0,
            t: j.t,
            lag,
        });
    }
    Ok((out, recs))
}

/// Writes dub stream samples `[n0, n0+frames)` as float WAV, in blocks.
fn write_float_wav_from(
    path: &Path,
    dub: &dyn PcmSource,
    n0: i64,
    frames: i64,
) -> Result<(), FpsError> {
    let io = |e: std::io::Error| FpsError::Plan(format!("{}: {e}", path.display()));
    let ch = dub.channels() as u16;
    let rate = dub.rate();
    let f = std::fs::File::create(path).map_err(io)?;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
    w.write_all(&wav_header(
        ch,
        rate,
        (frames as u64 * ch as u64 * 4) as u32,
    ))
    .map_err(io)?;
    let block = 1i64 << 18;
    let mut s = 0;
    while s < frames {
        let n = block.min(frames - s);
        let x = dub.read(n0 + s, n as usize);
        let mut b = Vec::with_capacity(x.len() * 4);
        for v in &x {
            b.extend_from_slice(&v.to_le_bytes());
        }
        w.write_all(&b).map_err(io)?;
        s += n;
    }
    w.flush().map_err(io)
}

fn wav_header(ch: u16, rate: u32, bytes: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + bytes).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&3u16.to_le_bytes());
    h.extend_from_slice(&ch.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * ch as u32 * 4).to_le_bytes());
    h.extend_from_slice(&(ch * 4).to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&bytes.to_le_bytes());
    h
}

/// The cache folder for tempo renders.
pub fn tempo_dir(cache: &pcm::CacheDir) -> Result<PathBuf, FpsError> {
    let p = cache.path("tempo", "x")?;
    Ok(p.parent().map(Path::to_path_buf).unwrap_or(p))
}
