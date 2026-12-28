//! Release steps on the session: the retime render and its QC, DTS copied-frame
//! silence, subtitle shifting, naming, mux and the rules validator.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use edl::{Edl, Mode};
use encode::{EsDecoder, FfmpegEsDecoder};
use fps::{EncoderChoice, RetimePlan, RetimeRecord};
use mux::{
    Attachments, AudioField, AudioTitle, MkvFile, MkvTrack, MuxInput, MuxSpec, MuxTrack,
    ReleaseName, Report, RulesContext, StreamFacts, SubKind, SubTitle, TrackKind, VoiceType,
};
use patch::{FilePcm, PcmSource};
use probe::{AudioCodec, Source, StreamInfo};
use qc::{Check, QcReport, Status};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subs::TimeMap;
use sync::{StreamSel, SyncParams, load_track};

use crate::pipeline::{Pcms, Session, absolute, sidecar, take_pcm};

/// `<out>.render.json` of a retime render.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetimeRender {
    /// Always `retime`.
    pub kind: String,
    pub output: PathBuf,
    pub compat: Option<PathBuf>,
    pub history_node: i64,
    pub ref_container_delay_secs: f64,
    pub record: RetimeRecord,
    /// Wall seconds per stage: decode, tempo (sox, parallel), stage
    /// (resample + render + pitch), encode, qc.
    #[serde(default)]
    pub timings: Vec<(String, f64)>,
}

/// What any render left behind (for mux).
#[derive(Debug, Clone)]
pub struct RenderedOutput {
    pub output: PathBuf,
    pub compat: Option<PathBuf>,
    pub ref_container_delay_secs: f64,
    pub retime: bool,
}

impl Session {
    /// The EDL renders through the single-encode pipeline: a retime, or a
    /// variable-speed whole-track encode.
    pub fn is_retime(&self) -> bool {
        self.edl()
            .is_ok_and(|e| matches!(e.mode, Mode::Retime { .. } | Mode::Variable))
    }

    /// A variable-speed whole-track EDL.
    pub fn is_variable(&self) -> bool {
        self.edl().is_ok_and(|e| e.mode == Mode::Variable)
    }

    /// The dub PCM in the EDL's domain: the preview (with its lead) for
    /// same-fps, the libsoxr-retimed preview for a retime EDL (cached; for
    /// AAC dubs it is also the production decode).
    pub(crate) fn model_dub_pcm(&self, edl: &Edl, d: &mut sync::Track) -> Result<FilePcm> {
        let native = d.info.rate;
        let p = take_pcm(d)?;
        if matches!(edl.mode, Mode::Retime { .. }) && p.rate() != native {
            // Non-48 kHz retimes derive as variable (48 kHz output).
            bail!(
                "{}: native rate {native} Hz differs from the 48 kHz preview (re-run analyze: the retime becomes a 48 kHz whole-track encode)",
                d.info.label
            );
        }
        match edl.mode {
            // Speed items are read through `patch::SpeedView` (libsoxr).
            Mode::SameFps | Mode::Variable => Ok(p),
            Mode::Retime { .. } => {
                let key = p
                    .file
                    .path()
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let dd = fps::DecodedDub {
                    pcm: p,
                    tool: "ffmpeg".into(),
                    key,
                    index: None,
                };
                let (f, _, _) = fps::retimed_dub(&self.cache, &dd, fps::edl_ratio(edl)?)?;
                Ok(f)
            }
        }
    }

    /// The dub source and its selected stream.
    pub fn dub_source(&self) -> Result<(Source, StreamInfo)> {
        let s = self.sources()?;
        let src = self.prober().probe(&s.dub.path)?;
        let st = StreamSel::parse(&s.dub.stream)
            .pick(&src)
            .cloned()
            .ok_or_else(|| anyhow!("no dub audio stream '{}'", s.dub.stream))?;
        Ok((src, st))
    }

    /// The intended-output inputs for `edl`: the 48 kHz previews, or for
    /// a same-fps fit of a 44.1 kHz dub the dub at its native rate and the
    /// reference resampled to 44.1 kHz (fills and patches keep the native
    /// rate, format policy).
    pub(crate) fn pcms_for(
        &self,
        edl: &Edl,
        r: &mut sync::Track,
        d: &mut sync::Track,
    ) -> Result<Pcms> {
        if matches!(edl.mode, Mode::SameFps) && edl.rate == 44_100 && d.info.rate == 44_100 {
            let prober = self.prober();
            let dd = prober.decode(&d.source, d.info.stream_index, pcm::Purpose::Native)?;
            let dub = FilePcm::new(dd.open()?, d.info.lead_samples);
            let rd = prober.decode(&r.source, r.info.stream_index, pcm::Purpose::Preview44k)?;
            let lead =
                (r.info.lead_samples as f64 * 44_100.0 / r.info.rate.max(1) as f64).round() as i64;
            return Ok(Pcms {
                dub,
                reference: FilePcm::new(rd.open()?, lead),
            });
        }
        Ok(Pcms {
            dub: self.model_dub_pcm(edl, d)?,
            reference: take_pcm(r)?,
        })
    }

    /// The format policies for the selected fit: a same-fps `plan`
    /// (with the dub index), or a whole-track encode (`None`).
    pub fn format_policy(
        &self,
        plan: Option<(&render::Plan, &bitstream::FrameIndex)>,
    ) -> Result<fps::FormatPolicy> {
        let (_, st) = self.dub_source()?;
        let a = st
            .audio
            .as_ref()
            .ok_or_else(|| anyhow!("the dub stream is not audio"))?;
        let mut facts = fps::FormatFacts {
            codec: fps::codec::codec_label(&a.codec),
            sample_rate: a.sample_rate,
            channels: a.channels,
            atmos: a.atmos || matches!(a.codec, probe::AudioCodec::Eac3 { joc: true }),
            dts_express: a.dts_express,
            lbr_independence: None,
        };
        let mut e = fps::EditFacts {
            whole_track: plan.is_none(),
            ..Default::default()
        };
        if let Some((p, ix)) = plan {
            facts.lbr_independence = ix.lbr_independence();
            facts.dts_express |= facts.lbr_independence.is_some();
            e.patches = p.budget.patches;
            e.patched_secs = p.budget.reencoded_secs;
            e.silence_frames = p.budget.silence_frames;
            let mut last_end: Option<i64> = None;
            for u in &p.units {
                if let render::Unit::Copy { dub, .. } = u {
                    if last_end != Some(dub.start) {
                        e.units_after_cuts.push(dub.start as usize);
                    }
                    last_end = Some(dub.end);
                }
            }
            if facts.dts_express {
                e.cuts_at_entry_points =
                    Some(e.units_after_cuts.iter().all(|&u| ix.lbr_entry_point(u)));
            }
        }
        Ok(fps::format_policy(&facts, &e))
    }

    fn encoder_choice(&self) -> EncoderChoice {
        EncoderChoice::from_setting(self.project.state().settings.encoder.as_deref())
    }

    /// The retime plan for the current EDL.
    pub fn retime_plan(&self, out: Option<PathBuf>) -> Result<RetimePlan> {
        let edl = self.edl()?;
        let (src, st) = self.dub_source()?;
        let audio = st
            .audio
            .as_ref()
            .ok_or_else(|| anyhow!("dub is not audio"))?;
        let ix = if audio.codec.bitstream_codec().is_some() {
            let p = self.prober();
            Some(p.index(&p.demux_audio(&src, st.index)?)?)
        } else {
            None
        };
        let desc = fps::source_desc(&st, ix.as_ref())?;
        let decode = match audio.codec {
            AudioCodec::Ac3 | AudioCodec::Eac3 { .. } | AudioCodec::Dts { .. } => {
                "eac3to (24-bit → f32 RF64, no dialnorm/DRC)"
            }
            _ => "ffmpeg -drc_scale 0 → f32 RF64 at 48 kHz",
        };
        let choice = self.encoder_choice();
        let out = match out {
            Some(o) => absolute(&o)?,
            None => {
                let c = fps::choose_output(&desc)?;
                let p = self.project.path();
                let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                p.with_file_name(format!("{stem}.fitted.{}", c.main.codec.extension()))
            }
        };
        Ok(fps::plan(edl, &desc, decode, &choice, &self.tools, &out)?)
    }

    /// Output path the retime plan uses.
    fn retime_output(plan: &RetimePlan, out: Option<PathBuf>, s: &Session) -> Result<PathBuf> {
        match out {
            Some(o) => absolute(&o),
            None => {
                let p = s.project.path();
                let stem = p.file_stem().unwrap_or_default().to_string_lossy();
                Ok(p.with_file_name(format!(
                    "{stem}.fitted.{}",
                    plan.output.main.codec.extension()
                )))
            }
        }
    }

