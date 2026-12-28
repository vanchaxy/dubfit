//! Source probing and import.
//!
//! * [`Prober::probe`]: `ffprobe -show_streams -show_format` +
//!   `mkvmerge -J` merged into a [`SourceInfo`], cached by input hash.
//! * [`Prober::demux_audio`]: elementary audio stream into the cache
//!   (mkvextract for Matroska, else ffmpeg `-c copy`; raw ES files are used
//!   in place).
//! * [`Prober::index`]: `bitstream::scan` over the mapped stream.
//! * [`Prober::import`]: all of the above plus the import diagnostics.

pub mod diagnose;
mod error;
pub mod identify;
mod model;
pub mod notes;

use std::path::{Path, PathBuf};
use std::time::Duration;

use bitstream::FrameIndex;
use pcm::{CacheDir, DecodeRequest, Decoded, Decoder, InputHash, MappedBytes, Purpose};
use serde::{Deserialize, Serialize};
use tools::{CancelToken, ToolCommand, ToolId, Tools};

pub use diagnose::{Finding, FindingKind, Severity};
pub use error::ProbeError;
use error::io_err;
pub use model::{
    AudioCodec, AudioInfo, MixLevels, Rational, Source, SourceInfo, StreamInfo, StreamKind,
};

/// Bumped when the cached probe JSON layout changes.
/// Bumped when the probed facts change (2: the codec delay and the
/// declared length of audio streams).
const PROBE_VERSION: u32 = 2;

/// How an elementary stream was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemuxMethod {
    /// The source file is already the elementary stream.
    InPlace,
    Mkvextract,
    FfmpegCopy,
}

/// An elementary audio stream on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Demuxed {
    pub stream_index: u32,
    pub path: PathBuf,
    pub hash: InputHash,
    pub method: DemuxMethod,
    pub from_cache: bool,
}

/// One audio stream after import.
#[derive(Debug, Clone)]
pub struct ImportedAudio {
    pub stream_index: u32,
    pub demuxed: Option<Demuxed>,
    pub index: Option<FrameIndex>,
    pub analysis: Option<Decoded>,
    pub preview: Option<Decoded>,
}

/// What [`Prober::import`] does besides probing.
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Demux and index every frame-editable audio stream.
    pub demux: bool,
    /// Decode analysis PCM (8 kHz mono) of every audio stream.
    pub analysis: bool,
    /// Decode preview PCM (48 kHz) for clipping / first-frame checks.
    pub preview: bool,
    /// Duration of the reference (base) audio, for the fps hint.
    pub reference_duration_secs: Option<f64>,
}

impl ImportOptions {
    pub fn full() -> Self {
        Self {
            demux: true,
            analysis: true,
            preview: true,
            reference_duration_secs: None,
        }
    }
}

/// Result of an import.
#[derive(Debug, Clone)]
pub struct Import {
    pub source: Source,
    pub audio: Vec<ImportedAudio>,
    pub findings: Vec<Finding>,
}

/// Probes, demuxes and indexes sources into a cache.
#[derive(Debug, Clone)]
pub struct Prober {
    tools: Tools,
    cache: CacheDir,
    cancel: Option<CancelToken>,
    /// Total timeout for ffprobe / mkvmerge -J.
    probe_timeout: Duration,
    /// Idle timeout for demuxing (no progress output for this long).
    idle_timeout: Duration,
}

impl Prober {
    pub fn new(tools: Tools, cache: CacheDir) -> Self {
        Self {
            tools,
            cache,
            cancel: None,
            probe_timeout: Duration::from_secs(120),
            idle_timeout: Duration::from_secs(120),
        }
    }

    pub fn with_cancel(mut self, t: CancelToken) -> Self {
        self.cancel = Some(t);
        self
    }

    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn cache(&self) -> &CacheDir {
        &self.cache
    }

    /// A [`Decoder`] sharing this prober's tools, cache and cancel token.
    pub fn decoder(&self) -> Decoder {
        let d = Decoder::new(self.tools.clone(), self.cache.clone());
        match &self.cancel {
            Some(t) => d.with_cancel(t.clone()),
            None => d,
        }
    }

    fn cmd(&self, tool: ToolId) -> Result<ToolCommand, ProbeError> {
        let mut c = self.tools.command(tool)?;
        if let Some(t) = &self.cancel {
            c = c.cancel_token(t.clone());
        }
        Ok(c)
    }

    /// Probes `path` (cached by input hash).
    pub fn probe(&self, path: &Path) -> Result<Source, ProbeError> {
        let hash = InputHash::of(path)?;
        let name = format!("{}-v{PROBE_VERSION}.json", hash.key());
        let (json_path, _) = self.cache.get_or_produce("probe", &name, |tmp| {
            let info = self.identify(path)?;
            let json = serde_json::to_vec_pretty(&info).expect("SourceInfo serializes");
            std::fs::write(tmp, json).map_err(io_err(tmp))
        })?;
        let bytes = std::fs::read(&json_path).map_err(io_err(&json_path))?;
        let info: SourceInfo = serde_json::from_slice(&bytes).map_err(|e| ProbeError::Json {
            what: "cached probe",
            source: e,
        })?;
        Ok(Source {
            path: path.to_owned(),
            hash,
            info,
        })
    }

