//! The single encode of the retime path, frame-aligned
//! so the encoded stream starts exactly at output sample 0.
//!
//! For lossy codecs the encoder delay `D` is calibrated (impulse, cached;
//! `encode::calibrate`) and the input is prefixed with `c·N − D` zero
//! samples (`c = ⌈D/N⌉`), so output sample 0 lands on the start of unit
//! `c`; the first `c` units are then dropped in the bitstream and exactly
//! `⌈L/N⌉` units are kept. FLAC is sample-exact. TrueHD alignment is not
//! calibrated yet and is reported as such.

use std::path::{Path, PathBuf};
use std::time::Duration;

use encode::{
    Calibration, DeewEncoder, Encoder, FakeEncoder, FfmpegEsDecoder, QaacEncoder, StandInEncoder,
    TargetCodec,
};
use pcm::CacheDir;
use serde::{Deserialize, Serialize};
use tools::{ToolId, Tools};

use crate::codec::{OutCodec, OutputTarget};
use crate::dsp::write_encoder_input;
use crate::error::{FpsError, io_err};

/// Which encoders to use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "fixture")]
pub enum EncoderChoice {
    /// qaac (AAC), deew 5.x + DEE 6.7 (DD/DDP/TrueHD; TrueHD with DRC none
    /// through dee_shim), ffmpeg (FLAC, lossless).
    Real,
    /// ffmpeg's ac3/eac3/aac/truehd encoders: a TEST DOUBLE with real audio
    /// (for machines without DEE). Never for releases.
    StandIn,
    /// Valid frames copied from a fixture (meaningless audio).
    Fixture(PathBuf),
}

impl EncoderChoice {
    /// From the project's `encoder` setting.
    pub fn from_setting(s: Option<&str>) -> Self {
        match s {
            Some("fake") | Some("standin") => EncoderChoice::StandIn,
            Some(f) if f.starts_with("fake:") => EncoderChoice::Fixture(PathBuf::from(&f[5..])),
            _ => EncoderChoice::Real,
        }
    }

    pub fn is_test_double(&self) -> bool {
        !matches!(self, EncoderChoice::Real)
    }
}

/// One encoded output track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackEncode {
    pub target: OutputTarget,
    pub path: PathBuf,
    pub encoder: String,
    pub command: String,
    pub output_tail: String,
    pub calibration: Option<Calibration>,
    /// Units dropped at the head (encoder delay) and kept.
    pub dropped_units: i64,
    pub kept_units: i64,
    /// Sample-exact alignment is established (calibrated or lossless).
    pub aligned: bool,
    pub notes: Vec<String>,
}

pub fn encode_params(t: &OutputTarget) -> Result<encode::EncodeParams, FpsError> {
    let (codec, n) = match t.codec {
        OutCodec::Aac => (TargetCodec::Aac, 1024),
        OutCodec::Dd => (TargetCodec::Ac3, 1536),
        OutCodec::Ddp => (TargetCodec::Eac3, 1536),
        c => {
            return Err(FpsError::Unsupported(format!("{c:?} is not a frame codec")));
        }
    };
    let kbps = t
        .bitrate_kbps
        .ok_or_else(|| FpsError::Plan("lossy output without a bitrate".into()))?;
    Ok(encode::EncodeParams {
        codec,
        aac_object_type: t.aac_object_type,
        sample_rate: t.sample_rate,
        channels: t.channels,
        bitrate_kbps: kbps,
        measured_kbps: kbps as f64,
        vbr: t.vbr,
        dialnorm_db: t.dialnorm_db,
        frame_samples: n,
        tvbr: None,
    })
}

/// qaac TVBR qualities tried by [`calibrate_tvbr`] (uploaders use 73–127).
pub const TVBR_STEPS: [u8; 8] = [64, 73, 82, 91, 100, 109, 118, 127];

/// One TVBR calibration: quality → measured kbps on an excerpt.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TvbrCalibration {
    pub target_kbps: u32,
    pub excerpt_secs: f64,
    pub table: Vec<(u8, f64)>,
    pub chosen: u8,
}

