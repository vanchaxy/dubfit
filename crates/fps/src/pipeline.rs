//! The retime pipeline: decode → libsoxr at the exact ratio
//! → sample-level EDL → clip guard + dialnorm → one encode (+ the TrueHD
//! compatibility track) → pitch check.

use std::path::{Path, PathBuf};
use std::time::Instant;

use edl::{Edl, EdlItem, Mode};
use patch::{FilePcm, OutputModel, PcmSource};
use pcm::{CacheDir, DecodeRequest, Purpose};
use probe::{AudioCodec, Prober, Source, StreamInfo};
use resample::Ratio;
use serde::{Deserialize, Serialize};
use tools::Tools;

use crate::codec::{OutputChoice, Role, SourceDesc, choose_output};
use crate::dsp::{ClipGuard, RetimeStats, StageStats, clip_guard, render_stage, retime_to_file};
use crate::encode::{EncoderChoice, TrackEncode, command_line, encode_track};
use crate::error::FpsError;
use crate::pitch::{PitchParams, PitchResult, pitch_check};

/// The recipe text recorded in plans.
pub const RESAMPLER: &str = "libsoxr 0.1.3 in-process: VHQ (28-bit), steep (99 % passband), \
     linear phase, double precision (cr64), exact rational ratio";

/// The exact ratio of a retime EDL.
pub fn edl_ratio(edl: &Edl) -> Result<Ratio, FpsError> {
    match edl.mode {
        Mode::Retime { num, den } if num > 0 && den > 0 => Ok(Ratio::new(num as u64, den as u64)),
        m => Err(FpsError::Plan(format!(
            "the EDL is not a retime EDL ({m:?})"
        ))),
    }
}

/// The resample described in plans: the retime ratio, or a summary of
/// the per-item speeds of a variable-speed EDL.
pub fn plan_ratio(edl: &Edl) -> Result<(String, f64), FpsError> {
    match edl.mode {
        Mode::Variable => {
            let mut groups: Vec<(String, f64)> = Vec::new();
            for it in &edl.items {
                if let EdlItem::Dub { .. } = it {
                    let label = it.speed().map_or_else(|| "×1".to_string(), |s| s.label());
                    let secs = edl.secs(it.len());
                    match groups.iter_mut().find(|g| g.0 == label) {
                        Some(g) => g.1 += secs,
                        None => groups.push((label, secs)),
                    }
                }
            }
            let parts: Vec<String> = groups
                .iter()
                .map(|(l, s)| format!("{l}: {s:.1} s"))
                .collect();
            Ok((format!("per segment [{}]", parts.join("; ")), 1.0))
        }
        _ => {
            let r = edl_ratio(edl)?;
            Ok((r.to_string(), r.as_f64()))
        }
    }
}

/// Production PCM of the dub.
pub struct DecodedDub {
    pub pcm: FilePcm,
    /// `eac3to` (Dolby/DTS) or `ffmpeg` (AAC/FLAC/PCM).
    pub tool: String,
    /// Cache key of the decode (for the retimed-PCM cache name).
    pub key: String,
    pub index: Option<bitstream::FrameIndex>,
}

