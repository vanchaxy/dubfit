//! The provenance log of a render.
//!
//! Every render writes `<out>.provenance.json`: the machine-readable
//! processing chain (source → decoder → speed a→b fps / tempo, with the
//! reason → edits such as ads removed or intro from the original →
//! encoder and settings, with the measured and used dialnorm), plus a
//! suggested Ukrainian line in the uploaders' style, e.g.
//!
//! `Megogo(декодовано за допомогою ffmpeg, змінено частоту кадрів 25 -> 23.976 за допомогою sox speed, усунено рекламу, та закодовано за допомогою DEE)`
//!
//! The release tool consumes it; this app does not write descriptions.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use edl::{EdlItem, Mode, ReviewKind};
use serde::{Deserialize, Serialize};

use crate::pipeline::{RenderRecord, Session, sidecar};
use crate::release::RetimeRender;

pub const PROVENANCE_VERSION: u32 = 1;

/// A Dub item's speed: (num, den, tempo part).
type SpeedPart = (i64, i64, Option<(i64, i64)>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvSource {
    pub file: PathBuf,
    /// Service / studio label (layout `source_label`, else guessed from
    /// the file name).
    pub label: String,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_kbps: Option<u32>,
    pub dialnorm_db: Option<i8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvStep {
    /// `frame_copy`, `decode`, `tempo`, `speed`, `resample_rate`,
    /// `remove_ads`, `mute_promo`, `fill_from_original`, `cut`,
    /// `clip_guard`, `encode`, `encode_patches`.
    pub kind: String,
    pub tool: Option<String>,
    pub detail: String,
    /// Why (e.g. the measured pitch offset for a tempo change).
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProvEdits {
    /// Dub-only spans cut (all of them), with seconds.
    pub cuts: usize,
    pub cut_secs: f64,
    /// Of those, classified as ads / promos (not `none`).
    pub ads_removed: usize,
    pub ads_removed_secs: f64,
    /// Spoken promos over matched content replaced by the original bed.
    pub promos_muted: usize,
    pub promos_muted_secs: f64,
    /// Fills from the original (reference) audio.
    pub fills: usize,
    pub fill_secs: f64,
    /// A fill at the very start (intro from the original).
    pub intro_from_original: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvEncoder {
    pub tool: String,
    pub settings: String,
    /// A plumbing stand-in (ffmpeg's Dolby encoder while DEE is missing):
    /// never for releases.
    pub stand_in: bool,
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvDialnorm {
    pub source: Option<i8>,
    /// What DEE measured (`-la`), or our BS.1770 measurement of the encoder
    /// input when DEE is not used.
    pub measured: Option<f64>,
    /// What the output carries.
    pub used: Option<i8>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub version: u32,
    pub track: String,
    pub output: PathBuf,
    /// `same_fps`, `retime` or `variable`.
    pub kind: String,
    pub source: ProvSource,
    pub chain: Vec<ProvStep>,
    pub edits: ProvEdits,
    pub encoder: Option<ProvEncoder>,
    pub dialnorm: Option<ProvDialnorm>,
    pub reencoded_secs: f64,
    pub reencoded_percent: f64,
    /// The suggested line for the release description (Ukrainian).
    pub line_uk: String,
    pub notes: Vec<String>,
}

/// Known services and studios, by a file-name / title substring.
const LABELS: &[(&str, &str)] = &[
    ("megogo", "Megogo"),
    ("uaflix", "Uaflix"),
    ("hdrezka", "HDRezka"),
    ("rezka", "HDRezka"),
    ("uakino", "UAKino"),
    ("kyivstar", "KyivstarTV"),
    ("sweet.tv", "Sweet.tv"),
    ("sweettv", "Sweet.tv"),
    ("netflix", "Netflix"),
    ("1+1", "1+1"),
    ("ictv", "ICTV"),
    ("stb", "СТБ"),
    ("novy", "Новий канал"),
];

/// The service / studio label of a dub file.
pub fn guess_label(path: &Path, title: Option<&str>) -> String {
    let hay = format!(
        "{} {}",
        path.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default(),
        title.unwrap_or("").to_lowercase()
    );
    for (k, v) in LABELS {
        if hay.contains(k) {
            return (*v).to_string();
        }
    }
    path.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "?".into())
}

/// `num/den` (ref/dub) as an fps change, e.g. 25025/24000 → "25 -> 23.976".
pub fn fps_change(num: i64, den: i64) -> Option<String> {
    Some(
        match (num, den) {
            (25025, 24000) => "25 -> 23.976",
            (24000, 25025) => "23.976 -> 25",
            (25, 24) => "25 -> 24",
            (24, 25) => "24 -> 25",
            (1001, 1000) => "24 -> 23.976",
            (1000, 1001) => "23.976 -> 24",
            _ => return None,
        }
        .to_string(),
    )
}

/// A per-segment ratio as the uploaders write it (`1/0.95`, `1.05`, …).
fn ratio_label(num: i64, den: i64) -> String {
    let v = num as f64 / den as f64;
    for (n, d, l) in [
        (20, 19, "1/0.95"),
        (20, 21, "1/1.05"),
        (19, 20, "0.95"),
        (21, 20, "1.05"),
    ] {
        if num * d == den * n {
            return l.into();
        }
    }
    fps_change(num, den).unwrap_or_else(|| format!("×{v:.5}"))
}

fn join_uk(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        n => format!("{}, та {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

fn encoder_uk(e: &ProvEncoder) -> String {
    if e.stand_in {
        format!(
            "закодовано за допомогою ffmpeg ({}; тимчасова заміна DEE, не для релізу)",
            e.settings
        )
    } else if e.tool == "deew" || e.tool == "dee" {
        "закодовано за допомогою DEE".into()
    } else if e.tool == "qaac" {
        format!("закодовано за допомогою qaac ({})", e.settings)
    } else if e.tool == "eac3to" {
        format!("закодовано за допомогою eac3to ({})", e.settings)
    } else {
        format!("закодовано за допомогою {} ({})", e.tool, e.settings)
    }
}

/// The speed change of a small drift in Ukrainian: `0,959 -> 0,959040959
/// (заокруглена конвертація)`, else `×0.99996`.
pub fn drift_uk(p: &edl::DriftPlans) -> String {
    match &p.cause {
        Some(c) => format!(
            "{} -> {} (заокруглена конвертація)",
            c.rounded.replace('.', ","),
            c.exact.replace('.', ",")
        ),
        None => format!("×{:.5}", p.ratio),
    }
}

/// `1 кадр`, `2 кадри`, `5 кадрів`.
fn frames_uk(n: usize) -> String {
    let w = match (n % 10, n % 100) {
        (1, x) if x != 11 => "кадр",
        (2..=4, x) if !(12..=14).contains(&x) => "кадри",
        _ => "кадрів",
    };
    format!("{n} {w}")
}

/// The chain step of a frame-copy drift fit.
pub fn frame_fix_step(p: &edl::DriftPlans) -> ProvStep {
    let fc = &p.frame_copy;
    let what = if fc.corrections == 0 {
        "кожну частину відцентровано".to_string()
    } else {
        format!(
            "{} {} в тиші",
            frames_uk(fc.corrections),
            if fc.drop {
                "вилучено"
            } else {
                "вставлено"
            }
        )
    };
    ProvStep {
        kind: "frame_fix".into(),
        tool: None,
        detail: format!(
            "швидкість виправлено цілими кадрами {}: {what}",
            drift_uk(p)
        ),
        reason: Some(match &p.cause {
            Some(c) => format!("{}; worst sync {:.1} ms", c.text, fc.worst_ms),
            None => format!("drift {:+.1} ppm; worst sync {:.1} ms", p.ppm, fc.worst_ms),
        }),
    }
}

/// The Ukrainian line from the chain.
pub fn line_uk(p: &Provenance) -> String {
    let mut items: Vec<String> = Vec::new();
    for s in &p.chain {
        match s.kind.as_str() {
            "decode" => items.push(format!(
                "декодовано за допомогою {}",
                s.tool.as_deref().unwrap_or("ffmpeg")
            )),
            "speed" | "tempo" | "resample_rate" | "clip_guard" | "frame_fix" => {
                items.push(s.detail.clone())
            }
            _ => {}
        }
    }
    if p.edits.ads_removed > 0 || p.edits.promos_muted > 0 {
        items.push("усунено рекламу".into());
    }
    if p.edits.fills > 0 {
        items.push("вставлено фрагмент з оригіналу".into());
    }
    match (&p.encoder, p.kind.as_str()) {
        (Some(e), "same_fps") if p.reencoded_secs > 0.0 => items.push(format!(
            "без перекодування основної доріжки (вставки {:.2} с закодовано {})",
            p.reencoded_secs,
            if e.stand_in {
                "ffmpeg, тимчасова заміна DEE, не для релізу".to_string()
            } else if e.tool == "deew" || e.tool == "dee" {
                "DEE".to_string()
            } else {
                format!("{} {}", e.tool, e.settings)
            }
        )),
        (_, "same_fps") => items.push("без перекодування".into()),
        (Some(e), _) => items.push(encoder_uk(e)),
        (None, _) => {}
    }
    if p.kind == "same_fps" && p.edits.cuts > 0 && items.len() == 1 && p.edits.ads_removed == 0 {
        // A plain frame-cut fit: say what changed.
        items.insert(0, "синхронізовано вирізанням цілих кадрів".into());
    }
    format!("{}({})", p.source.label, join_uk(&items))
}

fn codec_name(c: &probe::AudioCodec) -> String {
    match c {
        probe::AudioCodec::Ac3 => "AC-3".into(),
        probe::AudioCodec::Eac3 { joc: true } => "E-AC-3 JOC".into(),
        probe::AudioCodec::Eac3 { .. } => "E-AC-3".into(),
        probe::AudioCodec::Dts { hd: Some(h) } => h.clone(),
        probe::AudioCodec::Dts { hd: None } => "DTS".into(),
        probe::AudioCodec::Aac { .. } => "AAC".into(),
        probe::AudioCodec::TrueHd => "TrueHD".into(),
        probe::AudioCodec::Flac => "FLAC".into(),
        probe::AudioCodec::Pcm => "PCM".into(),
        probe::AudioCodec::Opus => "Opus".into(),
        probe::AudioCodec::Other { name } => name.clone(),
    }
}

impl Session {
    fn prov_source(&self) -> Result<ProvSource> {
        let (src, st) = self.dub_source()?;
        let a = st.audio.clone();
        let fit = self.fit_id()?;
        let label = self
            .project
            .state()
            .output_track(&fit)
            .and_then(|t| t.source_label.clone().or_else(|| t.studio.clone()))
            .unwrap_or_else(|| guess_label(&src.path, st.title.as_deref()));
        Ok(ProvSource {
            file: src.path.clone(),
            label,
            codec: a
                .as_ref()
                .map_or(st.codec.clone(), |a| codec_name(&a.codec)),
            sample_rate: a.as_ref().map_or(0, |a| a.sample_rate),
            channels: a.as_ref().map_or(0, |a| a.channels),
            bitrate_kbps: a
                .as_ref()
                .and_then(|a| a.bitrate)
                .map(|b| (b / 1000) as u32),
            dialnorm_db: a.as_ref().and_then(|a| a.dialnorm),
        })
    }

    /// Edits in the selected fit's EDL and its review/ads state.
    fn prov_edits(&self) -> Result<ProvEdits> {
        let edl = self.edl()?;
        let fit = self.fit()?;
        let r = edl.rate as f64;
        let mut e = ProvEdits::default();
        for it in edl.items.iter() {
            match it {
                EdlItem::Fill { out_start, len, .. } => {
                    e.fills += 1;
                    e.fill_secs += *len as f64 / r;
                    if *out_start == 0 {
                        e.intro_from_original = true;
                    }
                }
                EdlItem::Mute { len, .. } => {
                    e.promos_muted += 1;
                    e.promos_muted_secs += *len as f64 / r;
                }
                _ => {}
            }
        }
        if let Ok(m) = self.matchmap() {
            for g in m.gaps.iter().filter(|g| g.dub_len() >= 0.05) {
                e.cuts += 1;
                e.cut_secs += g.dub_len();
            }
        }
        if let Some(a) = &fit.ads {
            for c in &a.candidates {
                if c.action == "cut" && c.category != "none" {
                    e.ads_removed += 1;
                    e.ads_removed_secs += c.dub_end - c.dub_start;
                }
            }
        }
        // A user-confirmed mute counts even without a category.
        let _ = fit
            .review
            .iter()
            .filter(|r| r.kind == ReviewKind::Ad)
            .count();
        Ok(e)
    }

    /// Builds the provenance of the selected fit's last render.
    pub fn provenance(&self) -> Result<Provenance> {
        let fit = self.fit_id()?;
        let out = self.rendered_for(&fit)?;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sidecar(&out.output, "render.json"))?)?;
        let source = self.prov_source()?;
        let edits = self.prov_edits()?;
        let edl = self.edl()?.clone();
        let mut chain = Vec::new();
        let mut notes = Vec::new();
        let (kind, encoder, dialnorm, reenc_secs, reenc_pct);
        if v["kind"].as_str() == Some("retime") {
            let rr: RetimeRender = serde_json::from_value(v)?;
            let rec = &rr.record;
            let variable = matches!(edl.mode, Mode::Variable);
            kind = if variable { "variable" } else { "retime" }.to_string();
            let dec = rec
                .plan
                .decode
                .split_whitespace()
                .next()
                .unwrap_or("ffmpeg");
            chain.push(ProvStep {
                kind: "decode".into(),
                tool: Some(dec.to_string()),
                detail: rec.plan.decode.clone(),
                reason: None,
            });
            // Speed / tempo per item.
            let mut speeds: Vec<SpeedPart> = Vec::new();
            for it in edl.items.iter() {
                if let EdlItem::Dub {
                    speed: Some(sp), ..
                } = it
                    && !speeds
                        .iter()
                        .any(|x| (x.0, x.1, x.2) == (sp.num, sp.den, sp.tempo))
                {
                    speeds.push((sp.num, sp.den, sp.tempo));
                }
            }
            if let Mode::Retime { num, den } = edl.mode {
                speeds.push((num, den, None));
            }
            let pitch_note = |num: i64, den: i64| -> Option<String> {
                let ratio = format!("({num}/{den})");
                rec.pitch_items
                    .iter()
                    .find(|p| p.tempo.is_some() && p.speed.as_deref().is_some_and(|s| s.contains(&ratio)))
                    .map(|p| {
                        format!(
                            "pitch preserved in the source (bed vs reference {:+.1} cents after the fix): a pitch-corrected / time-stretched master",
                            p.result.offset_semitones * 100.0
                        )
                    })
            };
            let tempo: Vec<&SpeedPart> = speeds.iter().filter(|s| s.2.is_some()).collect();
            let resampled: Vec<&SpeedPart> = speeds
                .iter()
                .filter(|s| s.2.is_none() && s.0 != s.1)
                .collect();
            let describe = |v: &[&SpeedPart]| -> String {
                if variable {
                    let mut l: Vec<String> = v.iter().map(|s| ratio_label(s.0, s.1)).collect();
                    l.dedup();
                    format!("змінну швидкість ({})", l.join(", "))
                } else {
                    v.first()
                        .and_then(|s| fps_change(s.0, s.1))
                        .unwrap_or_else(|| ratio_label(v[0].0, v[0].1))
                }
            };
            if !tempo.is_empty() {
                let d = describe(&tempo);
                chain.push(ProvStep {
                    kind: "tempo".into(),
                    tool: Some("sox tempo".into()),
                    detail: if variable {
                        format!("виправлено {d} за допомогою sox tempo")
                    } else {
                        format!("змінено темп {d} за допомогою sox tempo")
                    },
                    reason: pitch_note(tempo[0].0, tempo[0].1).or(Some(
                        "the dub's pitch matches the reference: a pitch-preserving (tempo) change is undone with sox tempo"
                            .into(),
                    )),
                });
            }
            if !resampled.is_empty() {
                let d = describe(&resampled);
                chain.push(ProvStep {
                    kind: "speed".into(),
                    tool: Some("libsoxr (sox speed)".into()),
                    detail: if variable {
                        format!("виправлено {d} за допомогою sox speed")
                    } else {
                        format!("змінено частоту кадрів {d} за допомогою sox speed")
                    },
                    reason: Some(format!(
                        "exact ratio {}, VHQ steep, 64-bit (libsoxr, the SoX resampler)",
                        resampled
                            .iter()
                            .map(|s| format!("{}/{}", s.0, s.1))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                });
            }
            if source.sample_rate != 0 && source.sample_rate != rec.plan.rate {
                chain.push(ProvStep {
                    kind: "resample_rate".into(),
                    tool: Some("libsoxr".into()),
                    detail: format!("апсемплено до {}kHz", rec.plan.rate / 1000),
                    reason: Some(format!(
                        "a full re-encode outputs {} Hz (source {} Hz)",
                        rec.plan.rate, source.sample_rate
                    )),
                });
            }
            if rec.guard.gain_db.abs() > 1e-6 {
                chain.push(ProvStep {
                    kind: "clip_guard".into(),
                    tool: None,
                    detail: format!(
                        "знижено рівень на {:.1} дБ (запобігання кліпінгу)",
                        -rec.guard.gain_db
                    ),
                    reason: Some(format!(
                        "true peak {:+.2} dBTP > −0.3 dBTP",
                        rec.guard.true_peak_dbtp
                    )),
                });
            }
            let main = rec.main();
            let stand_in = main.encoder.contains("stand-in") || main.encoder.contains("standin");
            let tool = if stand_in {
                "ffmpeg".to_string()
            } else {
                main.encoder
                    .split([' ', '(', '|'])
                    .next()
                    .unwrap_or("?")
                    .to_string()
            };
            let settings = format!(
                "{} {} {}{}",
                main.target.codec.title_format(),
                fps::codec::channel_label(main.target.channels),
                main.target
                    .bitrate_kbps
                    .map_or("lossless".into(), |b| format!("{b} kbps")),
                tvbr_of(&main.command).map_or(String::new(), |q| format!(", TVBR {q}"))
            );
            encoder = Some(ProvEncoder {
                tool,
                settings,
                stand_in,
                command: Some(main.command.clone()),
            });
            dialnorm = rec.guard.dialnorm_before.map(|d| ProvDialnorm {
                source: source.dialnorm_db.or(Some(d)),
                measured: measured_dialnorm(&main.output_tail),
                used: rec.guard.dialnorm_after,
                note: if measured_dialnorm(&main.output_tail).is_none() {
                    "used = source dialnorm (adjusted by the clip guard), written by deew -dn (DEE skip:dialnorm: no measurement, no gain)".into()
                } else {
                    "used = source dialnorm (adjusted by the clip guard), DEE's measured value shown".into()
                },
            });
            reenc_secs = rec.plan.out_secs;
            reenc_pct = 100.0;
        } else {
            let rec: RenderRecord = serde_json::from_value(v)?;
            kind = "same_fps".into();
            chain.push(ProvStep {
                kind: "frame_copy".into(),
                tool: None,
                detail: format!(
                    "{} copied frames, {} silence frames (whole-frame edits in the bitstream)",
                    rec.plan.budget.copied_frames, rec.plan.budget.silence_frames
                ),
                reason: None,
            });
            if let Some(p) = crate::drift::frame_copy_plan(self.analysis()) {
                chain.push(frame_fix_step(p));
            }
            let stand_in = rec.encoder.contains("stand-in") || rec.encoder.starts_with("fake");
            encoder = (rec.plan.budget.reencoded_frames > 0).then(|| ProvEncoder {
                tool: rec
                    .encoder
                    .split([' ', '(', '|'])
                    .next()
                    .unwrap_or("?")
                    .to_string(),
                settings: format!(
                    "{} {} kbps",
                    if rec.params.vbr { "CVBR" } else { "CBR" },
                    rec.params.bitrate_kbps,
                ),
                stand_in,
                command: rec.patches.first().map(|p| p.command.clone()),
            });
            if let Some(e) = &encoder {
                chain.push(ProvStep {
                    kind: "encode_patches".into(),
                    tool: Some(e.tool.clone()),
                    detail: format!(
                        "{} patch(es) / bridge(s), {:.3} s",
                        rec.plan.budget.patches, rec.plan.budget.reencoded_secs
                    ),
                    reason: Some("fills, mutes and bridges only".into()),
                });
            }
            dialnorm = source.dialnorm_db.map(|d| ProvDialnorm {
                source: Some(d),
                measured: None,
                used: Some(d),
                note: "frame copy: the source dialnorm is kept".into(),
            });
            reenc_secs = rec.plan.budget.reencoded_secs;
            reenc_pct = rec.plan.budget.percent;
        }
        // A small drift fixed by the full retime: name the cause.
        if let Some(p) = self
            .analysis()
            .and_then(|a| a.drift.as_deref())
            .filter(|p| !p.is_frame_copy())
            && let Some(st) = chain.iter_mut().find(|c| c.kind == "speed")
        {
            st.detail = format!(
                "швидкість виправлено {} за допомогою sox speed",
                drift_uk(p)
            );
            if let Some(c) = &p.cause {
                st.reason = Some(format!(
                    "{}; {}",
                    c.text,
                    st.reason.clone().unwrap_or_default()
                ));
            }
        }
        if edits.ads_removed > 0 {
            chain.push(ProvStep {
                kind: "remove_ads".into(),
                tool: None,
                detail: format!(
                    "{} ad/promo span(s), {:.1} s, cut (no counterpart in the base)",
                    edits.ads_removed, edits.ads_removed_secs
                ),
                reason: Some("utp pages/4 §3.3".into()),
            });
        }
        if edits.promos_muted > 0 {
            chain.push(ProvStep {
                kind: "mute_promo".into(),
                tool: None,
                detail: format!(
                    "{} spoken promo(s), {:.1} s, replaced by the level-matched original bed",
                    edits.promos_muted, edits.promos_muted_secs
                ),
                reason: Some("utp pages/4 §3.3".into()),
            });
        }
        if edits.fills > 0 {
            chain.push(ProvStep {
                kind: "fill_from_original".into(),
                tool: None,
                detail: format!(
                    "{} fill(s) from the original, {:.2} s{}",
                    edits.fills,
                    edits.fill_secs,
                    if edits.intro_from_original {
                        " (incl. the start)"
                    } else {
                        ""
                    }
                ),
                reason: Some("the dub lacks this part of the base video".into()),
            });
        }
        if let Some(e) = &encoder {
            if kind != "same_fps" {
                chain.push(ProvStep {
                    kind: "encode".into(),
                    tool: Some(e.tool.clone()),
                    detail: e.settings.clone(),
                    reason: None,
                });
            }
            if e.stand_in {
                notes.push(
                    "the encoder is a stand-in (DEE not installed): this output is for plumbing tests, not a release"
                        .into(),
                );
            }
        }
        let mut p = Provenance {
            version: PROVENANCE_VERSION,
            track: fit,
            output: out.output.clone(),
            kind,
            source,
            chain,
            edits,
            encoder,
            dialnorm,
            reencoded_secs: reenc_secs,
            reencoded_percent: reenc_pct,
            line_uk: String::new(),
            notes,
        };
        p.line_uk = line_uk(&p);
        Ok(p)
    }

    /// Writes `<out>.provenance.json` for the selected fit's last render.
    pub fn write_provenance(&self) -> Result<Provenance> {
        let p = self.provenance()?;
        std::fs::write(
            sidecar(&p.output, "provenance.json"),
            serde_json::to_vec_pretty(&p)?,
        )?;
        Ok(p)
    }

    /// The stored provenance (or a fresh one when missing).
    pub fn provenance_get(&self) -> Result<Provenance> {
        let fit = self.fit_id()?;
        let out = self.rendered_for(&fit)?;
        let path = sidecar(&out.output, "provenance.json");
        match std::fs::read(&path) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(_) => self.write_provenance(),
        }
        .map_err(|e: anyhow::Error| anyhow!("provenance of {fit}: {e:#}"))
    }
}

/// `--tvbr N` in a qaac command line.
fn tvbr_of(cmd: &str) -> Option<u32> {
    let mut it = cmd.split_whitespace();
    while let Some(a) = it.next() {
        if a == "--tvbr" || a == "-V" {
            return it.next()?.parse().ok();
        }
    }
    None
}

/// DEE's measured dialnorm in its `-la` log ("Measured dialnorm: -24").
fn measured_dialnorm(log: &str) -> Option<f64> {
    log.lines().find_map(|l| {
        let low = l.to_lowercase();
        let i = low.find("dialnorm")?;
        if !low.contains("measur") {
            return None;
        }
        low[i..]
            .split(|c: char| !(c.is_ascii_digit() || c == '-' || c == '.'))
            .find_map(|t| t.parse::<f64>().ok().filter(|v| *v < 0.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(kind: &str) -> Provenance {
        Provenance {
            version: 1,
            track: "1:0".into(),
            output: "/x.ac3".into(),
            kind: kind.into(),
            source: ProvSource {
                file: "/m/Megogo.ac3".into(),
                label: "Megogo".into(),
                codec: "AC-3".into(),
                sample_rate: 48000,
                channels: 6,
                bitrate_kbps: Some(384),
                dialnorm_db: Some(-27),
            },
            chain: vec![],
            edits: ProvEdits::default(),
            encoder: None,
            dialnorm: None,
            reencoded_secs: 0.0,
            reencoded_percent: 0.0,
            line_uk: String::new(),
            notes: vec![],
        }
    }

    fn drift(picked: edl::DriftChoice, r: f64, corrections: usize) -> edl::DriftPlans {
        let mut p = edl::DriftPlans {
            ratio: r,
            ppm: (r - 1.0) * 1e6,
            drift_ms: 108.0,
            runtime_secs: 2530.0,
            cause: edl::drift::rounded_cause(r),
            limit_ms: 20.0,
            choice: picked,
            picked,
            reason: String::new(),
            frame_copy: edl::FrameCopyPlan {
                worst_ms: 19.0,
                reach_ms: 20.0,
                meets_limit: true,
                corrections,
                drop: r < 1.0,
                frame_ms: 32.0,
                reencoded_secs: Some(9.0),
                percent: Some(0.36),
                parts: vec![],
            },
            retime: edl::drift::RetimePlan {
                num: 1,
                den: 1,
                worst_ms: 0.0,
                reencoded_secs: 2530.0,
                percent: 100.0,
            },
        };
        p.decide();
        p
    }

    #[test]
    fn small_drift_lines_name_the_cause() {
        let d = drift(edl::DriftChoice::FrameCopy, 0.999957343, 1);
        let mut x = p("same_fps");
        x.source.label = "HBO".into();
        x.chain = vec![frame_fix_step(&d)];
        x.edits.fills = 5;
        x.reencoded_secs = 9.0;
        x.encoder = Some(ProvEncoder {
            tool: "deew".into(),
            settings: "".into(),
            stand_in: false,
            command: None,
        });
        assert_eq!(
            line_uk(&x),
            "HBO(швидкість виправлено цілими кадрами 0,959 -> 0,959040959 (заокруглена конвертація): 1 кадр вилучено в тиші, вставлено фрагмент з оригіналу, та без перекодування основної доріжки (вставки 9.00 с закодовано DEE))"
        );
        assert!(
            x.chain[0]
                .reason
                .as_deref()
                .unwrap()
                .starts_with("speed corrected 0.959 → 0.959040959 (rounded conversion)")
        );
        assert_eq!(
            frame_fix_step(&drift(edl::DriftChoice::FrameCopy, 1.0 / 0.999957343, 3)).detail,
            "швидкість виправлено цілими кадрами 0,959 -> 0,959040959 (заокруглена конвертація): 3 кадри вставлено в тиші"
        );
        let r = drift(edl::DriftChoice::Retime, 0.99996, 0);
        assert_eq!(drift_uk(&r), "×0.99996");
    }

    #[test]
    fn uploaders_style_line() {
        let mut x = p("retime");
        x.chain = vec![
            ProvStep {
                kind: "decode".into(),
                tool: Some("ffmpeg".into()),
                detail: String::new(),
                reason: None,
            },
            ProvStep {
                kind: "speed".into(),
                tool: None,
                detail: "змінено частоту кадрів 25 -> 23.976 за допомогою sox speed".into(),
                reason: None,
            },
        ];
        x.edits.ads_removed = 1;
        x.encoder = Some(ProvEncoder {
            tool: "deew".into(),
            settings: "AC-3 5.1 384 kbps".into(),
            stand_in: false,
            command: None,
        });
        assert_eq!(
            line_uk(&x),
            "Megogo(декодовано за допомогою ffmpeg, змінено частоту кадрів 25 -> 23.976 за допомогою sox speed, усунено рекламу, та закодовано за допомогою DEE)"
        );
        let mut c = p("same_fps");
        c.source.label = "StudioA".into();
        c.edits.cuts = 1;
        assert_eq!(
            line_uk(&c),
            "StudioA(синхронізовано вирізанням цілих кадрів, та без перекодування)"
        );
        assert_eq!(fps_change(25025, 24000).as_deref(), Some("25 -> 23.976"));
        assert_eq!(ratio_label(20, 19), "1/0.95");
        assert_eq!(tvbr_of("qaac64 --adts --tvbr 91 -o x"), Some(91));
        assert_eq!(measured_dialnorm("Measured dialnorm: -24 dB"), Some(-24.0));
        assert_eq!(
            guess_label(Path::new("/d/Example Film/uaflix.mp4"), None),
            "Uaflix"
        );
    }
}
