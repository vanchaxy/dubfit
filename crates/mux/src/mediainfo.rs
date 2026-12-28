//! MediaInfo on a file: its JSON (`--Output=JSON`) parsed into what the
//! Mux step shows and checks, its text view (what a utp release
//! description's MediaInfo field takes), the video facts the naming form
//! suggests from (resolution and scan, HDR format, codec and encoder),
//! and the cross-check of each track title and the release name against
//! what MediaInfo reads in the file.
//!
//! MediaInfo is the only reader here that tells E-AC-3 JOC from E-AC-3,
//! HE-AAC from AAC and DTS:X from DTS-HD MA (mkvmerge reports the codec
//! family only).

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tools::{ToolId, Tools};

use crate::error::MuxError;
use crate::lang;
use crate::mkv::{MkvFile, TrackKind};
use crate::name::{self, ReleaseName};
use crate::rules::{Finding, Severity};
use crate::title::{AudioTitle, SubTitle, channels_label_from_count};

/// The rule reference of MediaInfo cross-check findings.
pub const RULE: &str = "MediaInfo";

/// One track as MediaInfo reads it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MiTrack {
    /// `Video`, `Audio`, `Text`, `Menu`, …
    pub kind: String,
    /// The stream order (0-based; mkvmerge's track id in a Matroska file).
    pub stream_order: Option<u32>,
    /// MediaInfo's `ID` (the Matroska track number, 1-based).
    pub id: Option<String>,
    pub format: String,
    pub commercial: Option<String>,
    pub features: Option<String>,
    pub profile: Option<String>,
    pub codec_id: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub channels: Option<u16>,
    pub bitrate_bps: Option<u64>,
    pub sampling_rate: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub scan_type: Option<String>,
    pub frame_rate: Option<String>,
    pub bit_depth: Option<u32>,
    pub hdr_format: Option<String>,
    pub hdr_compat: Option<String>,
    pub hdr_profile: Option<String>,
    pub transfer: Option<String>,
    pub mastering_display: bool,
    pub encoder: Option<String>,
    pub duration_s: Option<f64>,
}

impl MiTrack {
    /// The pages/40 title format of an audio track, as MediaInfo reads it
    /// (`E-AC-3 JOC`, `TrueHD Atmos`, `DTS:X`, `HE-AAC` …).
    pub fn title_format(&self) -> Option<String> {
        let feat = self.features.as_deref().unwrap_or("");
        let com = self.commercial.as_deref().unwrap_or("");
        let has = |w: &str| feat.split([' ', '/']).any(|x| x == w);
        Some(
            match self.format.as_str() {
                "AC-3" => "AC-3",
                "E-AC-3" if has("JOC") || com.contains("Atmos") => "E-AC-3 JOC",
                "E-AC-3" => "E-AC-3",
                "MLP FBA" | "TrueHD" if com.contains("Atmos") || feat.contains("16-ch") => {
                    "TrueHD Atmos"
                }
                "MLP FBA" | "TrueHD" => "TrueHD",
                "DTS" if com.contains("DTS:X") || feat.contains("XLL X") => "DTS:X",
                "DTS" if com.contains("Master Audio") || has("XLL") => "DTS-HD MA",
                "DTS" if com.contains("High Resolution") || has("XBR") => "DTS-HD HRA",
                "DTS" if com.contains("Express") || has("LBR") => "DTS Express",
                "DTS" if com.contains("DTS-ES") || has("ES") => "DTS-ES",
                "DTS" => "DTS",
                "AAC"
                    if feat.contains("SBR")
                        || feat.contains("HE-AAC")
                        || self.profile.as_deref().is_some_and(|p| p.contains("HE")) =>
                {
                    "HE-AAC"
                }
                "AAC" => "AAC",
                "FLAC" => "FLAC",
                "PCM" => "PCM",
                "Opus" => "Opus",
                "MPEG Audio" => "MP3",
                _ => return None,
            }
            .to_string(),
        )
    }

    /// `5.1` from the channel count.
    pub fn channels_label(&self) -> Option<String> {
        self.channels.map(channels_label_from_count)
    }

