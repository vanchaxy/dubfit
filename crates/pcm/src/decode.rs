//! Decode-to-cache.
//!
//! * **Analysis**: ffmpeg → mono, 8 kHz, f32.
//! * **Preview**: ffmpeg → native channels, 48 kHz, f32, `-drc_scale 0`.
//! * **Production**: eac3to → RF64, converted to f32 RF64. eac3to writes
//!   24-bit integer (3.61 has no float output), which f32 holds exactly.
//!
//! All decodes pass `-drc_scale 0` (no DRC; ffmpeg applies no dialnorm
//! gain), read the input from a file (never stdin) and write to a file in
//! the cache.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::{CancelToken, OutputLine, ToolId, Tools, progress};

use crate::cache::CacheDir;
use crate::error::{PcmError, io_err};
use crate::hash::InputHash;
use crate::mmap::PcmFile;
use crate::peaks::PeakPyramid;
use crate::wav::Rf64Writer;

/// Bumped when the decode parameters change, so old cache entries are
/// not reused.
const DECODE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Mono 8 kHz float, for sync analysis.
    Analysis,
    /// 48 kHz float, native channels, for playback and diagnostics.
    Preview,
    /// eac3to decode of an elementary stream, float RF64.
    Production,
    /// 44.1 kHz float, native channels: the reference of a same-fps fit of
    /// a 44.1 kHz dub (fills and patches keep the dub's native rate).
    Preview44k,
    /// ffmpeg float at the stream's native rate and channels
    /// (`-drc_scale 0`): the production decode of non-48 kHz AAC/FLAC/PCM
    /// dubs, resampled once by libsoxr at render time.
    Native,
}

impl Purpose {
    fn tag(self) -> &'static str {
        match self {
            Purpose::Analysis => "a8k",
            Purpose::Preview => "p48k",
            Purpose::Production => "prod",
            Purpose::Native => "native",
            Purpose::Preview44k => "p44k",
        }
    }
    pub fn sample_rate(self) -> Option<u32> {
        match self {
            Purpose::Analysis => Some(8000),
            Purpose::Preview => Some(48_000),
            Purpose::Preview44k => Some(44_100),
            Purpose::Production | Purpose::Native => None,
        }
    }
}

/// What to decode.
#[derive(Debug, Clone, Copy)]
pub struct DecodeRequest<'a> {
    pub input: &'a Path,
    pub input_hash: &'a InputHash,
    /// ffprobe stream index within `input` (ignored for production, whose
    /// input is an elementary stream).
    pub stream_index: u32,
    pub purpose: Purpose,
}

/// Progress of a decode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecodeProgress {
    /// Seconds of audio written (ffmpeg).
    Seconds(f64),
    /// Fraction done (eac3to).
    Fraction(f64),
}

/// A decoded cache entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub path: PathBuf,
    pub purpose: Purpose,
    pub from_cache: bool,
}

impl Decoded {
    pub fn open(&self) -> Result<PcmFile, PcmError> {
        PcmFile::open(&self.path)
    }
}

/// Runs decodes into a [`CacheDir`].
#[derive(Debug, Clone)]
pub struct Decoder {
    tools: Tools,
    cache: CacheDir,
    cancel: Option<CancelToken>,
    idle_timeout: Duration,
}

impl Decoder {
    pub fn new(tools: Tools, cache: CacheDir) -> Self {
        Self {
            tools,
            cache,
            cancel: None,
            // ffmpeg reports progress every ~0.5 s; eac3to prints percent
            // steps. Two minutes of silence means a hang.
            idle_timeout: Duration::from_secs(120),
        }
    }

    pub fn with_cancel(mut self, t: CancelToken) -> Self {
        self.cancel = Some(t);
        self
    }

    pub fn cache(&self) -> &CacheDir {
        &self.cache
    }

    /// Cache file name for a request.
    pub fn cache_name(req: &DecodeRequest<'_>) -> String {
        match req.purpose {
            Purpose::Production => format!(
                "{}-{}-v{DECODE_VERSION}.rf64",
                req.input_hash.key(),
                req.purpose.tag()
            ),
            _ => format!(
                "{}-s{}-{}-v{DECODE_VERSION}.rf64",
                req.input_hash.key(),
                req.stream_index,
                req.purpose.tag()
            ),
        }
    }

    /// Decodes (or returns the cached result).
    pub fn decode(
        &self,
        req: &DecodeRequest<'_>,
        on_progress: &mut dyn FnMut(DecodeProgress),
    ) -> Result<Decoded, PcmError> {
        let name = Self::cache_name(req);
        let (path, from_cache) =
            self.cache
                .get_or_produce("pcm", &name, |tmp| match req.purpose {
                    Purpose::Analysis
                    | Purpose::Preview
                    | Purpose::Preview44k
                    | Purpose::Native => self.run_ffmpeg(req, tmp, on_progress),
                    Purpose::Production => self.run_eac3to(req.input, tmp, on_progress),
                })?;
        Ok(Decoded {
            path,
            purpose: req.purpose,
            from_cache,
        })
    }