/// Decodes the whole dub to float, addressed in stream-frame samples.
///
/// * AC3/E-AC3/DTS: eac3to on the demuxed stream (24-bit → f32 is exact
///   with eac3to 3.61, which cannot write float).
/// * AAC/FLAC/PCM: ffmpeg (`-drc_scale 0`, f32), at the native 48 kHz.
pub fn decode_dub(
    prober: &Prober,
    source: &Source,
    stream: &StreamInfo,
) -> Result<DecodedDub, FpsError> {
    let audio = stream
        .audio
        .as_ref()
        .ok_or_else(|| FpsError::Plan("the dub stream is not audio".into()))?;
    let frame_codec = audio.codec.bitstream_codec().is_some();
    let index = if frame_codec {
        let d = prober.demux_audio(source, stream.index)?;
        let idx = prober.index(&d)?;
        Some((d, idx))
    } else {
        None
    };
    match &audio.codec {
        AudioCodec::Ac3 | AudioCodec::Eac3 { .. } | AudioCodec::Dts { .. } => {
            let (d, ix) = index.expect("frame codec");
            let dec = prober.decoder().decode(
                &DecodeRequest {
                    input: &d.path,
                    input_hash: &d.hash,
                    stream_index: 0,
                    purpose: Purpose::Production,
                },
                &mut |_| {},
            )?;
            let f = dec.open()?;
            let lead = (ix.total_samples() as i64 - f.frames() as i64).max(0);
            let key = dec
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            Ok(DecodedDub {
                pcm: FilePcm::new(f, lead),
                tool: "eac3to".into(),
                key,
                index: Some(ix),
            })
        }
        AudioCodec::Aac { .. } | AudioCodec::Flac | AudioCodec::Pcm => {
            if audio.sample_rate != 48000 {
                return Err(FpsError::Unsupported(format!(
                    "{} Hz dub: the retime path decodes at 48 kHz (native-rate decode is not implemented)",
                    audio.sample_rate
                )));
            }
            let dec = prober.decode(source, stream.index, Purpose::Preview)?;
            let f = dec.open()?;
            let ix = index.map(|(_, ix)| ix);
            let lead = ix.as_ref().map_or(0, |ix| decode_lead(audio, ix, &f));
            let key = dec
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            Ok(DecodedDub {
                pcm: FilePcm::new(f, lead),
                tool: "ffmpeg".into(),
                key,
                index: ix,
            })
        }
        c => Err(FpsError::Unsupported(format!(
            "no production decode for {}",
            crate::codec::codec_label(c)
        ))),
    }
}

/// The decoder lead of an ffmpeg decode at the stream's rate: the samples
/// it lacks at its start (end padding the container declares isn't one).
fn decode_lead(audio: &probe::AudioInfo, ix: &bitstream::FrameIndex, f: &pcm::PcmFile) -> i64 {
    let n = ix.unit_samples().unwrap_or(1024);
    audio
        .decoder_lead(ix.total_samples(), n, f.frames() as f64)
        .round()
        .max(0.0) as i64
}

/// As [`decode_dub`], but AAC/FLAC/PCM dubs at any rate are decoded at
/// their **native** rate (variable-speed renders resample every item once
/// with libsoxr). 48 kHz dubs use the cached preview decode.
pub fn decode_dub_native(
    prober: &Prober,
    source: &Source,
    stream: &StreamInfo,
) -> Result<DecodedDub, FpsError> {
    let audio = stream
        .audio
        .as_ref()
        .ok_or_else(|| FpsError::Plan("the dub stream is not audio".into()))?;
    match &audio.codec {
        AudioCodec::Aac { .. } | AudioCodec::Flac | AudioCodec::Pcm
            if audio.sample_rate != 48000 =>
        {
            let ix = if audio.codec.bitstream_codec().is_some() {
                let d = prober.demux_audio(source, stream.index)?;
                Some(prober.index(&d)?)
            } else {
                None
            };
            let dec = prober.decode(source, stream.index, Purpose::Native)?;
            let f = dec.open()?;
            let lead = ix.as_ref().map_or(0, |ix| decode_lead(audio, ix, &f));
            let key = dec
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            Ok(DecodedDub {
                pcm: FilePcm::new(f, lead),
                tool: "ffmpeg (native rate)".into(),
                key,
                index: ix,
            })
        }
        _ => decode_dub(prober, source, stream),
    }
}