    pub fn kbps(&self) -> Option<u32> {
        self.bitrate_bps
            .map(|b| ((b as f64) / 1000.0).round() as u32)
    }
}

/// MediaInfo's view of a file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    /// MediaInfoLib version.
    pub version: Option<String>,
    pub file_size: Option<u64>,
    pub duration_s: Option<f64>,
    pub overall_bps: Option<u64>,
    /// The container's title (the MKV Title).
    pub movie_name: Option<String>,
    pub writing_application: Option<String>,
    pub tracks: Vec<MiTrack>,
}

fn st(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn num<T: std::str::FromStr>(v: &Value, k: &str) -> Option<T> {
    // `"8 / 6"` (several values): the first.
    st(v, k)?.split(" / ").next()?.trim().parse().ok()
}

fn yes(v: &Value, k: &str) -> bool {
    st(v, k).is_some_and(|x| x.eq_ignore_ascii_case("yes"))
}

/// Parses `MediaInfo --Output=JSON`.
pub fn parse_json(json: &str) -> Result<MediaInfo, MuxError> {
    let v: Value =
        serde_json::from_str(json).map_err(|e| MuxError::Parse(format!("MediaInfo JSON: {e}")))?;
    let media = v
        .get("media")
        .ok_or_else(|| MuxError::Parse("MediaInfo JSON: no 'media'".into()))?;
    let mut mi = MediaInfo {
        version: v["creatingLibrary"]["version"].as_str().map(str::to_string),
        ..Default::default()
    };
    for t in media["track"].as_array().into_iter().flatten() {
        let kind = st(t, "@type").unwrap_or_default();
        if kind == "General" {
            mi.file_size = num(t, "FileSize");
            mi.duration_s = num(t, "Duration");
            mi.overall_bps = num::<f64>(t, "OverallBitRate").map(|x| x as u64);
            mi.movie_name = st(t, "Movie").or_else(|| st(t, "Title"));
            mi.writing_application = st(t, "Encoded_Application");
            continue;
        }
        mi.tracks.push(MiTrack {
            stream_order: num(t, "StreamOrder"),
            id: st(t, "ID"),
            format: st(t, "Format").unwrap_or_default(),
            commercial: st(t, "Format_Commercial_IfAny"),
            features: st(t, "Format_AdditionalFeatures"),
            profile: st(t, "Format_Profile"),
            codec_id: st(t, "CodecID"),
            title: st(t, "Title"),
            language: st(t, "Language"),
            default: yes(t, "Default"),
            forced: yes(t, "Forced"),
            channels: num(t, "Channels"),
            bitrate_bps: num::<f64>(t, "BitRate").map(|x| x as u64),
            sampling_rate: num::<f64>(t, "SamplingRate").map(|x| x as u32),
            width: num(t, "Width"),
            height: num(t, "Height"),
            scan_type: st(t, "ScanType"),
            frame_rate: st(t, "FrameRate"),
            bit_depth: num(t, "BitDepth"),
            hdr_format: st(t, "HDR_Format"),
            hdr_compat: st(t, "HDR_Format_Compatibility"),
            hdr_profile: st(t, "HDR_Format_Profile"),
            transfer: st(t, "transfer_characteristics"),
            mastering_display: st(t, "MasteringDisplay_ColorPrimaries").is_some()
                || st(t, "MasteringDisplay_Luminance").is_some()
                || st(t, "MaxCLL").is_some(),
            encoder: st(t, "Encoded_Library_Name"),
            duration_s: num(t, "Duration"),
            kind,
        });
    }
    Ok(mi)
}

impl MediaInfo {
    pub fn of_kind<'a>(&'a self, k: &'a str) -> impl Iterator<Item = &'a MiTrack> {
        self.tracks.iter().filter(move |t| t.kind == k)
    }

    /// The track mkvmerge calls `id` (by stream order).
    pub fn by_stream_order(&self, id: u32) -> Option<&MiTrack> {
        self.tracks.iter().find(|t| t.stream_order == Some(id))
    }
}

/// Runs `MediaInfo --Output=JSON FILE`: the parsed view and the raw JSON.
pub fn run_json(tools: &Tools, path: &Path) -> Result<(MediaInfo, String), MuxError> {
    let out = tools
        .command(ToolId::Mediainfo)?
        .arg("--Output=JSON")
        .path_arg(path)
        .timeout(Duration::from_secs(120))
        .run()?;
    if !out.success() {
        return Err(MuxError::Tool {
            tool: "MediaInfo".into(),
            code: out.status.code(),
            tail: out.stderr_tail(6),
        });
    }
    let raw = out.stdout_lossy();
    Ok((parse_json(&raw)?, raw))
}

/// Runs `MediaInfo FILE`: the English text view, with "Complete name"
/// reduced to the file name (no folders of this computer in a release
/// description).
pub fn run_text(tools: &Tools, path: &Path) -> Result<String, MuxError> {
    let out = tools
        .command(ToolId::Mediainfo)?
        .path_arg(path)
        .timeout(Duration::from_secs(120))
        .run()?;
    if !out.success() {
        return Err(MuxError::Tool {
            tool: "MediaInfo".into(),
            code: out.status.code(),
            tail: out.stderr_tail(6),
        });
    }
    let name = path
        .file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(clean_text(&out.stdout_lossy(), &name))
}

/// Line endings to `\n`, "Complete name" to the bare file name, trailing
/// blank lines dropped.
pub fn clean_text(text: &str, file_name: &str) -> String {
    let mut v: Vec<String> = text
        .replace("\r\n", "\n")
        .lines()
        .map(|l| match l.split_once(':') {
            Some((k, _)) if k.trim_end() == "Complete name" => format!("{k}: {file_name}"),
            _ => l.to_string(),
        })
        .collect();
    while v.last().is_some_and(|l| l.trim().is_empty()) {
        v.pop();
    }
    let mut s = v.join("\n");
    s.push('\n');
    s
}

// ------------------------------------------------------------ video facts

/// What the naming form suggests from the video stream.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VideoFacts {
    pub width: u32,
    pub height: u32,
    pub interlaced: bool,
    /// pages/33 Resolution from the frame size and the scan.
    pub resolution: Option<String>,
    /// pages/33 HDR value; `None` = SDR.
    pub hdr: Option<String>,
    /// Why (`Dolby Vision profile 8.1 with HDR10 compatibility`).
    pub hdr_reason: String,
    /// `AVC`, `HEVC`, `VC-1`, `MPEG-2`, `VP9`, `AV1`.
    pub format: String,
    /// `x264` / `x265` when MediaInfo names the encoder library.
    pub encoder: Option<String>,
}