impl TvbrCalibration {
    /// The quality whose bitrate is nearest the target (ties: higher).
    pub fn pick(table: &[(u8, f64)], target: u32) -> u8 {
        table
            .iter()
            .min_by(|a, b| {
                let (da, db) = ((a.1 - target as f64).abs(), (b.1 - target as f64).abs());
                da.total_cmp(&db).then(b.0.cmp(&a.0))
            })
            .map_or(91, |x| x.0)
    }
}

/// Calibrates qaac TVBR to the target bitrate: a 60 s
/// excerpt from the middle of the encoder input is encoded at every
/// [`TVBR_STEPS`] quality and the one closest to `params.bitrate_kbps` is
/// chosen. Cached per input and target.
pub fn calibrate_tvbr(
    enc: &dyn Encoder,
    stage: &Path,
    gain_db: f64,
    params: &encode::EncodeParams,
    cache: &CacheDir,
    scratch: &Path,
) -> Result<TvbrCalibration, FpsError> {
    let f = pcm::PcmFile::open(stage)?;
    let rate = f.sample_rate() as u64;
    let ch = f.channels();
    let n = (60 * rate).min(f.frames());
    let start = (f.frames() - n) / 2;
    let meta = std::fs::metadata(stage).map_err(io_err(stage))?;
    let name = format!(
        "tvbr-{}-{}-{}-{}k-g{:.2}-v1.json",
        stage.file_stem().unwrap_or_default().to_string_lossy(),
        meta.len(),
        enc.identity(params).len(),
        params.bitrate_kbps,
        gain_db
    );
    let (p, _) = cache.get_or_produce("calibration", &name, |tmp| -> Result<(), FpsError> {
        let input = scratch.join("tvbr-excerpt.wav");
        let g = 10f64.powf(gain_db / 20.0) as f32;
        let mut w = pcm::wav::Rf64Writer::create(&input, ch as u16, rate as u32, None)?;
        let x = f.read_interleaved(start, n);
        let y: Vec<f32> = x.iter().map(|v| v * g).collect();
        w.write(&y)?;
        w.finish()?;
        let secs = n as f64 / rate as f64;
        let mut table = Vec::new();
        for q in TVBR_STEPS {
            let mut pq = params.clone();
            pq.tvbr = Some(q);
            pq.vbr = true;
            let out = scratch.join(format!("tvbr-{q}.aac"));
            enc.encode(&input, &out, &pq)?;
            let bytes = std::fs::metadata(&out).map_err(io_err(&out))?.len();
            table.push((q, bytes as f64 * 8.0 / secs / 1000.0));
            let _ = std::fs::remove_file(&out);
        }
        let _ = std::fs::remove_file(&input);
        let c = TvbrCalibration {
            target_kbps: params.bitrate_kbps,
            excerpt_secs: secs,
            chosen: TvbrCalibration::pick(&table, params.bitrate_kbps),
            table,
        };
        std::fs::write(
            tmp,
            serde_json::to_vec_pretty(&c).map_err(|e| FpsError::Plan(e.to_string()))?,
        )
        .map_err(io_err(tmp))?;
        Ok(())
    })?;
    serde_json::from_slice(&std::fs::read(&p).map_err(io_err(&p))?)
        .map_err(|e| FpsError::Plan(format!("TVBR calibration cache: {e}")))
}

/// The encoder object for a lossy target.
pub fn lossy_encoder(
    t: &OutputTarget,
    choice: &EncoderChoice,
    tools: &Tools,
) -> Result<Box<dyn Encoder>, FpsError> {
    lossy_encoder_in(t, choice, tools, &encode::encoders::default_deew_temp())
}