    /// Retime render (approval given by the caller) + QC.
    pub fn render_retime(
        &mut self,
        out: Option<PathBuf>,
        with_qc: bool,
        with_sync: bool,
    ) -> Result<(RetimeRender, Option<QcReport>)> {
        self.ensure_resolved()?;
        let plan = self.retime_plan(out.clone())?;
        if !plan.blocked.is_empty() {
            bail!("retime render blocked:\n  {}", plan.blocked.join("\n  "));
        }
        let out_path = Self::retime_output(&plan, out, self)?;
        let edl = self.edl()?.clone();
        let (src, st) = self.dub_source()?;
        let prober = self.prober();
        let variable = edl.mode == Mode::Variable;
        let mut timings: Vec<(String, f64)> = Vec::new();
        let t0 = std::time::Instant::now();
        let dd = if variable {
            fps::decode_dub_native(&prober, &src, &st)
        } else {
            fps::decode_dub(&prober, &src, &st)
        }
        .context("production decode of the dub")?;
        let (retimed, stats, cached) = if variable {
            // Every Dub item is resampled from this decode by its own
            // exact ratio inside the stage render (`patch::SpeedView`).
            let (ratio, _) = fps::plan_ratio(&edl)?;
            let frames = dd.pcm.frames();
            let stats = fps::RetimeStats {
                ratio,
                engine: "libsoxr cr64 per item (VHQ steep)".into(),
                input_frames: frames,
                output_frames: edl.out_len(),
                secs: 0.0,
            };
            // Streamed: pages are dropped behind each read (one film in
            // RAM at most).
            let mut pcm = dd.pcm;
            pcm.streaming = true;
            (pcm, stats, false)
        } else {
            let ratio = fps::edl_ratio(&edl)?;
            fps::retimed_dub(&self.cache, &dd, ratio)?
        };
        let s = self.sources()?;
        let mut r = load_track(
            &prober,
            &s.reference.path,
            &StreamSel::parse(&s.reference.stream),
            "ref",
            true,
        )?;
        let reference = take_pcm(&mut r)?;
        timings.push(("decode".into(), t0.elapsed().as_secs_f64()));
        let t0 = std::time::Instant::now();
        // Tempo parts (speed/tempo split): `sox tempo` renders first.
        let (tempo_pcm, tempo_recs) = fps::prepare_tempo(
            &edl,
            &retimed,
            &src.hash.key(),
            &self.tools,
            &fps::tempo_dir(&self.cache)?,
        )?;
        timings.push(("tempo (sox, parallel)".into(), t0.elapsed().as_secs_f64()));
        let t0 = std::time::Instant::now();
        let job = fps::RetimeJob {
            edl: &edl,
            plan: &plan,
            retimed: &retimed,
            retime_stats: stats,
            retimed_from_cache: cached,
            reference: &reference,
            tools: &self.tools,
            cache: &self.cache,
            out: &out_path,
            pitch: Some(fps::PitchParams::default()),
            tempo: tempo_pcm
                .iter()
                .map(|t| t.as_ref().map(|t| t.source()))
                .collect(),
        };
        let mut rec = fps::run(&job)?;
        rec.tempo = tempo_recs;
        let run = t0.elapsed().as_secs_f64();
        timings.push(("resample + stage render".into(), rec.stage.secs));
        timings.push((
            "pitch check + clip guard + encode".into(),
            (run - rec.stage.secs).max(0.0),
        ));
        let mut rr = RetimeRender {
            timings: timings.clone(),
            kind: "retime".into(),
            output: out_path.clone(),
            compat: rec
                .tracks
                .iter()
                .find(|t| t.target.role == fps::Role::Compatibility)
                .map(|t| t.path.clone()),
            history_node: self.project.head(),
            ref_container_delay_secs: self.analysis().map_or(0.0, |a| a.ref_container_delay_secs),
            record: rec,
        };
        std::fs::write(
            sidecar(&out_path, "render.json"),
            serde_json::to_vec_pretty(&rr)?,
        )?;
        self.set_fit_meta("output", &out_path.to_string_lossy())?;
        self.record_render_inputs(&edl)?;
        let qc = if with_qc {
            let t0 = std::time::Instant::now();
            let q = self.qc_retime(&rr, with_sync)?;
            rr.timings.push(("qc".into(), t0.elapsed().as_secs_f64()));
            std::fs::write(
                sidecar(&out_path, "render.json"),
                serde_json::to_vec_pretty(&rr)?,
            )?;
            std::fs::write(
                sidecar(&out_path, "qc.json"),
                serde_json::to_vec_pretty(&q)?,
            )?;
            Some(q)
        } else {
            None
        };
        if let Err(e) = self.write_provenance() {
            tracing::warn!(target: "project", "provenance not written: {e:#}");
        }
        Ok((rr, qc))
    }

    /// QC of a retime render: integrity, duration, true peak
    /// of the decoded output, pitch, and the full final-sync analysis.
    pub fn qc_retime(&self, rr: &RetimeRender, with_sync: bool) -> Result<QcReport> {
        let rec = &rr.record;
        let main = rec.main();
        let mut report = QcReport::default();
        let rate = rec.plan.rate;
        let n = match main.target.codec {
            fps::OutCodec::Aac => 1024,
            fps::OutCodec::Dd | fps::OutCodec::Ddp => 1536,
            _ => 1,
        };
        if n > 1 {
            let data = std::fs::read(&rr.output)?;
            let ix = bitstream::scan(&data)?;
            report.push(qc::integrity(&ix, main.kept_units as u64 * n as u64));
            report.push(qc::continuity(&ix));
        }
        let map = self.matchmap()?;
        let ref_samples = (map.reference.duration_secs * rate as f64).round() as i64;
        let explained = self.tail_explanation()?;
        report.push(crate::pipeline::with_ending(
            qc::duration(
                rec.stage.frames,
                ref_samples,
                n.max(1024),
                rate,
                explained.as_deref(),
            ),
            self.tail_ending()?,
        ));
        report.push(Check::new(
            "encode budget",
            Status::Info,
            format!(
                "retime: the whole track is encoded once ({:.3} s, one generation){}",
                rec.stage.frames as f64 / rate as f64,
                if rec.plan.encoder.is_test_double() {
                    "; TEST DOUBLE encoder"
                } else {
                    ""
                }
            ),
        ));
        report.push(Check::new(
            "clip guard",
            Status::Info,
            format!(
                "render true peak {:+.2} dBTP; gain {:+.2} dB; dialnorm {:?} → {:?}{}",
                rec.guard.true_peak_dbtp,
                rec.guard.gain_db,
                rec.guard.dialnorm_before,
                rec.guard.dialnorm_after,
                rec.guard
                    .notes
                    .iter()
                    .map(|n| format!("; {n}"))
                    .collect::<String>()
            ),
        ));
        // True peak of the decoded output.
        let prober = self.prober();
        let src = prober.probe(&rr.output)?;
        let idx = src
            .info
            .audio_streams()
            .next()
            .map(|s| s.index)
            .ok_or_else(|| anyhow!("output has no audio stream"))?;
        let dec = prober.decode(&src, idx, pcm::Purpose::Preview)?.open()?;
        let mut meter = fps::TruePeakMeter::new(dec.channels())?;
        let mut err = None;
        dec.for_each_chunk(1 << 16, |start, x| {
            let n = (x.len() / dec.channels().max(1)) as u64;
            if err.is_none()
                && let Err(e) = meter.push(x)
            {
                err = Some(e);
            }
            dec.release(start, n);
        });
        if let Some(e) = err {
            return Err(e.into());
        }
        let (tp, _) = meter.finish()?;
        report.push(
            Check::new(
                "true peak",
                if tp > fps::dsp::CLIP_TRIGGER_DBTP {
                    Status::Fail
                } else {
                    Status::Pass
                },
                format!("decoded output true peak {tp:+.2} dBTP (≤ −0.3 for retimed output)"),
            )
            .value(tp),
        );
        if !rec.pitch_items.is_empty() {
            // Variable speed: per item. A tempo-changed segment the
            // user resolved as `resample` is expected to move by
            // −12·log2(speed); everything else must keep the pitch.
            let map = self.matchmap()?;
            let edl = self.edl()?;
            let r = edl.rate as f64;
            for ip in &rec.pitch_items {
                let mid = (ip.out_start + ip.out_end) as f64 / 2.0 / r;
                let seg = map
                    .segments
                    .iter()
                    .find(|s| mid >= s.ref_start && mid < s.ref_end);
                // Expected output pitch: the source bed's offset p minus
                // what the resample part S moves it (speed/tempo split).
                let p_src = seg
                    .and_then(|s| s.pitch.as_ref())
                    .map_or(0.0, |p| p.measured_semitones);
                let s_part = ip
                    .resample
                    .map_or(seg.map_or(1.0, |s| s.speed), |(a, b)| a as f64 / b as f64);
                let expected = if ip.speed.is_some() {
                    p_src - 12.0 * s_part.log2()
                } else {
                    0.0
                };
                let accepted_shift = expected.abs() >= 0.1;
                let m = ip.result.offset_semitones;
                let ok = m.is_finite() && (m - expected).abs() < 0.1;
                let status = match (ok, accepted_shift) {
                    (true, false) => Status::Pass,
                    (true, true) => Status::Info,
                    (false, _) => Status::Warn,
                };
                if let Some((tn, td)) = ip.tempo {
                    report.push(
                        Check::new(
                            "tempo",
                            Status::Info,
                            format!(
                                "{:.1}–{:.1} s: sox tempo {:.6} ({tn}/{td}) × resample {:.6}; source pitch offset {:+.1} cents, output {:+.1} cents vs reference",
                                ip.out_start as f64 / r,
                                ip.out_end as f64 / r,
                                tn as f64 / td as f64,
                                s_part,
                                p_src * 100.0,
                                m * 100.0
                            ),
                        )
                        .at(vec![ip.out_start as f64 / r])
                        .value(m * 100.0),
                    );
                }
                report.push(
                    Check::new(
                        "pitch",
                        status,
                        format!(
                            "{:.1}–{:.1} s {}: {:+.1} cents vs reference (expected {:+.1}){}",
                            ip.out_start as f64 / r,
                            ip.out_end as f64 / r,
                            ip.speed.as_deref().unwrap_or("×1"),
                            m * 100.0,
                            expected * 100.0,
                            if accepted_shift {
                                " — resample-only chosen for a pitch-preserved segment"
                            } else {
                                ""
                            }
                        ),
                    )
                    .at(vec![ip.out_start as f64 / r])
                    .value(m),
                );
            }
        } else if let Some(p) = &rec.pitch {
            report.push(
                Check::new(
                    "pitch",
                    if p.pass { Status::Pass } else { Status::Warn },
                    p.message.clone(),
                )
                .value(p.offset_semitones),
            );
        }
        if with_sync {
            let s = self.sources()?;
            let r = load_track(
                &prober,
                &s.reference.path,
                &StreamSel::parse(&s.reference.stream),
                "ref",
                true,
            )?;
            let out_track = load_track(&prober, &rr.output, &StreamSel::First, "out", true)?;
            let m = sync::analyze_tracks(&r, &out_track, &SyncParams::default())?;
            let expected = self
                .analysis()
                .and_then(|a| a.residuals.first().map(|x| x.error_ms));
            let tol = self.project.state().settings.sync_tolerance();
            let (c, mut s) = qc::final_sync_with(
                &m,
                n.max(1024),
                rate,
                expected,
                Some(qc::SyncLimits::tolerance(n.max(1024), rate, tol)),
            );
            if self.is_variable() {
                // Variable speed: judged per matched region; the
                // anchor-level check is kept as information (a
                // time-stretched source keeps its own jitter).
                let edl = self.edl()?;
                let er = edl.rate as f64;
                let regions: Vec<(f64, f64)> = edl
                    .items
                    .iter()
                    .filter(|i| matches!(i, edl::EdlItem::Dub { .. }))
                    .map(|i| (i.out_start() as f64 / er, i.out_end() as f64 / er))
                    .collect();
                let (rc, rows) = qc::final_sync_regions(&m, &regions, 60.0, n.max(1024), rate, tol);
                let info = |c: Check| Check {
                    status: if c.status == Status::Fail {
                        Status::Info
                    } else {
                        c.status
                    },
                    ..c
                };
                report.push(info(c));
                report.push(info(rc));
                s.regions = rows;
                // Judged by onset envelopes: a resampled tempo segment is
                // pitch-shifted, which starves waveform anchors.
                // On the 8 kHz analysis signals (one small decode each,
                // already cached), not the multi-GB previews.
                if let (Ok(op), Ok(rp)) = (out_track.analysis_signal(), r.analysis_signal()) {
                    let (oc, orows) = qc::final_sync_onset(
                        &op,
                        &rp,
                        out_track.info.lead_secs(),
                        r.info.lead_secs(),
                        &regions,
                        60.0,
                        n.max(1024),
                        rate,
                        tol,
                    );
                    report.push(oc);
                    s.onset_regions = orows;
                }
            } else {
                report.push(c);
            }
            report.sync = Some(s);
        }
        Ok(report)
    }