/// Resolution field from the frame size: by height, or by width for
/// cropped frames (1920×800 is 1080p).
pub fn resolution_of(w: u32, h: u32, interlaced: bool) -> String {
    let p = match (w, h) {
        (w, h) if h > 2200 || w > 3900 => "4320",
        (w, h) if h > 1100 || w > 1920 => "2160",
        (w, h) if h > 720 || w > 1280 => "1080",
        (_, h) if h > 576 => "720",
        (_, h) if h > 480 => "576",
        _ => "480",
    };
    format!("{p}{}", if interlaced { "i" } else { "p" })
}

/// The HDR value of pages/33 from MediaInfo's HDR fields: DV (with its
/// profile), HDR10+, HDR10 / HDR (PQ with mastering metadata), PQ10 (PQ
/// without), HLG.
pub fn hdr_of(t: &MiTrack) -> (Option<String>, String) {
    let f = t.hdr_format.as_deref().unwrap_or("");
    let c = t.hdr_compat.as_deref().unwrap_or("");
    let tr = t.transfer.as_deref().unwrap_or("");
    let dv = f.contains("Dolby Vision");
    let plus = f.contains("2094 App 4") || f.contains("HDR10+") || c.contains("HDR10+");
    let pq = tr.contains("PQ") || tr.contains("2084");
    let hlg = tr.contains("HLG") || tr.contains("B67") || c.contains("HLG");
    let hdr10 = f.contains("2086") || c.contains("HDR10") || t.mastering_display;
    let profile = t
        .hdr_profile
        .as_deref()
        .and_then(|p| p.split('.').nth(1))
        .and_then(|x| x.split_whitespace().next())
        .and_then(|x| x.parse::<u32>().ok());
    let dv_words = match profile {
        Some(p) => format!("Dolby Vision profile {p}"),
        None => "Dolby Vision".into(),
    };
    let (v, why) = if dv && plus {
        ("DV HDR10+", format!("{dv_words} with HDR10+ metadata"))
    } else if dv && (hdr10 || pq && profile != Some(5)) && !hlg {
        ("DV HDR", format!("{dv_words} with an HDR10 base layer"))
    } else if dv {
        (
            "DV",
            format!(
                "{dv_words}{}",
                if hlg {
                    " with an HLG base layer (pages/33 has no DV HLG value)"
                } else {
                    " without an HDR10 base layer"
                }
            ),
        )
    } else if plus {
        (
            "HDR10+",
            "HDR10+ dynamic metadata (SMPTE ST 2094-40)".into(),
        )
    } else if hlg {
        ("HLG", "HLG transfer (ARIB STD-B67)".into())
    } else if pq && hdr10 {
        ("HDR", "PQ transfer with HDR10 mastering metadata".into())
    } else if pq {
        ("PQ10", "PQ transfer without mastering metadata".into())
    } else {
        return (None, "no HDR metadata: SDR".into());
    };
    (Some(v.into()), why)
}