/// Source facts from the probe and (for frame codecs) the index.
pub fn source_desc(
    stream: &StreamInfo,
    index: Option<&bitstream::FrameIndex>,
) -> Result<SourceDesc, FpsError> {
    let audio = stream
        .audio
        .as_ref()
        .ok_or_else(|| FpsError::Plan("the dub stream is not audio".into()))?;
    let params = index.and_then(|ix| encode::EncodeParams::from_index(ix).ok());
    Ok(SourceDesc {
        codec: audio.codec.clone(),
        channels: params
            .as_ref()
            .map(|p| p.channels)
            .filter(|&c| c > 0)
            .unwrap_or(audio.channels),
        sample_rate: audio.sample_rate,
        bitrate_kbps: params
            .as_ref()
            .map(|p| p.bitrate_kbps)
            .or(audio.bitrate.map(|b| (b / 1000) as u32)),
        dialnorm_db: params
            .as_ref()
            .and_then(|p| p.dialnorm_db)
            .or(audio.dialnorm),
        aac_object_type: params.as_ref().and_then(|p| p.aac_object_type),
        vbr: params.as_ref().is_some_and(|p| p.vbr),
    })
}

/// What a retime render will do (shown before approval).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetimePlan {
    pub ratio: String,
    pub ratio_value: f64,
    pub source: SourceDesc,
    pub decode: String,
    pub resampler: String,
    pub rate: u32,
    pub out_samples: i64,
    pub out_secs: f64,
    pub edl_items: Vec<String>,
    pub output: OutputChoice,
    pub encoder: EncoderChoice,
    pub commands: Vec<String>,
    pub notes: Vec<String>,
    /// Problems that block the render (e.g. DEE missing).
    pub blocked: Vec<String>,
}

impl RetimePlan {
    pub fn describe(&self) -> String {
        let what = if self.ratio.starts_with("per segment") {
            format!("variable speed {}", self.ratio)
        } else {
            format!("retime {} (×{:.9})", self.ratio, self.ratio_value)
        };
        let mut s = format!(
            "{what}: {} → {}\n  decode: {}\n  resample: {}\n  EDL: {} item(s), output {:.3} s ({} samples @ {} Hz), sample precision\n",
            self.source.describe(),
            describe_target(&self.output.main),
            self.decode,
            self.resampler,
            self.edl_items.len(),
            self.out_secs,
            self.out_samples,
            self.rate
        );
        for i in &self.edl_items {
            s.push_str(&format!("    {i}\n"));
        }
        if let Some(c) = &self.output.compat {
            s.push_str(&format!("  compatibility track: {}\n", describe_target(c)));
        }
        s.push_str("  clip guard: 4× true peak; if > −0.3 dBTP, minimal static gain to −1 dBTP, dialnorm adjusted by the same gain\n");
        s.push_str(&format!(
            "  encode budget: 100 % (one generation; the whole track is re-encoded once){}\n",
            if self.encoder.is_test_double() {
                " — TEST DOUBLE encoder"
            } else {
                ""
            }
        ));
        for c in &self.commands {
            s.push_str(&format!("  $ {c}\n"));
        }
        for n in self.output.notes.iter().chain(&self.notes) {
            s.push_str(&format!("  note: {n}\n"));
        }
        for b in &self.blocked {
            s.push_str(&format!("  BLOCKED: {b}\n"));
        }
        s
    }
}

pub fn describe_target(t: &crate::codec::OutputTarget) -> String {
    format!(
        "{} {}{}{}{} ({})",
        t.codec.title_format(),
        crate::codec::channel_label(t.channels),
        t.bitrate_kbps
            .map(|b| format!(" {b} kbps"))
            .unwrap_or_default(),
        if t.vbr { " CVBR" } else { "" },
        t.dialnorm_db
            .map(|d| format!(", dialnorm {d}"))
            .unwrap_or_default(),
        t.reason
    )
}

/// Output path of the compatibility track next to `main`.
pub fn compat_path(main: &Path, t: &crate::codec::OutputTarget) -> PathBuf {
    let stem = main.file_stem().unwrap_or_default().to_string_lossy();
    main.with_file_name(format!("{stem}.compat.{}", t.codec.extension()))
}