    /// DTS silence for same-fps renders: the copied frame, picked with
    /// decoded peaks of the dub preview and verified by decoding a run of
    /// it.
    pub(crate) fn dts_silence(
        &self,
        dub: &crate::pipeline::DubStream,
        dub_pcm: &FilePcm,
    ) -> Result<Vec<u8>> {
        let scratch = self.cache.scratch_dir("dts-silence")?;
        let ix = &dub.index;
        let peak = |u: usize| -> Option<f32> {
            let unit = ix.units.get(u)?;
            let x = dub_pcm.read(unit.start_sample as i64, unit.samples as usize);
            let p = x.iter().fold(0f32, |m, v| m.max(v.abs()));
            Some(20.0 * p.max(1e-12).log10())
        };
        let dec = FfmpegEsDecoder::new(self.tools.clone());
        let r =
            encode::dts_copied_silence(ix, &dub.data, peak, Some(&dec as &dyn EsDecoder), &scratch);
        let _ = std::fs::remove_dir_all(&scratch);
        match r {
            Ok(s) => Ok(s.bytes),
            Err(e) => bail!(
                "{e}\nfallback: a leading delay can go into the container \
                 (mux --sync), a mid-stream gap must be resolved as a fill from the reference"
            ),
        }
    }

    /// Output of the last render of the selected fit, either kind.
    pub fn rendered(&self) -> Result<RenderedOutput> {
        self.rendered_for(&self.fit_id()?)
    }

    /// Output of the last render of fitted track `fit`.
    pub fn rendered_for(&self, fit: &str) -> Result<RenderedOutput> {
        let out = self
            .fit_meta_for(fit, "output")?
            .ok_or_else(|| anyhow!("fitted track {fit}: nothing rendered yet (render it first)"))?;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sidecar(Path::new(&out), "render.json"))?)?;
        Ok(RenderedOutput {
            output: PathBuf::from(&out),
            compat: v["compat"].as_str().map(PathBuf::from),
            ref_container_delay_secs: v["ref_container_delay_secs"].as_f64().unwrap_or(0.0),
            retime: v["kind"].as_str() == Some("retime"),
        })
    }

    /// The time map of the current EDL for subtitles from the dub source.
    pub fn subtitle_map(&self) -> Result<TimeMap> {
        let edl = self.edl()?;
        let map = self.matchmap()?;
        Ok(TimeMap::from_edl(
            edl,
            map.dub.container_delay_secs,
            map.reference.container_delay_secs,
        ))
    }
}

// ------------------------------------------------------------------ naming

/// Naming and title inputs (the MCP/Api `naming` object and the CLI
/// flags; unset fields are suggested from the base file name, the base
/// video stream and the best Ukrainian track, see [`naming_detail`]). An
/// empty string means "none" and beats a suggestion.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct NamingArgs {
    /// International title (IMDb), with punctuation.
    pub title: Option<String>,
    /// The original title when it differs (written after `AKA`).
    pub aka: Option<String>,
    /// Country of first certification, only to tell apart the same name
    /// and year (`US`).
    pub locale: Option<String>,
    pub year: Option<u32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// `episode` | `season` | `daily` | `special` | `extras` | `ova` |
    /// `film`: which of season / episode / daily / special apply.
    pub episode_form: Option<String>,
    /// Daily shows: `YYYY-MM-DD` or `YYYY-MM`.
    pub daily: Option<String>,
    /// After the season label: a special's name, `Extras` or `OVA`.
    pub special: Option<String>,
    /// BDRemux | BDRip | WEB-DL | WEBRip | HDDVDRemux | HDDVDRip |
    /// `Disc image` | `HDTV`.
    pub kind: Option<String>,
    pub resolution: Option<String>,
    /// WEB: the service (`NF`); disc images: `Blu-ray` / `3D Blu-ray` /
    /// `UHD Blu-ray`; broadcasts: `HDTV` / `UHDTV`.
    pub source: Option<String>,
    pub hdr: Option<String>,
    pub vcodec: Option<String>,
    /// Director's Cut, Extended Cut, … (empty = theatrical).
    pub cut: Option<String>,
    /// IMAX | Open Matte | MAR.
    pub ratio: Option<String>,
    pub hybrid: Option<bool>,
    /// REPACK | REPACK2 | PROPER | PROPER2 | RERip | RERip2.
    pub repack: Option<String>,
    /// Remastered, Restored, Criterion, …
    pub edition: Option<String>,
    /// Three-letter disc region (`USA`).
    pub region: Option<String>,
    pub three_d: Option<bool>,
    /// The audio field's codec (DD, DD+, TrueHD, DTS-HD MA, …); empty: no
    /// audio field. Default: from the best Ukrainian track when needed.
    pub acodec: Option<String>,
    pub channels: Option<String>,
    /// Atmos | Auro3D.
    pub object: Option<String>,
    /// Optional (pages/33: "if needed"); never taken from the base.
    pub tag: Option<String>,
    /// DUB / MVO / DVO / SVO.
    pub voice: Option<String>,
    /// Source of the dub (TV channel, service, author).
    pub dub_source: Option<String>,
    pub studio: Option<String>,
    pub original_lang: Option<String>,
    /// MKV Title suffix for series (`S01E01 <episode name>`).
    pub episode_name: Option<String>,
}

impl NamingArgs {
    /// `self` with unset fields taken from `other`.
    pub fn or(self, other: &NamingArgs) -> NamingArgs {
        macro_rules! pick {
            ($($f:ident),*) => { NamingArgs { $($f: self.$f.or_else(|| other.$f.clone()),)* } };
        }
        pick!(
            title,
            aka,
            locale,
            year,
            season,
            episode,
            episode_form,
            daily,
            special,
            kind,
            resolution,
            source,
            hdr,
            vcodec,
            cut,
            ratio,
            hybrid,
            repack,
            edition,
            region,
            three_d,
            acodec,
            channels,
            object,
            tag,
            voice,
            dub_source,
            studio,
            original_lang,
            episode_name
        )
    }
}

/// Resolution field from the video's pixel dimensions (`1920x1080`).
pub fn resolution_of(dims: &str) -> Option<String> {
    let (w, h) = dims.split_once('x')?;
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    Some(mux::mediainfo::resolution_of(w, h, false))
}

/// VCodec field from mkvmerge's codec name, in the form the type needs
/// (pages/33).
pub fn vcodec_for(kind: &str, mkv_codec: &str) -> Option<String> {
    let format = if mkv_codec.contains("HEVC") || mkv_codec.contains("265") {
        "HEVC"
    } else if mkv_codec.contains("AVC") || mkv_codec.contains("264") {
        "AVC"
    } else if mkv_codec.contains("VC-1") || mkv_codec.contains("VC1") {
        "VC-1"
    } else if mkv_codec.contains("MPEG-1/2") || mkv_codec.contains("MPEG-2") {
        "MPEG-2"
    } else if mkv_codec.contains("VP9") {
        "VP9"
    } else {
        return None;
    };
    let v = mux::mediainfo::VideoFacts {
        format: format.into(),
        ..Default::default()
    };
    mux::mediainfo::vcodec_for(mux::name::Form::of(kind, None), &v).map(|x| x.0)
}

/// The audio field for the best Ukrainian track's facts (whether the name
/// needs it is [`mux::name::audio_needed`]).
pub fn audio_field_of(facts: &StreamFacts) -> Option<AudioField> {
    let (codec, object) = mux::name::acodec_of(&facts.format)?;
    (!facts.channels.is_empty()).then(|| AudioField {
        codec: codec.into(),
        channels: facts.channels.clone(),
        object: object.map(str::to_string),
    })
}

/// ACodec field for the best Ukrainian track: only lossless and/or Atmos
/// (outside disc images).
pub fn audio_field(facts: &StreamFacts) -> Option<AudioField> {
    let a = audio_field_of(facts)?;
    mux::name::audio_needed(mux::name::Form::Unknown, Some(&a))
        .0
        .then_some(a)
}