/// The video facts of the first video track.
pub fn video_facts(mi: &MediaInfo) -> Option<VideoFacts> {
    let t = mi.of_kind("Video").next()?;
    let (w, h) = (t.width?, t.height?);
    let interlaced = t
        .scan_type
        .as_deref()
        .is_some_and(|s| s.contains("Interlaced") || s.contains("MBAFF") || s.contains("PAFF"));
    let (hdr, hdr_reason) = hdr_of(t);
    let format = match t.format.as_str() {
        "MPEG Video" => "MPEG-2".to_string(),
        f => f.to_string(),
    };
    Some(VideoFacts {
        width: w,
        height: h,
        interlaced,
        resolution: Some(resolution_of(w, h, interlaced)),
        hdr,
        hdr_reason,
        format,
        encoder: t
            .encoder
            .clone()
            .filter(|e| matches!(e.as_str(), "x264" | "x265")),
    })
}

/// The VCodec field for a release type from the video facts (pages/33:
/// discs and remuxes MPEG-2/VC-1/AVC/HEVC; WEB-DL and HDTV
/// H.264/H.265/VP9/MPEG-2; rips x264/x265), with the reason.
pub fn vcodec_for(form: name::Form, v: &VideoFacts) -> Option<(String, String)> {
    use name::Form::*;
    let f = v.format.as_str();
    let hevc = f == "HEVC";
    let avc = f == "AVC";
    let (c, why) = match form {
        Remux | DiscImage | Unknown => match f {
            "AVC" | "HEVC" | "VC-1" | "MPEG-2" => {
                (f.to_string(), format!("{f} video, kept as on the disc"))
            }
            _ => return None,
        },
        WebDl | Broadcast => match f {
            _ if avc => (
                "H.264".into(),
                "AVC video: WEB-DL and HDTV write H.264".into(),
            ),
            _ if hevc => (
                "H.265".into(),
                "HEVC video: WEB-DL and HDTV write H.265".into(),
            ),
            "VP9" | "MPEG-2" => (f.to_string(), format!("{f} video")),
            _ => return None,
        },
        Rip | WebRip => match (f, v.encoder.as_deref()) {
            (_, Some(e)) => (
                e.to_string(),
                format!("{f} encoded by {e}: rips use the encoder name"),
            ),
            _ if avc => ("x264".into(), "AVC video: rips write x264".into()),
            _ if hevc => ("x265".into(), "HEVC video: rips write x265".into()),
            _ => return None,
        },
    };
    Some((c, why))
}

// ------------------------------------------------------------ summary

/// One row of the summary, in muxed order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SummaryRow {
    pub n: usize,
    pub kind: String,
    pub title: Option<String>,
    pub language: Option<String>,
    /// MediaInfo's format words (`AAC LC`, `E-AC-3 JOC`, `HEVC Main 10`).
    pub format: String,
    pub channels: Option<String>,
    pub bitrate_kbps: Option<u32>,
    pub default: bool,
    pub forced: bool,
    /// Video: `1920×1080 · 23.976 fps · Main 10`.
    pub detail: Option<String>,
    /// The cross-check passed for this track.
    pub ok: bool,
}