/// Builds the plan for `edl` (a retime EDL).
pub fn plan(
    edl: &Edl,
    source: &SourceDesc,
    decode: &str,
    choice: &EncoderChoice,
    tools: &Tools,
    out: &Path,
) -> Result<RetimePlan, FpsError> {
    let (ratio, ratio_value) = plan_ratio(edl)?;
    let output = choose_output(source)?;
    let mut commands = Vec::new();
    let mut blocked = Vec::new();
    let stage = Path::new("retime-input.wav");
    let mut targets = vec![(&output.main, out.to_owned())];
    if let Some(c) = &output.compat {
        targets.push((c, compat_path(out, c)));
    }
    for (t, p) in targets {
        match command_line(t, choice, tools, stage, &p) {
            Ok(c) => commands.push(c),
            Err(e) => blocked.push(e.to_string()),
        }
    }
    let mut notes = Vec::new();
    if choice.is_test_double() {
        notes.push("encoder is a TEST DOUBLE: the output is not a release encode".into());
    }
    if source.channels != edl.channels {
        notes.push(format!(
            "source has {} channels, the EDL {}",
            source.channels, edl.channels
        ));
    }
    if edl.mode == Mode::Variable {
        notes.push(format!(
            "variable speed: every Dub item is resampled once from the {} Hz decode by its exact ratio (× {}/{} Hz), joins crossfaded",
            source.sample_rate, edl.rate, source.sample_rate
        ));
    }
    Ok(RetimePlan {
        ratio,
        ratio_value,
        source: source.clone(),
        decode: decode.into(),
        resampler: RESAMPLER.into(),
        rate: edl.rate,
        out_samples: edl.out_len(),
        out_secs: edl.secs(edl.out_len()),
        edl_items: edl.describe().lines().map(str::to_string).collect(),
        output,
        encoder: choice.clone(),
        commands,
        notes,
        blocked,
    })
}

/// Everything a retime render produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetimeRecord {
    pub plan: RetimePlan,
    pub retime: RetimeStats,
    pub retimed_from_cache: bool,
    pub stage: StageStats,
    pub guard: ClipGuard,
    pub tracks: Vec<TrackEncode>,
    pub pitch: Option<PitchResult>,
    /// Variable-speed renders: the pitch check per Dub item.
    #[serde(default)]
    pub pitch_items: Vec<ItemPitch>,
    /// `sox tempo` renders (speed/tempo split).
    #[serde(default)]
    pub tempo: Vec<crate::tempo::TempoRecord>,
    pub secs: f64,
}

/// Pitch of one rendered Dub item against the reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemPitch {
    pub out_start: i64,
    pub out_end: i64,
    /// The item's speed label, None at unit speed.
    pub speed: Option<String>,
    /// Its tempo part T (`sox tempo`) and resample part S, if any.
    #[serde(default)]
    pub tempo: Option<(i64, i64)>,
    #[serde(default)]
    pub resample: Option<(i64, i64)>,
    pub result: PitchResult,
}

impl RetimeRecord {
    pub fn main(&self) -> &TrackEncode {
        self.tracks
            .iter()
            .find(|t| t.target.role == Role::Main)
            .expect("main track")
    }
}

/// The retimed dub PCM (cached): libsoxr over the production decode.
pub fn retimed_dub(
    cache: &CacheDir,
    dub: &DecodedDub,
    ratio: Ratio,
) -> Result<(FilePcm, RetimeStats, bool), FpsError> {
    let name = format!("{}-r{}x{}-v1.rf64", dub.key, ratio.num, ratio.den);
    let stats_name = format!("{}-r{}x{}-v1.json", dub.key, ratio.num, ratio.den);
    let mut stats = None;
    let (path, cached) = cache.get_or_produce("retime", &name, |tmp: &Path| {
        stats = Some(retime_to_file(&dub.pcm, ratio, tmp)?);
        Ok::<(), FpsError>(())
    })?;
    let stats = match stats {
        Some(s) => {
            let p = cache.path("retime", &stats_name)?;
            let _ = std::fs::write(&p, serde_json::to_vec_pretty(&s).unwrap_or_default());
            s
        }
        None => cache
            .get("retime", &stats_name)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(RetimeStats {
                ratio: ratio.to_string(),
                engine: "cached".into(),
                input_frames: 0,
                output_frames: 0,
                secs: 0.0,
            }),
    };
    Ok((FilePcm::new(pcm::PcmFile::open(&path)?, 0), stats, cached))
}