/// [`lossy_encoder`] with deew's temp folder.
pub fn lossy_encoder_in(
    t: &OutputTarget,
    choice: &EncoderChoice,
    tools: &Tools,
    deew_temp: &Path,
) -> Result<Box<dyn Encoder>, FpsError> {
    Ok(match choice {
        EncoderChoice::StandIn => Box::new(StandInEncoder::new(tools.clone())),
        EncoderChoice::Fixture(p) => Box::new(FakeEncoder::from_file(p, 0)?),
        EncoderChoice::Real => match t.codec {
            OutCodec::Aac => {
                if !tools.is_available(ToolId::Qaac) {
                    return Err(FpsError::Unsupported(
                        "The AAC encoder (qaac) is not set up, so this track can't be encoded (qaac also needs Apple's CoreAudio files next to it). Set it up in Settings → Tools.".into(),
                    ));
                }
                Box::new(QaacEncoder::new(tools.clone()))
            }
            OutCodec::Dd | OutCodec::Ddp => {
                if !tools.is_available(ToolId::Deew) {
                    return Err(FpsError::Unsupported(
                        "Dolby encoder not set up — needed for AC-3/E-AC-3 output. \
                         Set it up in Settings → Tools (`--encoder fake` for a plumbing run)"
                            .into(),
                    ));
                }
                Box::new(DeewEncoder::new(tools.clone()).with_temp_dir(deew_temp))
            }
            c => return Err(FpsError::Unsupported(format!("{c:?} is not lossy"))),
        },
    })
}

/// The exact command line for the plan (without running anything).
pub fn command_line(
    t: &OutputTarget,
    choice: &EncoderChoice,
    tools: &Tools,
    input: &Path,
    output: &Path,
) -> Result<String, FpsError> {
    match t.codec {
        OutCodec::Flac => Ok(flac_command(tools, input, output)?.display()),
        OutCodec::TrueHd => Ok(truehd_command(t, choice, tools, input, output)?.display()),
        _ => {
            let enc = lossy_encoder(t, choice, tools)?;
            Ok(enc.command_line(input, output, &encode_params(t)?)?)
        }
    }
}

fn flac_command(
    tools: &Tools,
    input: &Path,
    output: &Path,
) -> Result<tools::ToolCommand, FpsError> {
    Ok(tools
        .command(ToolId::Ffmpeg)?
        .args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
        .path_arg(input)
        .args([
            "-c:a",
            "flac",
            "-sample_fmt",
            "s32",
            "-bits_per_raw_sample",
            "24",
            "-compression_level",
            "8",
            "-f",
            "flac",
        ])
        .path_arg(output)
        .timeout(Duration::from_secs(7200)))
}

fn truehd_command(
    t: &OutputTarget,
    choice: &EncoderChoice,
    tools: &Tools,
    input: &Path,
    output: &Path,
) -> Result<tools::ToolCommand, FpsError> {
    match choice {
        EncoderChoice::Real => {
            // deew 5.x: DEE's TrueHD encoder has no `none` DRC preset, so
            // `-r none` runs through dee_shim (linked next to deew by
            // `Tools::prepare_deew`); `-dn` = DEE `skip:dialnorm=N`.
            let dir = output.parent().unwrap_or(Path::new("."));
            let mut c = tools
                .command(ToolId::Deew)?
                .arg("-i")
                .path_arg(input)
                .arg("-o")
                .path_arg(dir)
                .args(["-f", "thd", "-r", "none"]);
            if let Some(dn) = t.dialnorm_db {
                c = c.args(["-dn", &dn.to_string()]);
            }
            Ok(c.args(["-np", "-la"]).timeout(Duration::from_secs(7200)))
        }
        _ => Ok(tools
            .command(ToolId::Ffmpeg)?
            .args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
            .path_arg(input)
            .args(["-strict", "-2", "-c:a", "truehd", "-f", "truehd"])
            .path_arg(output)
            .timeout(Duration::from_secs(7200))),
    }
}