/// The summary card: general facts, then every track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub file_size: Option<u64>,
    pub duration_s: Option<f64>,
    pub overall_kbps: Option<u32>,
    pub chapters: bool,
    pub version: Option<String>,
    pub rows: Vec<SummaryRow>,
}

fn format_words(t: &MiTrack) -> String {
    if t.kind == "Audio" {
        let base = t.title_format().unwrap_or_else(|| t.format.clone());
        return match (base.as_str(), t.features.as_deref()) {
            ("AAC", Some(f)) if f.contains("LC") => "AAC LC".into(),
            _ => base,
        };
    }
    t.format.clone()
}

pub fn summary(mi: &MediaInfo, checks: &[Finding]) -> Summary {
    let mut rows = Vec::new();
    for (i, t) in mi
        .tracks
        .iter()
        .filter(|t| matches!(t.kind.as_str(), "Video" | "Audio" | "Text"))
        .enumerate()
    {
        let detail = (t.kind == "Video").then(|| {
            let mut v = Vec::new();
            if let (Some(w), Some(h)) = (t.width, t.height) {
                v.push(format!("{w}×{h}"));
            }
            if let Some(f) = &t.frame_rate {
                v.push(format!("{f} fps"));
            }
            if let Some(p) = &t.profile {
                v.push(p.clone());
            }
            if let (Some(h), _) = hdr_of(t) {
                v.push(h);
            }
            v.join(" · ")
        });
        let ok = !checks.iter().any(|c| {
            c.severity == Severity::Error && t.stream_order.is_some() && c.track == t.stream_order
        });
        rows.push(SummaryRow {
            n: i + 1,
            kind: t.kind.clone(),
            title: t.title.clone(),
            language: t
                .language
                .as_deref()
                .map(|l| lang::english_name(lang_part(l)).unwrap_or(l).to_string()),
            format: format_words(t),
            channels: (t.kind == "Audio").then(|| t.channels_label()).flatten(),
            bitrate_kbps: t.kbps(),
            default: t.default,
            forced: t.forced,
            detail,
            ok,
        });
    }
    Summary {
        file_size: mi.file_size,
        duration_s: mi.duration_s,
        overall_kbps: mi.overall_bps.map(|b| ((b as f64) / 1000.0).round() as u32),
        chapters: mi.tracks.iter().any(|t| t.kind == "Menu"),
        version: mi.version.clone(),
        rows,
    }
}

fn lang_part(l: &str) -> &str {
    l.split('-').next().unwrap_or(l)
}

// ------------------------------------------------------------ cross-check

fn finding(sev: Severity, track: Option<u32>, msg: String) -> Finding {
    Finding {
        severity: sev,
        rule: RULE.into(),
        message: msg,
        track,
    }
}