/// A naming value filled in for the user, with why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Suggested {
    pub field: String,
    pub value: serde_json::Value,
    pub reason: String,
}

/// The base file name and the stream disagree; the stream's value is
/// used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NamingConflict {
    pub field: String,
    pub from_name: String,
    pub from_stream: String,
    pub reason: String,
}

/// The release name with how every field was found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct NamingDetail {
    pub release: ReleaseName,
    /// Required fields nothing gave (`kind`, `resolution`, `title`,
    /// `year`): placeholders in `release`.
    pub missing: Vec<&'static str>,
    pub suggested: Vec<Suggested>,
    pub conflicts: Vec<NamingConflict>,
    /// The audio field: needed, and why.
    pub audio_needed: bool,
    pub audio_reason: String,
    /// The best Ukrainian track's audio field (also when not needed).
    pub audio_value: Option<AudioField>,
    /// Scene names: the episode title (for the MKV Title).
    pub episode_name: Option<String>,
    /// The base file name was read in the scene order.
    pub scene_order: bool,
}

/// Inputs of [`naming_detail`] besides the request.
#[derive(Debug, Clone, Default)]
pub struct NamingInputs<'a> {
    /// MediaInfo's facts of the base video (none: mkvmerge's frame size).
    pub video: Option<&'a mux::mediainfo::VideoFacts>,
    /// The project's default release tag (Settings).
    pub default_tag: Option<&'a str>,
}

fn nonempty(v: &Option<String>) -> Option<String> {
    v.clone().filter(|x| !x.is_empty())
}

/// Builds the release name: the request's fields, then suggestions from
/// the base file name (pages/33 or scene order), the base video stream
/// and the best Ukrainian track.
pub fn naming_detail(
    args: &NamingArgs,
    base: &MkvFile,
    dub: &StreamFacts,
    inp: &NamingInputs,
) -> NamingDetail {
    use mux::name::{self, Form};
    let mut d = NamingDetail::default();
    let fname = base.path.file_name().and_then(|f| f.to_str()).unwrap_or("");
    let g = name::guess(fname);
    d.scene_order = g.order == name::NameOrder::Scene;
    let from_name = if d.scene_order {
        "from the base file name (foreign order)"
    } else {
        "from the base file name"
    };
    let mut sug = |field: &str, value: serde_json::Value, reason: String| {
        d.suggested.push(Suggested {
            field: field.into(),
            value,
            reason,
        });
    };
    // A text field: given (empty = none), else the base name's.
    macro_rules! text {
        ($f:ident, $g:expr, $why:expr) => {
            match &args.$f {
                Some(v) => (!v.is_empty()).then(|| v.clone()),
                None => match $g {
                    Some(x) => {
                        sug(stringify!($f), json!(x), $why.to_string());
                        Some(x)
                    }
                    None => None,
                },
            }
        };
    }
    macro_rules! flag {
        ($f:ident, $g:expr) => {
            match args.$f {
                Some(b) => b,
                None if $g => {
                    sug(stringify!($f), json!(true), from_name.to_string());
                    true
                }
                None => false,
            }
        };
    }
    let mut missing = Vec::new();
    let title = text!(title, g.name.clone(), from_name).unwrap_or_else(|| {
        missing.push("title");
        "Title".into()
    });
    let aka = text!(aka, g.aka.clone(), from_name);
    let locale = text!(locale, g.locale.clone(), from_name);
    let year = match args.year {
        Some(y) => y,
        None => match g.year {
            Some(y) => {
                sug("year", json!(y), from_name.to_string());
                y
            }
            None => {
                missing.push("year");
                0
            }
        },
    };
    // Season / episode.
    let form_given = args.episode_form.as_deref().filter(|x| !x.is_empty());
    let mut season = match args.season {
        Some(s) => Some(s),
        None => g
            .season
            .inspect(|s| sug("season", json!(s), from_name.to_string())),
    };
    let mut episode = match args.episode {
        Some(e) => Some(e),
        None => g
            .episode
            .inspect(|e| sug("episode", json!(e), from_name.to_string())),
    };
    let mut daily = text!(daily, g.daily.clone(), from_name);
    let mut special = text!(special, g.special.clone(), from_name);
    match form_given {
        Some("film") => (season, episode, daily, special) = (None, None, None, None),
        Some("season") => (episode, daily, special) = (None, None, None),
        Some("episode") => (daily, special) = (None, None),
        Some("daily") => (season, episode, special) = (None, None, None),
        Some("extras") => (episode, daily, special) = (None, None, Some("Extras".into())),
        Some("ova") => (episode, daily, special) = (None, None, Some("OVA".into())),
        Some("special") => daily = None,
        _ => {}
    }
    if daily.is_some() {
        (season, episode) = (None, None);
    }
    if form_given.is_some_and(|f| f != "film" && f != "daily") && season.is_none() {
        season = Some(1);
    }
    let cut = text!(cut, g.cut.clone(), from_name);
    let ratio = text!(ratio, g.ratio.clone(), from_name);
    let hybrid = flag!(hybrid, g.hybrid);
    let repack = text!(repack, g.repack.clone(), from_name);
    let edition = text!(edition, g.edition.clone(), from_name);
    let three_d = flag!(three_d, g.three_d);
    // The type, then what follows from it.
    let type_choice = match &args.kind {
        Some(k) if !k.is_empty() => k.clone(),
        _ => match &g.kind {
            Some(k) => {
                sug(
                    "kind",
                    json!(k),
                    g.kind_reason
                        .clone()
                        .map(|r| format!("{r}, from the base file name"))
                        .unwrap_or_else(|| from_name.to_string()),
                );
                k.clone()
            }
            None => {
                missing.push("kind");
                String::new()
            }
        },
    };
    let form = Form::of(&type_choice, None);
    let kind = match form {
        Form::DiscImage | Form::Broadcast => String::new(),
        _ if type_choice.is_empty() => "TYPE".into(),
        _ => type_choice.clone(),
    };
    let region = match form {
        Form::WebDl | Form::WebRip | Form::Broadcast => nonempty(&args.region),
        _ => text!(region, g.region.clone(), from_name),
    };
    // Resolution: the request, else the stream (the name when it
    // disagrees is a conflict), else the name.
    let video = base.of_kind(TrackKind::Video).next();
    let stream_res: Option<(String, String)> = match inp.video {
        Some(v) => v.resolution.clone().map(|r| {
            (
                r,
                format!(
                    "from the video stream: {}×{} {}",
                    v.width,
                    v.height,
                    if v.interlaced {
                        "interlaced"
                    } else {
                        "progressive"
                    }
                ),
            )
        }),
        None => video
            .and_then(|v| v.pixel_dimensions.clone())
            .and_then(|p| {
                resolution_of(&p)
                    .map(|r| (r, format!("from the video stream: {}", p.replace('x', "×"))))
            }),
    };
    let resolution = match nonempty(&args.resolution) {
        Some(r) => r,
        None => match (&stream_res, &g.resolution) {
            (Some((s, why)), n) => {
                if let Some(n) = n.as_ref().filter(|n| *n != s) {
                    d.conflicts.push(NamingConflict {
                        field: "resolution".into(),
                        from_name: n.clone(),
                        from_stream: s.clone(),
                        reason: format!("the file name says {n}, the video stream is {s}"),
                    });
                }
                sug("resolution", json!(s), why.clone());
                s.clone()
            }
            (None, Some(n)) => {
                sug("resolution", json!(n), from_name.to_string());
                n.clone()
            }
            (None, None) => {
                missing.push("resolution");
                "RES".into()
            }
        },
    };
    // HDR: as the resolution (MediaInfo knows SDR too).
    let hdr = match &args.hdr {
        Some(h) => (!h.is_empty()).then(|| h.clone()),
        None => match inp.video {
            Some(v) => {
                if g.hdr != v.hdr
                    && let Some(n) = &g.hdr
                {
                    d.conflicts.push(NamingConflict {
                        field: "hdr".into(),
                        from_name: n.clone(),
                        from_stream: v.hdr.clone().unwrap_or_else(|| "SDR".into()),
                        reason: format!(
                            "the file name says {n}, the video stream: {}",
                            v.hdr_reason
                        ),
                    });
                }
                sug(
                    "hdr",
                    v.hdr.clone().map(|h| json!(h)).unwrap_or(json!("")),
                    format!("from the video stream: {}", v.hdr_reason),
                );
                v.hdr.clone()
            }
            None => text!(hdr, g.hdr.clone(), from_name),
        },
    };
    let vcodec = match &args.vcodec {
        Some(c) => (!c.is_empty()).then(|| c.clone()),
        None => {
            let from_stream = match inp.video {
                Some(v) => mux::mediainfo::vcodec_for(form, v)
                    .map(|(c, why)| (c, format!("from the video stream: {why}"))),
                None => video.and_then(|v| {
                    vcodec_for(&type_choice, &v.codec)
                        .map(|c| (c, format!("from the video stream ({})", v.codec)))
                }),
            };
            match from_stream {
                Some((c, why)) => {
                    sug("vcodec", json!(c), why);
                    Some(c)
                }
                None => text!(vcodec, g.vcodec.clone(), from_name),
            }
        }
    };
    // SOURCE by type.
    let source = match form {
        Form::WebDl | Form::WebRip => text!(source, g.source.clone(), from_name),
        Form::DiscImage | Form::Broadcast => match nonempty(&args.source) {
            Some(s) => Some(s),
            None => {
                let s = match (form, g.source.as_deref()) {
                    (_, Some(x)) if form.sources().contains(&x) => x.to_string(),
                    (Form::DiscImage, _) if three_d => "3D Blu-ray".into(),
                    (Form::DiscImage, _) if resolution == "2160p" => "UHD Blu-ray".into(),
                    (Form::DiscImage, _) => "Blu-ray".into(),
                    _ if resolution == "2160p" => "UHDTV".into(),
                    _ => "HDTV".into(),
                };
                sug("source", json!(s), format!("{type_choice} at {resolution}"));
                Some(s)
            }
        },
        // Remuxes and rips have no SOURCE: only what the user typed
        // (the check flags it).
        _ => nonempty(&args.source),
    };
    // The audio field (best Ukrainian track).
    d.audio_value = audio_field_of(dub);
    let (needed, why) = name::audio_needed(form, d.audio_value.as_ref());
    d.audio_needed = needed;
    d.audio_reason = why;
    let audio = match &args.acodec {
        Some(c) if c.is_empty() => None,
        Some(c) => Some(AudioField {
            codec: c.clone(),
            channels: nonempty(&args.channels)
                .or(d.audio_value.as_ref().map(|a| a.channels.clone()))
                .unwrap_or_default(),
            object: match &args.object {
                Some(o) => nonempty(&Some(o.clone())),
                None => d.audio_value.as_ref().and_then(|a| a.object.clone()),
            },
        }),
        None if needed => {
            let mut a = d.audio_value.clone().expect("needed");
            if let Some(ch) = nonempty(&args.channels) {
                a.channels = ch;
            }
            if let Some(o) = &args.object {
                a.object = nonempty(&Some(o.clone()));
            }
            sug(
                "acodec",
                json!(a.codec),
                format!("from the best Ukrainian track: {}", d.audio_reason),
            );
            Some(a)
        }
        None => None,
    };
    // The tag: given, else the Settings default; never the base's.
    let tag = match &args.tag {
        Some(t) => (!t.is_empty()).then(|| t.clone()),
        None => inp.default_tag.filter(|t| !t.is_empty()).map(|t| {
            sug(
                "tag",
                json!(t),
                "the default release tag in Settings".into(),
            );
            t.to_string()
        }),
    };
    if args.episode_name.is_none() && season.is_some() {
        d.episode_name = g.episode_name.clone();
        if let Some(n) = &d.episode_name {
            sug("episode_name", json!(n), from_name.to_string());
        }
    }
    d.release = ReleaseName {
        name: title,
        aka,
        locale,
        season,
        episode,
        daily,
        special,
        year,
        cut,
        ratio,
        hybrid,
        repack,
        edition,
        region,
        three_d,
        source,
        kind,
        resolution,
        hdr,
        vcodec,
        audio,
        tag,
    };
    d.missing = missing;
    d
}