    /// Runs ffprobe (+ mkvmerge -J when available) without caching.
    pub fn identify(&self, path: &Path) -> Result<SourceInfo, ProbeError> {
        let ff = self
            .cmd(ToolId::Ffprobe)?
            .args([
                "-v",
                "error",
                "-hide_banner",
                "-show_streams",
                "-show_format",
            ])
            .args(["-of", "json"])
            .path_arg(path)
            .timeout(self.probe_timeout)
            .run_checked()?;
        // mkvmerge identifies Matroska and many other containers; it is
        // optional here (raw elementary streams, missing tool).
        let mkv = match self.cmd(ToolId::Mkvmerge) {
            Ok(c) => c
                .arg("-J")
                .path_arg(path)
                .timeout(self.probe_timeout)
                .run()
                .ok()
                .filter(|o| !o.stdout.is_empty())
                .map(|o| o.stdout_lossy()),
            Err(_) => None,
        };
        identify::merge(&ff.stdout_lossy(), mkv.as_deref())
    }

    /// Demuxes audio stream `stream_index` of `source` into the cache.
    pub fn demux_audio(&self, source: &Source, stream_index: u32) -> Result<Demuxed, ProbeError> {
        let stream = source
            .info
            .stream(stream_index)
            .ok_or_else(|| ProbeError::Stream {
                index: stream_index,
                message: "no such stream".into(),
            })?;
        let audio = stream.audio.as_ref().ok_or_else(|| ProbeError::Stream {
            index: stream_index,
            message: "not an audio stream".into(),
        })?;
        let (ext, muxer) = audio.codec.es_format().ok_or_else(|| ProbeError::Stream {
            index: stream_index,
            message: format!("{:?} has no frame-level support", audio.codec),
        })?;

        // A raw elementary stream is used where it is.
        let raw_formats = ["aac", "ac3", "eac3", "dts"];
        if source.info.streams.len() == 1 && raw_formats.contains(&source.info.container.as_str()) {
            return Ok(Demuxed {
                stream_index,
                path: source.path.clone(),
                hash: source.hash.clone(),
                method: DemuxMethod::InPlace,
                from_cache: true,
            });
        }

        let mkv_track_id = stream
            .mkv_track_id
            .filter(|_| source.info.is_matroska() && self.tools.is_available(ToolId::Mkvextract));
        let method = if mkv_track_id.is_some() {
            DemuxMethod::Mkvextract
        } else {
            DemuxMethod::FfmpegCopy
        };
        let name = format!("{}-s{stream_index}.{ext}", source.hash.key());
        let (path, from_cache) = self.cache.get_or_produce("es", &name, |tmp| {
            let c = if let Some(id) = mkv_track_id {
                self.cmd(ToolId::Mkvextract)?
                    .path_arg(&source.path)
                    .arg("tracks")
                    .prefixed_path_arg(format!("{id}:"), tmp)
            } else {
                self.cmd(ToolId::Ffmpeg)?
                    .args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
                    .path_arg(&source.path)
                    .args([
                        "-map",
                        &format!("0:{stream_index}"),
                        "-c",
                        "copy",
                        "-f",
                        muxer,
                    ])
                    .path_arg(tmp)
            };
            c.idle_timeout(self.idle_timeout).run_checked()?;
            Ok::<(), ProbeError>(())
        })?;
        let hash = InputHash::of(&path)?;
        Ok(Demuxed {
            stream_index,
            path,
            hash,
            method,
            from_cache,
        })
    }

    /// Builds the frame index of a demuxed stream.
    pub fn index(&self, demuxed: &Demuxed) -> Result<FrameIndex, ProbeError> {
        let bytes = MappedBytes::open(&demuxed.path)?;
        bitstream::scan(&bytes).map_err(|e| ProbeError::Bitstream {
            path: demuxed.path.clone(),
            source: e,
        })
    }

    /// An audio stream's bitrate (kbps) from its demuxed elementary
    /// stream: size × 8 / duration. For files without a bitrate tag
    /// (Matroska without statistics tags). The demuxed stream is cached and
    /// reused by fitting. None for codecs without frame-level support.
    pub fn measure_bitrate(&self, source: &Source, stream_index: u32) -> Option<u32> {
        let st = source.info.stream(stream_index)?;
        let secs = st.duration_secs.or(source.info.duration_secs)?;
        if secs <= 1.0 {
            return None;
        }
        let d = self.demux_audio(source, stream_index).ok()?;
        let mut bytes = std::fs::metadata(&d.path).ok()?.len() as f64;
        // AAC is demuxed as ADTS: a 7-byte header per 1024-sample frame
        // that the container doesn't store.
        if let Some(a) = st.audio.as_ref()
            && matches!(a.codec, AudioCodec::Aac { .. })
            && a.sample_rate > 0
        {
            bytes -= 7.0 * (secs * a.sample_rate as f64 / 1024.0).ceil();
        }
        Some((bytes.max(0.0) * 8.0 / secs / 1000.0).round() as u32)
    }