/// Compares each track's title (pages/40) and the release name (pages/33)
/// with what MediaInfo reads: format family members (JOC, Atmos, HE-AAC,
/// DTS:X, HRA, ES), channels, bitrate (3 % or 3 kbps), language; the
/// name's resolution, HDR and object audio. `track` on a finding is
/// mkvmerge's id.
pub fn cross_check(mi: &MediaInfo, file: &MkvFile, release: Option<&ReleaseName>) -> Vec<Finding> {
    let mut v = Vec::new();
    let audio_mi: Vec<&MiTrack> = mi.of_kind("Audio").collect();
    for (k, t) in file.of_kind(TrackKind::Audio).enumerate() {
        let Some(m) = mi.by_stream_order(t.id).or(audio_mi.get(k).copied()) else {
            v.push(finding(
                Severity::Warn,
                Some(t.id),
                format!("audio track {}: MediaInfo doesn't list it", t.id + 1),
            ));
            continue;
        };
        let Some(title) = t.name.as_deref().and_then(|n| AudioTitle::parse(n).ok()) else {
            continue;
        };
        let who = format!("{} audio", title.language);
        if let Some(mf) = m.title_format()
            && mf != title.format
        {
            let sev = if crate::title::format_compatible(&title.format, &mf)
                && matches!(
                    title.format.as_str(),
                    "E-AC-3" | "TrueHD" | "AAC" | "DTS-HD MA"
                ) {
                // The title names the family; MediaInfo finds a member.
                Severity::Warn
            } else {
                Severity::Error
            };
            let what = match (title.format.as_str(), mf.as_str()) {
                ("E-AC-3 JOC", "E-AC-3") => "plain E-AC-3, no JOC".to_string(),
                ("TrueHD Atmos", "TrueHD") => "TrueHD with no Atmos".to_string(),
                ("HE-AAC", "AAC") => "AAC LC, no SBR (not HE-AAC)".to_string(),
                ("DTS:X", "DTS-HD MA") => "DTS-HD MA with no DTS:X".to_string(),
                _ => mf.clone(),
            };
            let mut fixed = title.clone();
            fixed.format = mf.clone();
            v.push(finding(
                    sev,
                    Some(t.id),
                    format!(
                        "{who}: the title says '{}', MediaInfo finds {what}; the title should read '{fixed}'",
                        title.format
                    ),
                ));
        }
        if let Some(ch) = m.channels_label()
            && ch != title.channels
        {
            v.push(finding(
                Severity::Error,
                Some(t.id),
                format!(
                    "{who}: the title says '{}', MediaInfo finds {} channels ({ch})",
                    title.channels,
                    m.channels.unwrap_or(0)
                ),
            ));
        }
        if let (Some(a), Some(b)) = (title.bitrate_kbps, m.kbps()) {
            let tol = (b as f64 * 0.03).max(3.0);
            if (a as f64 - b as f64).abs() > tol {
                v.push(finding(
                    Severity::Error,
                    Some(t.id),
                    format!("{who}: the title says {a} kbps, MediaInfo reads {b} kbps"),
                ));
            }
        }
        if let Some(l) = m.language.as_deref()
            && !lang::same(lang_part(l), &t.lang)
        {
            v.push(finding(
                Severity::Warn,
                Some(t.id),
                format!("{who}: MediaInfo reads the language as '{l}'"),
            ));
        }
    }
    // Subtitle titles carry no technical fields: language only.
    for t in file.of_kind(TrackKind::Subtitles) {
        let (Some(m), Some(title)) = (
            mi.by_stream_order(t.id),
            t.name.as_deref().and_then(|n| SubTitle::parse(n).ok()),
        ) else {
            continue;
        };
        if let Some(l) = m.language.as_deref()
            && lang::code_of(&title.language).is_some_and(|c| !lang::same(lang_part(l), c))
        {
            v.push(finding(
                Severity::Warn,
                Some(t.id),
                format!(
                    "{} subtitles: MediaInfo reads the language as '{l}'",
                    title.language
                ),
            ));
        }
    }
    // The release name against the video and the best Ukrainian track.
    if let Some(r) = release {
        if let Some(vf) = video_facts(mi) {
            if let Some(res) = &vf.resolution
                && *res != r.resolution
            {
                v.push(finding(
                    Severity::Error,
                    None,
                    format!(
                        "the name says {}, MediaInfo reads {}×{} {} ({res})",
                        r.resolution,
                        vf.width,
                        vf.height,
                        if vf.interlaced {
                            "interlaced"
                        } else {
                            "progressive"
                        }
                    ),
                ));
            }
            match (&r.hdr, &vf.hdr) {
                (Some(n), Some(m)) if !hdr_compatible(n, m) => v.push(finding(
                    Severity::Error,
                    None,
                    format!("the name says {n}, MediaInfo finds {m} ({})", vf.hdr_reason),
                )),
                (Some(n), None) => v.push(finding(
                    Severity::Error,
                    None,
                    format!("the name says {n}, MediaInfo finds no HDR metadata (SDR)"),
                )),
                (None, Some(m)) => v.push(finding(
                    Severity::Warn,
                    None,
                    format!(
                        "MediaInfo finds {m} ({}): the name has no HDR field",
                        vf.hdr_reason
                    ),
                )),
                _ => {}
            }
        }
        if let Some(a) = &r.audio {
            let best = file
                .of_kind(TrackKind::Audio)
                .find(|t| lang::same(&t.lang, "ukr"))
                .and_then(|t| mi.by_stream_order(t.id));
            if let Some(m) = best.and_then(|m| m.title_format()) {
                let objects = m.contains("Atmos") || m == "E-AC-3 JOC" || m == "DTS:X";
                if a.object.as_deref() == Some("Atmos") && !objects {
                    v.push(finding(
                        Severity::Error,
                        None,
                        format!("the name says Atmos, MediaInfo finds {m} with no objects on the best Ukrainian track"),
                    ));
                }
            }
        }
    }
    v
}