/// Builds the release name from the arguments, the base file name and the
/// fitted dub's facts.
pub fn release_name(args: &NamingArgs, base: &MkvFile, dub: &StreamFacts) -> Result<ReleaseName> {
    let (r, missing) = release_name_with_gaps(args, base, dub);
    if missing.is_empty() {
        return Ok(r);
    }
    bail!("{}", naming_missing_words(&missing))
}

/// The naming fields the base file name can't give and nobody set, in
/// words (the mux refusal; CLI flags in brackets).
pub fn naming_missing_words(missing: &[&str]) -> String {
    let words: Vec<&str> = missing
        .iter()
        .map(|m| match *m {
            "kind" => {
                "the release type (BDRemux, BDRip, WEB-DL, WEBRip, a disc image or HDTV; --type)"
            }
            "resolution" => "the resolution (--res)",
            "title" => "the title (--title)",
            "year" => "the year (--year)",
            o => o,
        })
        .collect();
    format!(
        "Naming needs {}: the base file name doesn't give them. Fill them in on the Mux page.",
        words.join(", ")
    )
}

/// The release name with placeholders where a field is missing, and the
/// missing fields (`kind`, `resolution`, `title`, `year`): the preview is
/// built around them; the mux refuses until they are set.
pub fn release_name_with_gaps(
    args: &NamingArgs,
    base: &MkvFile,
    dub: &StreamFacts,
) -> (ReleaseName, Vec<&'static str>) {
    let d = naming_detail(args, base, dub, &NamingInputs::default());
    (d.release, d.missing)
}

/// Voice / source / studio defaults from the base's Ukrainian track title.
fn base_voice(base: &MkvFile) -> NamingArgs {
    let t = base
        .of_kind(TrackKind::Audio)
        .filter(|t| mux::lang::same(&t.lang, "ukr"))
        .find_map(|t| t.name.as_deref().and_then(|n| AudioTitle::parse(n).ok()));
    NamingArgs {
        voice: t
            .as_ref()
            .and_then(|t| t.voice)
            .map(|v| v.as_str().to_string()),
        dub_source: t.as_ref().and_then(|t| t.source.clone()),
        studio: t.as_ref().and_then(|t| t.studio.clone()),
        ..Default::default()
    }
}

// ------------------------------------------------------------------ mux

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuxOptions {
    pub out_dir: Option<PathBuf>,
    pub naming: NamingArgs,
    /// Base audio languages to keep (default: the reference's language).
    pub keep_audio: Option<Vec<String>>,
    /// Keep the base's own Ukrainian audio tracks too.
    pub keep_base_ukr: bool,
    /// Keep the base's subtitle tracks.
    pub base_subs: bool,
    /// Take the dub file's subtitle tracks, shifted along the EDL (a
    /// constant shift becomes `--sync` on the dub file's tracks; otherwise
    /// they are extracted and shifted with `subs::shift_file`).
    #[serde(default)]
    pub dub_subs: bool,
    /// Subtitle files that are already shifted (`subs-shift` output).
    #[serde(default)]
    pub extra_subs: Vec<SubFile>,
}

impl Default for MuxOptions {
    fn default() -> Self {
        Self {
            out_dir: None,
            naming: NamingArgs::default(),
            keep_audio: None,
            keep_base_ukr: false,
            base_subs: true,
            dub_subs: false,
            extra_subs: vec![],
        }
    }
}

/// An already-shifted subtitle file to mux.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SubFile {
    pub path: PathBuf,
    /// ISO 639-2 language (default `ukr`).
    #[serde(default)]
    pub lang: Option<String>,
    /// Track title (pages/40); default: built from the language and kind.
    #[serde(default)]
    pub title: Option<String>,
    /// Forced (signs/songs) rather than full.
    #[serde(default)]
    pub forced: bool,
}

/// A subtitle track to extract and shift before the mux.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubPrep {
    pub dub_track: u32,
    pub extracted: PathBuf,
    pub shifted: PathBuf,
    /// Layout mux: the subtitle file is already extracted
    /// (`extracted`) and is shifted along this map. `None` = the legacy dub
    /// subtitles (extracted from the dub, the fit's map).
    #[serde(default)]
    pub map: Option<TimeMap>,
    /// Ad removal applied before the shift.
    #[serde(default, skip_serializing_if = "subs::Removal::is_empty")]
    pub removal: subs::Removal,
}

/// One output track of a layout mux (for post-mux verification).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuxedTrack {
    /// Track id in the output file (= its position).
    pub out_id: u32,
    pub track: String,
    pub treatment: String,
    pub kind: String,
    pub lang: String,
    pub title: Option<String>,
}

/// Post-mux check of one output track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackVerify {
    pub out_id: u32,
    pub track: String,
    pub treatment: String,
    pub kind: String,
    pub lang: String,
    pub title: Option<String>,
    /// What it was measured against.
    pub reference: String,
    /// Audio: container-time segment offsets (ms); subtitles: the residual
    /// alignment offset(s).
    pub offsets_ms: Vec<f64>,
    pub median_ms: Option<f64>,
    pub expected_ms: Option<f64>,
    /// Audio: strong anchors; subtitles: cues.
    pub count: usize,
    /// Subtitles: share of cue time inside reference activity.
    pub confidence: Option<f64>,
    pub tolerance_ms: f64,
    pub pass: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuxPlan {
    pub spec: MuxSpec,
    pub release: ReleaseName,
    pub file_name: String,
    pub mkv_title: String,
    pub titles: Vec<String>,
    pub notes: Vec<String>,
    pub fitted_output_id: u32,
    pub original_lang: Option<String>,
    pub naming: NamingArgs,
    /// Dub subtitle tracks extracted and shifted by `mux_run`.
    #[serde(default)]
    pub sub_preps: Vec<SubPrep>,
    /// Global tags XML written by `mux_run` to `spec.global_tags`.
    #[serde(default)]
    pub global_tags_xml: Option<String>,
    /// Layout mux: every output track, the fitted ids for the
    /// validator, and the layout's own warnings.
    #[serde(default)]
    pub layout_tracks: Vec<MuxedTrack>,
    #[serde(default)]
    pub fitted_ids: Vec<u32>,
    #[serde(default)]
    pub findings: Vec<mux::Finding>,
    /// Naming fields still to fill in (`kind`, `resolution`, `title`,
    /// `year`; the preview only: a mux plan never has any).
    #[serde(default)]
    pub naming_missing: Vec<String>,
    /// Naming values filled in for the user, with why.
    #[serde(default)]
    pub naming_suggested: Vec<Suggested>,
    #[serde(default)]
    pub naming_conflicts: Vec<NamingConflict>,
    /// The audio field: needed, why, and the best Ukrainian track's value.
    #[serde(default)]
    pub audio_needed: bool,
    #[serde(default)]
    pub audio_reason: String,
    #[serde(default)]
    pub audio_value: Option<AudioField>,
    /// Cover, chapters, tags, fonts and attachments.
    #[serde(default)]
    pub extras: crate::mux_extras::ExtrasReport,
    /// Files the run writes before mkvmerge (edited chapters, per-track
    /// tags): (path, contents).
    #[serde(default)]
    pub write_files: Vec<(PathBuf, String)>,
}