/// Encodes the stage file (× `gain_db`) to `out`.
pub fn encode_track(
    t: &OutputTarget,
    stage: &Path,
    gain_db: f64,
    out: &Path,
    choice: &EncoderChoice,
    tools: &Tools,
    cache: &CacheDir,
) -> Result<TrackEncode, FpsError> {
    let scratch = cache.scratch_dir("retime-encode")?;
    let res = encode_inner(t, stage, gain_db, out, choice, tools, cache, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    res
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal step taking the inputs of one pipeline stage"
)]
fn encode_inner(
    t: &OutputTarget,
    stage: &Path,
    gain_db: f64,
    out: &Path,
    choice: &EncoderChoice,
    tools: &Tools,
    cache: &CacheDir,
    scratch: &Path,
) -> Result<TrackEncode, FpsError> {
    let frames = pcm::PcmFile::open(stage)?.frames() as i64;
    let input = scratch.join("retime-input.wav");
    let mut notes = Vec::new();
    match t.codec {
        OutCodec::Flac | OutCodec::TrueHd => {
            write_encoder_input(stage, gain_db, 0, 0, &input)?;
            let cmd = if t.codec == OutCodec::Flac {
                flac_command(tools, &input, out)?
            } else {
                notes.push(
                    "TrueHD encoder delay is not calibrated yet (DEE missing): alignment unverified"
                        .into(),
                );
                truehd_command(t, choice, tools, &input, out)?
            };
            let command = cmd.display();
            if t.codec == OutCodec::TrueHd && *choice == EncoderChoice::Real {
                tools.prepare_deew(&cache.root().join("deew-temp"))?;
            }
            let o = cmd.run_checked()?;
            if t.codec == OutCodec::TrueHd && *choice == EncoderChoice::Real {
                // deew writes `<input stem>.thd` into the output folder.
                let produced = out
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join("retime-input.thd");
                if produced.is_file() {
                    std::fs::rename(&produced, out).map_err(io_err(out))?;
                }
            }
            if choice.is_test_double() && t.codec == OutCodec::TrueHd {
                notes.push("TEST DOUBLE: ffmpeg truehd stand-in, not DEE".into());
            }
            Ok(TrackEncode {
                target: t.clone(),
                path: out.to_owned(),
                encoder: if t.codec == OutCodec::Flac {
                    "ffmpeg-flac".into()
                } else if *choice == EncoderChoice::Real {
                    "deew-thd".into()
                } else {
                    "standin-truehd".into()
                },
                command,
                output_tail: o.stderr_tail(8),
                calibration: None,
                dropped_units: 0,
                kept_units: 0,
                aligned: t.codec == OutCodec::Flac,
                notes,
            })
        }
        _ => {
            let mut params = encode_params(t)?;
            let enc = lossy_encoder_in(t, choice, tools, &cache.root().join("deew-temp"))?;
            // Full AAC re-encodes: qaac TVBR calibrated to the source
            // bitrate (uploaders' practice), not CVBR.
            if t.codec == OutCodec::Aac && *choice == EncoderChoice::Real {
                let cal = calibrate_tvbr(enc.as_ref(), stage, gain_db, &params, cache, scratch)?;
                notes.push(format!(
                    "qaac TVBR {} for {} kbps (60 s calibration: {})",
                    cal.chosen,
                    cal.target_kbps,
                    cal.table
                        .iter()
                        .map(|(q, k)| format!("{q}→{k:.0}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                params.tvbr = Some(cal.chosen);
                params.vbr = true;
            }
            let dec = FfmpegEsDecoder::new(tools.clone());
            let cal = encode::calibrate(enc.as_ref(), &params, &dec, cache)?;
            let n = params.frame_samples as i64;
            let c = cal.lead_units(params.frame_samples);
            let pad_front = (c * n - cal.delay_samples).max(0) as usize;
            let keep = (frames + n - 1) / n;
            let pad_back = (keep * n - frames + 2 * n) as usize;
            write_encoder_input(stage, gain_db, pad_front, pad_back, &input)?;
            let raw = scratch.join(format!("retime-raw.{}", params.codec.extension()));
            let log = enc.encode(&input, &raw, &params)?;
            let data = std::fs::read(&raw).map_err(io_err(&raw))?;
            let ix = bitstream::scan(&data)?;
            let have = ix.units.len() as i64;
            if have < c + keep {
                return Err(FpsError::Plan(format!(
                    "encoder produced {have} units, need {} (+{c} delay units)",
                    keep
                )));
            }
            let r = ix.units_byte_range(c as usize..(c + keep) as usize);
            std::fs::write(out, &data[r.start as usize..r.end as usize]).map_err(io_err(out))?;
            if choice.is_test_double() {
                notes.push(format!(
                    "TEST DOUBLE encoder ({}): not a release encode",
                    enc.name()
                ));
            }
            Ok(TrackEncode {
                target: t.clone(),
                path: out.to_owned(),
                encoder: enc.identity(&params),
                command: log.command,
                output_tail: log.output_tail,
                calibration: Some(cal),
                dropped_units: c,
                kept_units: keep,
                aligned: true,
                notes,
            })
        }
    }
}