/// `DV HDR` vs MediaInfo's `DV HDR10` and the like count as the same.
fn hdr_compatible(name: &str, mi: &str) -> bool {
    let norm = |s: &str| s.replace("HDR10+", "HDR10PLUS").replace("HDR10", "HDR");
    norm(name) == norm(mi)
}

// ------------------------------------------------------------ titles

/// An audio title whose bitrate was rewritten from the final file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retitled {
    /// mkvmerge's track id.
    pub id: u32,
    pub from_kbps: u32,
    pub to_kbps: u32,
    pub old_title: String,
    pub title: String,
}

/// Audio titles whose bitrate differs from the file's statistics tags
/// (`BPS`), with the corrected titles.
pub fn retitles(file: &MkvFile) -> Vec<Retitled> {
    let mut v = Vec::new();
    for t in file.of_kind(TrackKind::Audio) {
        let (Some(name), Some(bps)) = (t.name.as_deref(), t.bps) else {
            continue;
        };
        let Ok(mut title) = AudioTitle::parse(name) else {
            continue;
        };
        let Some(from) = title.bitrate_kbps else {
            continue;
        };
        let to = ((bps as f64) / 1000.0).round() as u32;
        if to == from || to == 0 {
            continue;
        }
        title.bitrate_kbps = Some(to);
        v.push(Retitled {
            id: t.id,
            from_kbps: from,
            to_kbps: to,
            old_title: name.to_string(),
            title: title.to_string(),
        });
    }
    v
}

/// `mkvpropedit FILE --edit track:N --set name=…` for each retitle (no
/// remux; seconds).
pub fn retitle_command(
    tools: &Tools,
    file: &Path,
    r: &[Retitled],
) -> Result<tools::ToolCommand, MuxError> {
    let mut c = tools
        .command(ToolId::Mkvpropedit)?
        .path_arg(file)
        .timeout(Duration::from_secs(300));
    for x in r {
        c = c
            .arg("--edit")
            .arg(format!("track:{}", x.id + 1))
            .arg("--set")
            .arg(format!("name={}", x.title));
    }
    Ok(c)
}

/// Rewrites the titles (nothing to do: no command runs).
pub fn apply_retitles(tools: &Tools, file: &Path, r: &[Retitled]) -> Result<f64, MuxError> {
    if r.is_empty() {
        return Ok(0.0);
    }
    let o = retitle_command(tools, file, r)?.run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "mkvpropedit".into(),
            code: o.status.code(),
            tail: o.stdout_lossy(),
        });
    }
    Ok(o.elapsed.as_secs_f64())
}

/// "Titles updated from the final file: Ukrainian MVO 212 → 209 kbps · …"
pub fn retitle_words(r: &[Retitled]) -> Option<String> {
    if r.is_empty() {
        return None;
    }
    let parts: Vec<String> = r
        .iter()
        .map(|x| {
            let who = AudioTitle::parse(&x.title)
                .map(|t| {
                    let mut w = t.language.clone();
                    if let Some(v) = t.voice {
                        w.push(' ');
                        w.push_str(v.as_str());
                    }
                    w
                })
                .unwrap_or_else(|_| format!("Track {}", x.id + 1));
            format!("{who} {} → {} kbps", x.from_kbps, x.to_kbps)
        })
        .collect();
    Some(format!(
        "Titles updated from the final file: {}",
        parts.join(" · ")
    ))
}