impl MuxPlan {
    pub fn describe(&self, tools: &tools::Tools) -> String {
        let mut s = format!(
            "release: {}\nfile:    {}\nMKV Title: '{}'\ntracks (output order):\n",
            self.release.release(),
            self.file_name,
            self.mkv_title
        );
        for t in &self.titles {
            s.push_str(&format!("  {t}\n"));
        }
        for n in &self.notes {
            s.push_str(&format!("note: {n}\n"));
        }
        for p in &self.sub_preps {
            s.push_str(&format!(
                "$ mkvextract <dub> tracks {}:{} && shift → {}\n",
                p.dub_track,
                p.extracted.display(),
                p.shifted.display()
            ));
        }
        if let Some(x) = &self.global_tags_xml {
            s.push_str(&format!("global tags:\n{x}"));
        }
        for (p, x) in &self.write_files {
            s.push_str(&format!("{}:\n{x}", p.display()));
        }
        if let Ok(c) = self.spec.display(tools) {
            s.push_str(&format!("$ {}\n", c.replace('\n', "\n$ ")));
        }
        s
    }
}

/// Post-mux sync: the dub extracted from the muxed file (with its delay)
/// against the base's reference track, in container time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostMuxSync {
    pub reference_delay_ms: f64,
    pub muxed_dub_delay_ms: f64,
    pub muxed_reference_delay_ms: Option<f64>,
    /// Segment offsets `ref − dub` in container time.
    pub container_offsets_ms: Vec<f64>,
    pub median_anchor_ms: f64,
    pub max_abs_anchor_ms: f64,
    pub strong_anchors: usize,
    pub expected_ms: Option<f64>,
    pub tolerance_ms: f64,
    pub pass: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuxReport {
    pub plan: MuxPlan,
    pub run: mux::MuxRun,
    pub validation: Report,
    pub sync: Option<PostMuxSync>,
    /// Layout mux: every audio and subtitle track checked.
    #[serde(default)]
    pub tracks: Vec<TrackVerify>,
    /// Titles rewritten from the statistics tags, MediaInfo summary and
    /// cross-check.
    #[serde(default)]
    pub after_mux: crate::mediainfo::AfterMux,
}

fn kind_rank(name: Option<&str>, forced: bool, commentary: bool) -> (u8, u8) {
    let x = name.and_then(|n| SubTitle::parse(n).ok());
    let com = commentary || x.as_ref().is_some_and(|x| x.commentary.is_some());
    let k = x.and_then(|x| x.kind).or(forced.then_some(SubKind::Forced));
    let kr = if com {
        3
    } else {
        match k {
            Some(SubKind::Forced) => 0,
            Some(SubKind::Full) | None => 1,
            Some(SubKind::Sdh) => 2,
        }
    };
    (kr, u8::from(k == Some(SubKind::Forced)))
}

fn lang_rank(lang: &str, original: Option<&str>) -> u8 {
    let orig_eng = original.is_some_and(|o| mux::lang::same(o, "eng"));
    if mux::lang::same(lang, "ukr") {
        0
    } else if mux::lang::same(lang, "eng") && !orig_eng {
        1
    } else if original.is_some_and(|o| mux::lang::same(lang, o)) {
        2
    } else {
        3
    }
}