/// The Dub items' output ranges (matched passages for the pitch check).
pub fn dub_ranges(edl: &Edl) -> Vec<(i64, i64)> {
    edl.items
        .iter()
        .filter(|i| matches!(i, EdlItem::Dub { .. }))
        .map(|i| (i.out_start(), i.out_end()))
        .collect()
}

pub struct RetimeJob<'a> {
    pub edl: &'a Edl,
    pub plan: &'a RetimePlan,
    /// The retimed dub (from [`retimed_dub`]).
    pub retimed: &'a dyn PcmSource,
    pub retime_stats: RetimeStats,
    pub retimed_from_cache: bool,
    pub reference: &'a dyn PcmSource,
    pub tools: &'a Tools,
    pub cache: &'a CacheDir,
    pub out: &'a Path,
    pub pitch: Option<PitchParams>,
    /// `sox tempo` renders of the items with a tempo part, by item.
    pub tempo: Vec<Option<patch::TempoSource<'a>>>,
}

/// Runs steps 3–6 (and the pitch check) for a planned retime.
pub fn run(job: &RetimeJob<'_>) -> Result<RetimeRecord, FpsError> {
    let t = Instant::now();
    if !job.plan.blocked.is_empty() {
        return Err(FpsError::Plan(format!(
            "the retime plan is blocked: {}",
            job.plan.blocked.join("; ")
        )));
    }
    let model =
        OutputModel::new(job.edl, job.retimed, job.reference)?.with_tempo(job.tempo.clone());
    let scratch = job.cache.scratch_dir("retime")?;
    let stage_path = scratch.join("stage.rf64");
    let res = (|| {
        let stage = render_stage(&model, job.edl.out_len(), &stage_path)?;
        let guard = clip_guard(stage.true_peak_dbtp, job.plan.output.main.dialnorm_db);
        let staged = FilePcm::new(pcm::PcmFile::open(&stage_path)?, 0);
        let pitch = job
            .pitch
            .as_ref()
            .map(|p| pitch_check(&staged, job.reference, &dub_ranges(job.edl), p));
        let mut pitch_items = Vec::new();
        if let (Some(p), Mode::Variable) = (&job.pitch, job.edl.mode) {
            let min = 10 * job.edl.rate as i64;
            for it in job
                .edl
                .items
                .iter()
                .filter(|i| matches!(i, EdlItem::Dub { .. }))
            {
                if it.len() < min {
                    continue;
                }
                let r = (it.out_start(), it.out_end());
                pitch_items.push(ItemPitch {
                    out_start: r.0,
                    out_end: r.1,
                    tempo: it.speed().and_then(|s| s.tempo),
                    resample: it.speed().map(|s| s.resample_part()),
                    speed: it.speed().map(|s| s.label()),
                    result: pitch_check(&staged, job.reference, &[r], p),
                });
            }
        }
        drop(staged);
        let mut tracks = Vec::new();
        let mut main = job.plan.output.main.clone();
        main.dialnorm_db = guard.dialnorm_after.or(main.dialnorm_db);
        tracks.push(encode_track(
            &main,
            &stage_path,
            guard.gain_db,
            job.out,
            &job.plan.encoder,
            job.tools,
            job.cache,
        )?);
        if let Some(c) = &job.plan.output.compat {
            let mut c = c.clone();
            if let Some(dn) = c.dialnorm_db {
                c.dialnorm_db = Some((dn as f64 + guard.gain_db).max(-31.0) as i8);
            }
            tracks.push(encode_track(
                &c,
                &stage_path,
                guard.gain_db,
                &compat_path(job.out, &c),
                &job.plan.encoder,
                job.tools,
                job.cache,
            )?);
        }
        Ok::<_, FpsError>(RetimeRecord {
            plan: job.plan.clone(),
            retime: job.retime_stats.clone(),
            retimed_from_cache: job.retimed_from_cache,
            stage,
            guard,
            tracks,
            pitch,
            pitch_items,
            tempo: vec![],
            secs: t.elapsed().as_secs_f64(),
        })
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    res
}