    /// Decodes analysis or preview PCM of one stream of `source`.
    pub fn decode(
        &self,
        source: &Source,
        stream_index: u32,
        purpose: Purpose,
    ) -> Result<Decoded, ProbeError> {
        Ok(self.decoder().decode(
            &DecodeRequest {
                input: &source.path,
                input_hash: &source.hash,
                stream_index,
                purpose,
            },
            &mut |_| {},
        )?)
    }

    /// Probe + demux + index + decode + diagnostics.
    pub fn import(&self, path: &Path, opts: &ImportOptions) -> Result<Import, ProbeError> {
        let mut source = self.probe(path)?;
        let mut findings = Vec::new();
        for w in &source.info.mkv_warnings {
            findings.push(Finding::new(
                FindingKind::ContainerWarning,
                Severity::Warning,
                None,
                format!("mkvmerge: {w}"),
            ));
        }
        if let (Some(r), Some(d)) = (opts.reference_duration_secs, source.info.duration_secs)
            && let Some(f) = diagnose::fps_hint(d, r)
        {
            findings.push(f);
        }

        let audio_idx: Vec<u32> = source.info.audio_streams().map(|s| s.index).collect();
        let mut audio = Vec::new();
        for idx in audio_idx {
            let mut item = ImportedAudio {
                stream_index: idx,
                demuxed: None,
                index: None,
                analysis: None,
                preview: None,
            };
            // Work on a copy; it is written back at the end of the loop.
            let mut info = source
                .info
                .stream(idx)
                .and_then(|s| s.audio.clone())
                .expect("audio stream");
            if info.container_delay_ns != 0 {
                let mut f = Finding::new(
                    FindingKind::ContainerDelay,
                    Severity::Info,
                    Some(idx),
                    format!(
                        "stream starts at {:+.3} ms relative to the container",
                        info.container_delay_ns as f64 / 1e6
                    ),
                );
                f.value = Some(info.container_delay_ns as f64 / 1e6);
                findings.push(f);
            }
            if opts.demux {
                if info.codec.bitstream_codec().is_some() {
                    let d = self.demux_audio(&source, idx)?;
                    let ix = self.index(&d)?;
                    diagnose::apply_index(&mut info, &ix);
                    findings.extend(diagnose::index_findings(idx, &ix));
                    item.demuxed = Some(d);
                    item.index = Some(ix);
                } else {
                    findings.push(Finding::new(
                        FindingKind::NotIndexable,
                        Severity::Info,
                        Some(idx),
                        format!(
                            "{:?}: no frame-level editing; decoded paths only",
                            info.codec
                        ),
                    ));
                }
            }
            let frame_samples = info.frame_samples;
            if opts.analysis {
                let d = self.decode(&source, idx, Purpose::Analysis)?;
                if let Some(f) = diagnose::leading_silence(idx, &d.open()?) {
                    findings.push(f);
                }
                item.analysis = Some(d);
            }
            if opts.preview {
                let d = self.decode(&source, idx, Purpose::Preview)?;
                let pcm = d.open()?;
                if let Some(f) = diagnose::clipping(idx, &pcm) {
                    findings.push(f);
                }
                if let Some(f) = diagnose::dual_mono(idx, &pcm) {
                    findings.push(f);
                }
                if let Some(f) = item
                    .index
                    .as_ref()
                    .and_then(|ix| diagnose::decode_length(idx, &pcm, ix))
                {
                    findings.push(f);
                }
                if let Some(fs) = frame_samples {
                    // Preview is 48 kHz; scale the unit length if needed.
                    let fs48 = (fs as u64 * 48_000 / info.sample_rate.max(1) as u64) as u32;
                    let silent = diagnose::first_frame_silent(&pcm, fs48);
                    info.first_frame_silent = Some(silent);
                    if silent {
                        findings.push(Finding::new(
                            FindingKind::FirstFrameSilent,
                            Severity::Info,
                            Some(idx),
                            "first frame is silent (usable as a copied silence frame for DTS)"
                                .into(),
                        ));
                    }
                }
                item.preview = Some(d);
            }
            if let Some(s) = source.info.streams.iter_mut().find(|s| s.index == idx) {
                s.audio = Some(info);
            }
            audio.push(item);
        }
        Ok(Import {
            source,
            audio,
            findings,
        })
    }
}