impl Session {
    /// Builds the mux (nothing runs).
    pub fn mux_plan(&self, o: &MuxOptions) -> Result<MuxPlan> {
        let rendered = self.rendered()?;
        let s = self.sources()?;
        let base = mux::identify(&self.tools, &s.base)?;
        let saved: NamingArgs = self
            .project
            .meta("naming")?
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        let ref_lang = {
            let src = self.prober().probe(&s.reference.path)?;
            StreamSel::parse(&s.reference.stream)
                .pick(&src)
                .and_then(|x| x.lang.clone())
        };
        let naming = o
            .naming
            .clone()
            .or(&saved)
            .or(&base_voice(&base))
            .or(&NamingArgs {
                original_lang: ref_lang.clone(),
                ..Default::default()
            });
        let original = naming.original_lang.clone();
        let mut notes = Vec::new();

        // The fitted dub (and compatibility track) facts.
        let facts_of = |p: &Path| -> Result<StreamFacts> {
            let data = std::fs::read(p)?;
            match bitstream::scan(&data) {
                Ok(ix) => StreamFacts::from_index(&ix)
                    .ok_or_else(|| anyhow!("{}: no stream facts", p.display())),
                Err(_) => {
                    // FLAC/TrueHD: ask mkvmerge.
                    let m = mux::identify(&self.tools, p)?;
                    let t = m
                        .of_kind(TrackKind::Audio)
                        .next()
                        .ok_or_else(|| anyhow!("{}: no audio", p.display()))?;
                    let mut f = t.facts();
                    if f.bitrate_kbps.is_none() {
                        let secs = m.duration_ns.unwrap_or(0) as f64 / 1e9;
                        if secs > 0.0 {
                            f.bitrate_kbps =
                                Some((data.len() as f64 * 8.0 / secs / 1000.0).round() as u32);
                        }
                    }
                    Ok(f)
                }
            }
        };
        let dub_facts = facts_of(&rendered.output)?;
        let voice = naming
            .voice
            .as_deref()
            .map(|v| VoiceType::parse(v).ok_or_else(|| anyhow!("--voice DUB|MVO|DVO|SVO, not {v}")))
            .transpose()?;
        let voice = match voice {
            Some(v) => v,
            None => {
                notes.push(
                    "no --voice given and none on the base's Ukrainian track: MVO assumed".into(),
                );
                VoiceType::Mvo
            }
        };
        let dub_title = |f: &StreamFacts| {
            AudioTitle::new("ukr", f)
                .with_voice(
                    voice,
                    naming.dub_source.as_deref(),
                    naming.studio.as_deref(),
                )
                .to_string()
        };
        let video = self.video_facts_of(&s.base);
        let detail = naming_detail(
            &naming,
            &base,
            &dub_facts,
            &NamingInputs {
                video: video.as_ref(),
                default_tag: self.project.state().settings.release_tag.as_deref(),
            },
        );
        if !detail.missing.is_empty() {
            bail!("{}", naming_missing_words(&detail.missing));
        }
        let release = detail.release;
        let file_name = release.file_name("mkv");
        let out_dir = match &o.out_dir {
            Some(d) => absolute(d)?,
            None => self
                .project
                .path()
                .parent()
                .unwrap_or(Path::new("."))
                .to_owned(),
        };
        let mkv_title = if release.is_series() {
            let l = release.episode_label().unwrap_or_default();
            match &naming.episode_name {
                Some(n) => format!("{l} {n}"),
                None => l,
            }
        } else {
            release.release()
        };

        // Inputs: 0 = base, 1 = fitted dub, 2 = compatibility track.
        let sync_ms = rendered.ref_container_delay_secs * 1000.0;
        if (sync_ms - sync_ms.round()).abs() > 1e-6 {
            notes.push(format!(
                "reference container delay {sync_ms:.3} ms rounded to whole ms for --sync"
            ));
        }
        let mut base_tracks: Vec<MuxTrack> = Vec::new();
        let mut order: Vec<(usize, u32)> = Vec::new();
        let mut titles: Vec<String> = Vec::new();
        let video = base
            .of_kind(TrackKind::Video)
            .next()
            .ok_or_else(|| anyhow!("the base has no video"))?;
        base_tracks.push(MuxTrack {
            id: video.id,
            kind: TrackKind::Video,
            lang: video.lang.clone(),
            name: video.name.clone(),
            default: true,
            forced: false,
            commentary: false,
            sync_ms: None,
        });
        order.push((0, video.id));
        titles.push(format!(
            "video #{}: {} {}",
            video.id,
            video.codec,
            video.pixel_dimensions.clone().unwrap_or_default()
        ));
        let dub_track = MuxTrack {
            id: 0,
            kind: TrackKind::Audio,
            lang: "ukr".into(),
            name: Some(dub_title(&dub_facts)),
            default: true,
            forced: false,
            commentary: false,
            sync_ms: Some(sync_ms.round() as i64),
        };
        titles.push(format!(
            "audio (fitted dub, Default): {}",
            dub_track.name.as_deref().unwrap_or("")
        ));
        let mut inputs = vec![MuxInput {
            path: rendered.output.clone(),
            tracks: vec![dub_track],
            chapters: false,
            attachments: Attachments::None,
            global_tags: false,
            track_tags_off: vec![],
            track_tags: vec![],
        }];
        order.push((1, 0));
        if let Some(c) = &rendered.compat {
            let f = facts_of(c)?;
            let name = dub_title(&f);
            titles.push(format!("audio (compatibility): {name}"));
            inputs.push(MuxInput {
                path: c.clone(),
                tracks: vec![MuxTrack {
                    id: 0,
                    kind: TrackKind::Audio,
                    lang: "ukr".into(),
                    name: Some(name),
                    default: false,
                    forced: false,
                    commentary: false,
                    sync_ms: Some(sync_ms.round() as i64),
                }],
                chapters: false,
                attachments: Attachments::None,
                global_tags: false,
                track_tags_off: vec![],
                track_tags: vec![],
            });
            order.push((2, 0));
        }
        // Kept base audio, in language order.
        let keep: Vec<String> = o
            .keep_audio
            .clone()
            .unwrap_or_else(|| ref_lang.clone().into_iter().collect());
        let mut kept: Vec<&MkvTrack> = base
            .of_kind(TrackKind::Audio)
            .filter(|t| {
                keep.iter().any(|k| mux::lang::same(k, &t.lang))
                    || (o.keep_base_ukr && mux::lang::same(&t.lang, "ukr"))
            })
            .collect();
        kept.sort_by_key(|t| lang_rank(&t.lang, original.as_deref()));
        for t in kept {
            let f = t.facts();
            let name = match t.name.as_deref().map(AudioTitle::parse) {
                Some(Ok(x)) if x.check_facts(&f).is_empty() => x.to_string(),
                _ => AudioTitle::new(&t.lang, &f).to_string(),
            };
            titles.push(format!("audio (base #{}): {name}", t.id));
            base_tracks.push(MuxTrack {
                id: t.id,
                kind: TrackKind::Audio,
                lang: t.lang.clone(),
                name: Some(name),
                default: false,
                forced: false,
                commentary: t.commentary,
                sync_ms: None,
            });
            order.push((0, t.id));
        }
        for t in base.of_kind(TrackKind::Audio) {
            if !base_tracks.iter().any(|b| b.id == t.id) {
                notes.push(format!(
                    "base audio #{} ({}, '{}') dropped",
                    t.id,
                    t.lang,
                    t.name.as_deref().unwrap_or("")
                ));
            }
        }
        // Subtitles: the base's, the dub file's (shifted along the EDL) and
        // extra already-shifted files, ordered together and re-flagged.
        struct SubCand {
            /// Final input index (0 = base).
            input: usize,
            id: u32,
            lang: String,
            name: Option<String>,
            forced: bool,
            commentary: bool,
            sync_ms: Option<i64>,
            what: String,
        }
        let mut cands: Vec<SubCand> = Vec::new();
        if o.base_subs {
            for t in base.of_kind(TrackKind::Subtitles) {
                cands.push(SubCand {
                    input: 0,
                    id: t.id,
                    lang: t.lang.clone(),
                    name: t.name.clone(),
                    forced: t.forced,
                    commentary: t.commentary,
                    sync_ms: None,
                    what: format!("base #{}", t.id),
                });
            }
        }
        let mut sub_preps = Vec::new();
        if o.dub_subs {
            let dubf = mux::identify(&self.tools, &s.dub.path)?;
            let tracks: Vec<&MkvTrack> = dubf.of_kind(TrackKind::Subtitles).collect();
            if tracks.is_empty() {
                notes.push("the dub file has no subtitle tracks".into());
            }
            let map = self.subtitle_map()?;
            let constant = map.constant_shift();
            // Delays already in the dub file are kept by mkvmerge (block
            // timestamps), so only the map's shift is added.
            let dub_input = if constant.is_some() && !tracks.is_empty() {
                let k = inputs.len() + 1;
                inputs.push(MuxInput {
                    path: s.dub.path.clone(),
                    tracks: vec![],
                    chapters: false,
                    attachments: Attachments::None,
                    global_tags: false,
                    track_tags_off: vec![],
                    track_tags: vec![],
                });
                Some(k)
            } else {
                None
            };
            for t in tracks {
                let forced = t.forced || looks_forced(t.name.as_deref());
                let (input, id, sync_ms) = match (constant, dub_input) {
                    (Some(c), Some(k)) => (k, t.id, Some((c * 1000.0).round() as i64)),
                    _ => {
                        let ext = sub_ext(&t.codec);
                        let dir = self.cache.path("subs", "x")?;
                        let dir = dir.parent().unwrap_or(Path::new(".")).to_owned();
                        let stem = format!("dub-t{}-h{}", t.id, self.project.head());
                        let prep = SubPrep {
                            removal: Default::default(),
                            dub_track: t.id,
                            extracted: dir.join(format!("{stem}.src.{ext}")),
                            shifted: dir.join(format!("{stem}.shifted.{ext}")),
                            map: None,
                        };
                        let k = inputs.len() + 1;
                        inputs.push(MuxInput {
                            path: prep.shifted.clone(),
                            tracks: vec![],
                            chapters: false,
                            attachments: Attachments::None,
                            global_tags: false,
                            track_tags_off: vec![],
                            track_tags: vec![],
                        });
                        sub_preps.push(prep);
                        (k, 0, None)
                    }
                };
                cands.push(SubCand {
                    input,
                    id,
                    lang: t.lang.clone(),
                    name: t.name.clone(),
                    forced,
                    commentary: t.commentary,
                    sync_ms,
                    what: format!("dub #{}", t.id),
                });
            }
            if let Some(c) = constant {
                notes.push(format!(
                    "dub subtitles: constant shift {:+.3} ms applied with --sync (lossless)",
                    c * 1000.0
                ));
            }
        }
        for f in &o.extra_subs {
            let k = inputs.len() + 1;
            inputs.push(MuxInput {
                path: absolute(&f.path)?,
                tracks: vec![],
                chapters: false,
                attachments: Attachments::None,
                global_tags: false,
                track_tags_off: vec![],
                track_tags: vec![],
            });
            cands.push(SubCand {
                input: k,
                id: 0,
                lang: f.lang.clone().unwrap_or_else(|| "ukr".into()),
                name: f.title.clone(),
                forced: f.forced || looks_forced(f.title.as_deref()),
                commentary: false,
                sync_ms: None,
                what: format!("file {}", f.path.display()),
            });
        }
        let rank = |c: &SubCand| {
            (
                lang_rank(&c.lang, original.as_deref()),
                kind_rank(c.name.as_deref(), c.forced, c.commentary).0,
            )
        };
        cands.sort_by_key(|c| rank(c));
        if cands
            .iter()
            .filter(|c| mux::lang::same(&c.lang, "ukr") && rank(c).1 == 0)
            .count()
            > 1
        {
            notes.push(
                "more than one Ukrainian Forced subtitle track (base and dub?): drop one with --no-base-subs"
                    .into(),
            );
        }
        let mut seen_ukr_forced = false;
        for c in cands {
            let (kr, is_forced_kind) = kind_rank(c.name.as_deref(), c.forced, c.commentary);
            let first_uf = mux::lang::same(&c.lang, "ukr") && kr == 0 && !seen_ukr_forced;
            if first_uf {
                seen_ukr_forced = true;
            }
            let name = match c.name.as_deref().map(SubTitle::parse) {
                Some(Ok(x)) => x.to_string(),
                _ => SubTitle::new(
                    &c.lang,
                    if is_forced_kind == 1 {
                        SubKind::Forced
                    } else {
                        SubKind::Full
                    },
                )
                .to_string(),
            };
            let forced = first_uf || (c.forced && is_forced_kind == 1);
            titles.push(format!(
                "subtitles ({}): {name}{}{}{}",
                c.what,
                if first_uf { " [Default]" } else { "" },
                if forced { " [Forced]" } else { "" },
                c.sync_ms
                    .map(|m| format!(" [--sync {m}]"))
                    .unwrap_or_default()
            ));
            let mt = MuxTrack {
                id: c.id,
                kind: TrackKind::Subtitles,
                lang: c.lang.clone(),
                name: Some(name),
                default: first_uf,
                forced,
                commentary: c.commentary,
                sync_ms: c.sync_ms,
            };
            if c.input == 0 {
                base_tracks.push(mt);
            } else {
                inputs[c.input - 1].tracks.push(mt);
            }
            order.push((c.input, c.id));
        }
        let fonts: Vec<u32> = base
            .attachments
            .iter()
            .filter(|a| a.is_font())
            .map(|a| a.id)
            .collect();
        for a in base.attachments.iter().filter(|a| !a.is_font()) {
            notes.push(format!("junk attachment '{}' dropped", a.file_name));
        }
        if base.chapters == 0 {
            notes.push("the base has no chapters".into());
        }
        let settings = &self.project.state().settings;
        let ids = mux::GlobalIds {
            imdb: settings.imdb.clone(),
            tmdb: settings.tmdb.clone(),
            tvdb: settings.tvdb.clone(),
        };
        let (global_tags, global_tags_xml) = if ids.is_empty() {
            (None, None)
        } else {
            let xml = ids.to_xml(release.is_series())?;
            let p = self.cache.path("tags", &format!("{file_name}.xml"))?;
            notes.push(
                "global tags from the project's IMDB/TMDB/TVDB ids (the base's tags are left out)"
                    .into(),
            );
            (Some(p), Some(xml))
        };
        let base_off: Vec<u32> = base_tracks.iter().map(|t| t.id).collect();
        inputs.insert(
            0,
            MuxInput {
                path: s.base.clone(),
                tracks: base_tracks,
                chapters: true,
                attachments: Attachments::Ids(fonts),
                // The base's own tags are left out: only the IDs.
                global_tags: false,
                track_tags_off: base_off,
                track_tags: vec![],
            },
        );
        let spec = MuxSpec {
            output: out_dir.join(&file_name),
            title: Some(mkv_title.clone()),
            inputs,
            order,
            global_tags,
            chapters: None,
            attach: vec![],
        };
        spec.validate()?;
        Ok(MuxPlan {
            spec,
            release,
            file_name,
            mkv_title,
            titles,
            notes,
            fitted_output_id: 1,
            original_lang: original,
            naming,
            sub_preps,
            global_tags_xml,
            layout_tracks: vec![],
            fitted_ids: vec![],
            findings: vec![],
            naming_missing: vec![],
            naming_suggested: vec![],
            naming_conflicts: vec![],
            audio_needed: false,
            audio_reason: String::new(),
            audio_value: None,
            extras: Default::default(),
            write_files: vec![],
        })
    }

    /// Runs the mux (approval given by the caller), validates the result and
    /// re-checks sync from the muxed file.
    pub fn mux_run(&self, plan: &MuxPlan, with_sync: bool) -> Result<MuxReport> {
        if !plan.layout_tracks.is_empty() {
            return self.layout_mux_run(plan, with_sync);
        }
        if let (Some(p), Some(x)) = (&plan.spec.global_tags, &plan.global_tags_xml) {
            std::fs::write(p, x).with_context(|| format!("writing {}", p.display()))?;
        }
        if !plan.sub_preps.is_empty() {
            let map = self.subtitle_map()?;
            let dub = &self.sources()?.dub.path;
            for p in &plan.sub_preps {
                self.tools
                    .command(tools::ToolId::Mkvextract)?
                    .path_arg(dub)
                    .arg("tracks")
                    .prefixed_path_arg(format!("{}:", p.dub_track), &p.extracted)
                    .run_checked()?;
                subs::shift_file(&p.extracted, &p.shifted, &map)?;
            }
        }
        let run = plan.spec.run(&self.tools)?;
        self.project
            .set_meta("naming", &serde_json::to_string(&plan.naming)?)?;
        let file = mux::identify(&self.tools, &plan.spec.output)?;
        let (file, after) = self.after_mux(&plan.spec.output, file, Some(&plan.release))?;
        let mut fitted = vec![plan.fitted_output_id];
        if self.rendered()?.compat.is_some() {
            fitted.push(plan.fitted_output_id + 1);
        }
        let ctx = RulesContext {
            original_lang: plan.original_lang.clone(),
            release: Some(plan.release.clone()),
            fitted_audio: fitted,
            is_remux: plan.release.kind.contains("Remux"),
        };
        let mut validation = mux::validate(&file, &ctx);
        validation.findings.extend(after.findings());
        let sync = if with_sync {
            Some(self.post_mux_sync(&file)?)
        } else {
            None
        };
        let rep = MuxReport {
            plan: plan.clone(),
            run,
            validation,
            sync,
            tracks: vec![],
            after_mux: after,
        };
        std::fs::write(
            sidecar(&plan.spec.output, "mux.json"),
            serde_json::to_vec_pretty(&rep)?,
        )?;
        Ok(rep)
    }