    fn base_command(&self, tool: ToolId) -> Result<tools::ToolCommand, PcmError> {
        let mut c = self.tools.command(tool)?.idle_timeout(self.idle_timeout);
        if let Some(t) = &self.cancel {
            c = c.cancel_token(t.clone());
        }
        Ok(c)
    }

    fn run_ffmpeg(
        &self,
        req: &DecodeRequest<'_>,
        out: &Path,
        on_progress: &mut dyn FnMut(DecodeProgress),
    ) -> Result<(), PcmError> {
        let mut cmd = self
            .base_command(ToolId::Ffmpeg)?
            .args(["-nostdin", "-hide_banner", "-nostats", "-v", "error"])
            .args(["-progress", "pipe:1"])
            // Decoder option for AC3/E-AC3; other decoders ignore it.
            .args(["-drc_scale", "0"])
            .arg("-i")
            .path_arg(req.input)
            .arg("-map")
            .arg(format!("0:{}", req.stream_index))
            .args(["-vn", "-sn", "-dn", "-map_metadata", "-1"]);
        if req.purpose == Purpose::Analysis {
            cmd = cmd.args(["-ac", "1"]);
        }
        if let Some(sr) = req.purpose.sample_rate() {
            cmd = cmd.args(["-ar", &sr.to_string()]);
        }
        cmd = cmd
            .args([
                "-c:a",
                "pcm_f32le",
                "-flags",
                "+bitexact",
                "-fflags",
                "+bitexact",
            ])
            .args(["-rf64", "always", "-f", "wav", "-y"])
            .path_arg(out);
        cmd.run_checked_with(&mut |l: OutputLine<'_>| {
            if let Some(s) = progress::ffmpeg_out_time(l.text) {
                on_progress(DecodeProgress::Seconds(s));
            }
        })?;
        if !out.is_file() {
            return Err(PcmError::NoOutput {
                tool: "ffmpeg".into(),
                path: out.to_owned(),
            });
        }
        // ffmpeg's mono/stereo float header (18-byte fmt + fact) leaves the
        // data chunk 2-byte aligned. Rewrite such files with our own
        // header so the mapped file is a zero-copy `&[f32]`.
        let aligned = PcmFile::open(out)?.as_f32().is_some();
        if !aligned {
            let fixed = out.with_extension("aligned.rf64");
            let res = to_float_rf64(out, &fixed)
                .and_then(|()| std::fs::rename(&fixed, out).map_err(io_err(out)));
            if res.is_err() {
                let _ = std::fs::remove_file(&fixed);
            }
            res?;
        }
        Ok(())
    }

    fn run_eac3to(
        &self,
        es: &Path,
        out: &Path,
        on_progress: &mut dyn FnMut(DecodeProgress),
    ) -> Result<(), PcmError> {
        // eac3to drops a log file into its working directory: give it a
        // scratch folder and delete that afterwards.
        let scratch = self.cache.scratch_dir("eac3to")?;
        let raw = scratch.join("decoded.rf64");
        let res = (|| {
            let cmd = self
                .base_command(ToolId::Eac3to)?
                .current_dir(&scratch)
                .path_arg(es)
                .path_arg(&raw);
            cmd.run_checked_with(&mut |l: OutputLine<'_>| {
                if l.text.trim_start().starts_with("process:")
                    && let Some(f) = progress::percent(l.text)
                {
                    on_progress(DecodeProgress::Fraction(f));
                }
            })?;
            if !raw.is_file() {
                return Err(PcmError::NoOutput {
                    tool: "eac3to".into(),
                    path: raw.clone(),
                });
            }
            to_float_rf64(&raw, out)
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        res
    }

    /// The peak pyramid of a decoded file (cached next to it).
    pub fn peaks(&self, decoded: &Decoded) -> Result<PeakPyramid, PcmError> {
        let stem = decoded
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = format!("{stem}.peaks");
        if let Some(p) = self.cache.get("peaks", &name)
            && let Ok(pyr) = PeakPyramid::read(&p)
        {
            return Ok(pyr);
        }
        let pcm = decoded.open()?;
        let pyr = PeakPyramid::build(&pcm);
        self.cache
            .get_or_produce("peaks", &name, |tmp| pyr.write(tmp))?;
        Ok(pyr)
    }
}

/// Rewrites any WAV/RF64 as f32 RF64 (lossless for ≤24-bit integer input).
pub fn to_float_rf64(src: &Path, dst: &Path) -> Result<(), PcmError> {
    let pcm = PcmFile::open(src)?;
    let mut w = Rf64Writer::create(
        dst,
        pcm.info().channels,
        pcm.sample_rate(),
        pcm.info().channel_mask,
    )?;
    let mut err = None;
    pcm.for_each_chunk(1 << 16, |_, s| {
        if err.is_none()
            && let Err(e) = w.write(s)
        {
            err = Some(e);
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    w.finish()?;
    drop(pcm);
    std::fs::metadata(dst).map_err(io_err(dst))?;
    Ok(())
}