    /// Extracts the dub back out of the muxed file (with its container
    /// delay) and measures it against the base's reference track.
    pub fn post_mux_sync(&self, muxed: &MkvFile) -> Result<PostMuxSync> {
        let s = self.sources()?;
        let prober = self.prober();
        let r = load_track(
            &prober,
            &s.reference.path,
            &StreamSel::parse(&s.reference.stream),
            "ref",
            true,
        )?;
        let d = load_track(
            &prober,
            &muxed.path,
            &StreamSel::Lang("ukr".into()),
            "muxed",
            true,
        )?;
        let m = sync::analyze_tracks(&r, &d, &crate::drift::check_params(self.analysis()))?;
        let expected = self
            .analysis()
            .and_then(|a| a.residuals.first().map(|x| x.error_ms));
        let n = d.info.frame_samples.unwrap_or(1024).max(1024);
        // A frame-copy drift fit passes within its plan and fails above the
        // sync tolerance.
        let limits = crate::drift::frame_copy_plan(self.analysis()).map(|_| {
            crate::drift::check_limits(
                self.analysis(),
                n,
                d.info.rate,
                self.project.state().settings.sync_tolerance(),
            )
        });
        let (_, sum) = qc::final_sync_with(&m, n, d.info.rate, expected, limits);
        let delta = (r.info.container_delay_secs - d.info.container_delay_secs) * 1000.0;
        let offs: Vec<f64> = m
            .segments
            .iter()
            .map(|g| g.offset * 1000.0 + delta)
            .collect();
        let ref_lang = r
            .source
            .info
            .stream(r.info.stream_index)
            .and_then(|x| x.lang.clone());
        let muxed_ref_delay = ref_lang.and_then(|l| {
            muxed
                .of_kind(TrackKind::Audio)
                .find(|t| mux::lang::same(&t.lang, &l))
                .map(|t| t.delay_ns as f64 / 1e6)
        });
        let tol = sum.tolerance_ms;
        let median = sum.median_ms + delta;
        let max_abs = sum.max_abs_ms + delta.abs();
        let pass = !offs.is_empty()
            && offs.iter().all(|o| o.abs() <= tol)
            && expected
                .is_none_or(|e| (median - e).abs() <= if limits.is_some() { tol } else { 1.0 })
            && muxed_ref_delay
                .is_none_or(|x| (x - r.info.container_delay_secs * 1000.0).abs() < 0.5);
        let message = format!(
            "muxed dub (delay {:+.3} ms) vs base reference (delay {:+.3} ms): container-time offset median {median:+.3} ms over {} strong anchors, segments [{}] ms, tolerance {tol:.2} ms{}{}: {}",
            d.info.container_delay_secs * 1000.0,
            r.info.container_delay_secs * 1000.0,
            sum.strong_anchors,
            offs.iter()
                .map(|o| format!("{o:+.3}"))
                .collect::<Vec<_>>()
                .join(", "),
            expected
                .map(|e| format!(", EDL residual {e:+.3} ms"))
                .unwrap_or_default(),
            muxed_ref_delay
                .map(|x| format!(", muxed reference keeps {x:+.3} ms"))
                .unwrap_or_default(),
            if pass { "PASS" } else { "FAIL" }
        );
        Ok(PostMuxSync {
            reference_delay_ms: r.info.container_delay_secs * 1000.0,
            muxed_dub_delay_ms: d.info.container_delay_secs * 1000.0,
            muxed_reference_delay_ms: muxed_ref_delay,
            container_offsets_ms: offs,
            median_anchor_ms: median,
            max_abs_anchor_ms: max_abs,
            strong_anchors: sum.strong_anchors,
            expected_ms: expected,
            tolerance_ms: tol,
            pass,
            message,
        })
    }
}

use crate::pool::looks_forced;
use crate::subsync::sub_ext;

#[cfg(test)]
mod naming_tests {
    use super::*;

    fn base(file: &str, dims: &str, codec: &str) -> MkvFile {
        let j = json!({"container": {"type": "Matroska", "properties": {}},
            "tracks": [{"id": 0, "type": "video", "codec": codec,
                "properties": {"codec_id": "V_X", "pixel_dimensions": dims}}],
            "attachments": [], "chapters": [], "global_tags": []});
        mux::parse_identify(&j.to_string(), Path::new(file)).unwrap()
    }

    fn facts(format: &str, channels: &str) -> StreamFacts {
        StreamFacts {
            format: format.into(),
            channels: channels.into(),
            bitrate_kbps: Some(640),
        }
    }

    fn sug<'a>(d: &'a NamingDetail, f: &str) -> Option<&'a Suggested> {
        d.suggested.iter().find(|x| x.field == f)
    }

    /// A scene-order base, the stream for resolution / HDR / codec (the
    /// stream wins a conflict), the audio field only when needed, no tag
    /// from the base, the Settings tag as a suggestion.
    #[test]
    fn naming_from_scene_name_and_streams() {
        let b = base(
            "Show.S05E03.The.Pilot.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GRP.mkv",
            "3840x2160",
            "HEVC/H.265/MPEG-H",
        );
        let video = mux::mediainfo::VideoFacts {
            width: 3840,
            height: 2160,
            resolution: Some("2160p".into()),
            hdr: Some("DV HDR".into()),
            hdr_reason: "Dolby Vision profile 7 with an HDR10 base layer".into(),
            format: "HEVC".into(),
            ..Default::default()
        };
        let args = NamingArgs {
            year: Some(2005),
            ..Default::default()
        };
        let d = naming_detail(
            &args,
            &b,
            &facts("AC-3", "5.1"),
            &NamingInputs {
                video: Some(&video),
                default_tag: None,
            },
        );
        assert!(d.missing.is_empty(), "{:?}", d.missing);
        assert!(d.scene_order);
        assert_eq!(
            d.release.release(),
            "Show S05E03 2005 BDRemux 2160p DV HDR HEVC"
        );
        assert_eq!(d.episode_name.as_deref(), Some("The Pilot"));
        let c = &d.conflicts[0];
        assert_eq!(
            (
                c.field.as_str(),
                c.from_name.as_str(),
                c.from_stream.as_str()
            ),
            ("resolution", "1080p", "2160p")
        );
        assert!(
            sug(&d, "kind")
                .unwrap()
                .reason
                .contains("'1080p BluRay REMUX' → BDRemux")
        );
        assert!(sug(&d, "hdr").unwrap().reason.contains("profile 7"));
        assert!(sug(&d, "vcodec").unwrap().reason.contains("video stream"));
        assert!(!d.audio_needed);
        assert!(d.audio_reason.contains("DD 5.1"), "{}", d.audio_reason);
        assert_eq!(d.release.tag, None);
        assert!(sug(&d, "tag").is_none());

        // Atmos on the best Ukrainian track: the audio field is needed.
        let d = naming_detail(
            &args,
            &b,
            &facts("E-AC-3 JOC", "5.1"),
            &NamingInputs {
                video: Some(&video),
                default_tag: Some("UA"),
            },
        );
        assert!(d.audio_needed);
        assert_eq!(
            d.release.release(),
            "Show S05E03 2005 BDRemux 2160p DV HDR HEVC DD+ 5.1 Atmos-UA"
        );
        assert!(sug(&d, "tag").unwrap().reason.contains("Settings"));

        // Explicit empties beat suggestions; the film form drops the season.
        let args = NamingArgs {
            year: Some(2005),
            hdr: Some(String::new()),
            vcodec: Some(String::new()),
            episode_form: Some("film".into()),
            tag: Some(String::new()),
            ..Default::default()
        };
        let d = naming_detail(
            &args,
            &b,
            &facts("AC-3", "5.1"),
            &NamingInputs {
                video: Some(&video),
                default_tag: Some("UA"),
            },
        );
        assert_eq!(d.release.release(), "Show 2005 BDRemux 2160p");
    }

    /// Without MediaInfo: mkvmerge's frame size and codec; a disc image
    /// gets its SOURCE by resolution and the audio field always.
    #[test]
    fn naming_without_mediainfo_and_disc_images() {
        let b = base("Movie.mkv", "1920x1080", "AVC/H.264/MPEG-4p10");
        let args = NamingArgs {
            title: Some("Movie".into()),
            year: Some(2010),
            kind: Some("Disc image".into()),
            region: Some("USA".into()),
            ..Default::default()
        };
        let d = naming_detail(&args, &b, &facts("AC-3", "5.1"), &NamingInputs::default());
        assert_eq!(
            d.release.release(),
            "Movie 2010 USA Blu-ray 1080p AVC DD 5.1"
        );
        assert!(mux::name::check(&d.release.release()).is_empty());
        let args = NamingArgs {
            kind: Some("BDRip".into()),
            ..args
        };
        let d = naming_detail(&args, &b, &facts("AC-3", "5.1"), &NamingInputs::default());
        assert_eq!(d.release.release(), "Movie 2010 USA BDRip 1080p x264");
        // No title from a bare file name.
        let d = naming_detail(
            &NamingArgs::default(),
            &b,
            &facts("AAC", "2.0"),
            &NamingInputs::default(),
        );
        assert!(d.missing.contains(&"title") && d.missing.contains(&"kind"));
    }
}
