//! `ffprobe -show_streams -show_format` + `mkvmerge -J` → [`SourceInfo`].

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::ProbeError;
use crate::model::{AudioCodec, AudioInfo, Rational, SourceInfo, StreamInfo, StreamKind};

#[derive(Debug, Deserialize)]
struct FfProbe {
    #[serde(default)]
    streams: Vec<FfStream>,
    format: Option<FfFormat>,
}

#[derive(Debug, Deserialize)]
struct FfStream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    codec_long_name: Option<String>,
    profile: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    channel_layout: Option<String>,
    bit_rate: Option<String>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    start_time: Option<String>,
    duration: Option<String>,
    nb_frames: Option<String>,
    /// Codec delay the container declares (audio priming), in samples.
    initial_padding: Option<i64>,
    time_base: Option<String>,
    start_pts: Option<i64>,
    duration_ts: Option<i64>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
    #[serde(default)]
    disposition: BTreeMap<String, i64>,
}

/// The stream's presentation length in its own samples, when the container
/// counts in samples (MP4: time base 1/sample rate) and starts at 0.
fn declared_samples(s: &FfStream) -> Option<u64> {
    let sr: u64 = s.sample_rate.as_deref()?.parse().ok()?;
    let tb = s.time_base.as_deref()?;
    let exact = tb == format!("1/{sr}");
    (exact && s.start_pts == Some(0))
        .then_some(s.duration_ts?)
        .filter(|&d| d > 0)
        .map(|d| d as u64)
}

#[derive(Debug, Deserialize)]
struct FfFormat {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
    start_time: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct MkvIdentify {
    container: Option<MkvContainer>,
    #[serde(default)]
    tracks: Vec<MkvTrack>,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MkvContainer {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    recognized: bool,
}

#[derive(Debug, Deserialize)]
struct MkvTrack {
    id: u32,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    properties: MkvTrackProps,
}

#[derive(Debug, Default, Deserialize)]
struct MkvTrackProps {
    codec_id: Option<String>,
    language: Option<String>,
    language_ietf: Option<String>,
    track_name: Option<String>,
    default_track: Option<bool>,
    forced_track: Option<bool>,
    minimum_timestamp: Option<i64>,
    tag_number_of_frames: Option<String>,
}

fn num<T: std::str::FromStr>(s: &Option<String>) -> Option<T> {
    s.as_deref().and_then(|v| v.trim().parse().ok())
}

/// Tag lookup that tolerates the `-eng` suffixes ffmpeg adds to
/// mkvmerge statistics tags and case differences.
fn tag<'a>(tags: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(k, _)| {
            k.eq_ignore_ascii_case(key)
                || k.split_once('-')
                    .is_some_and(|(a, _)| a.eq_ignore_ascii_case(key))
        })
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn kind_of(codec_type: Option<&str>) -> StreamKind {
    match codec_type {
        Some("video") => StreamKind::Video,
        Some("audio") => StreamKind::Audio,
        Some("subtitle") => StreamKind::Subtitle,
        Some("attachment") => StreamKind::Attachment,
        _ => StreamKind::Data,
    }
}

fn mkv_kind(k: &str) -> StreamKind {
    match k {
        "video" => StreamKind::Video,
        "audio" => StreamKind::Audio,
        "subtitles" => StreamKind::Subtitle,
        _ => StreamKind::Data,
    }
}

/// Merges ffprobe JSON and (optionally) mkvmerge -J JSON.
pub fn merge(ffprobe_json: &str, mkvmerge_json: Option<&str>) -> Result<SourceInfo, ProbeError> {
    let ff: FfProbe = serde_json::from_str(ffprobe_json).map_err(|e| ProbeError::Json {
        what: "ffprobe output",
        source: e,
    })?;
    let mkv: Option<MkvIdentify> = match mkvmerge_json {
        Some(s) => Some(serde_json::from_str(s).map_err(|e| ProbeError::Json {
            what: "mkvmerge -J output",
            source: e,
        })?),
        None => None,
    };
    let fmt = ff.format.as_ref();
    let container = fmt.and_then(|f| f.format_name.clone()).unwrap_or_default();
    let format_start: f64 = fmt.and_then(|f| num(&f.start_time)).unwrap_or(0.0);
    let mkv_recognized = mkv
        .as_ref()
        .and_then(|m| m.container.as_ref())
        .filter(|c| c.recognized);
    let mkv_container = mkv_recognized.and_then(|c| c.kind.clone());
    let is_matroska = container.contains("matroska");

    let mut streams = Vec::new();
    for s in &ff.streams {
        let kind = kind_of(s.codec_type.as_deref());
        // mkvmerge track ids follow track order, as ffprobe indices do for
        // Matroska (attachments come after the tracks).
        let mt = mkv
            .as_ref()
            .filter(|_| is_matroska)
            .and_then(|m| m.tracks.iter().find(|t| t.id == s.index))
            .filter(|t| mkv_kind(&t.kind) == kind);
        let p = mt.map(|t| &t.properties);
        let codec = s.codec_name.clone().unwrap_or_default();
        let lang = tag(&s.tags, "language")
            .map(str::to_string)
            .or_else(|| p.and_then(|p| p.language.clone()))
            .or_else(|| p.and_then(|p| p.language_ietf.clone()));
        let title = tag(&s.tags, "title")
            .map(str::to_string)
            .or_else(|| p.and_then(|p| p.track_name.clone()));
        let disp = |k: &str| s.disposition.get(k).copied().unwrap_or(0) != 0;
        let frame_count = num::<u64>(&s.nb_frames)
            .or_else(|| tag(&s.tags, "NUMBER_OF_FRAMES").and_then(|v| v.parse().ok()))
            .or_else(|| p.and_then(|p| num(&p.tag_number_of_frames)));
        let start_secs: Option<f64> = num(&s.start_time);
        let fps = if kind == StreamKind::Video {
            s.avg_frame_rate
                .as_deref()
                .and_then(Rational::parse)
                .or_else(|| s.r_frame_rate.as_deref().and_then(Rational::parse))
        } else {
            None
        };
        let duration_secs = num(&s.duration)
            .or_else(|| tag(&s.tags, "DURATION").and_then(tools::progress::parse_hms));
        let audio = (kind == StreamKind::Audio).then(|| {
            let delay_ns = match p.and_then(|p| p.minimum_timestamp) {
                Some(ns) => ns,
                None => ((start_secs.unwrap_or(0.0) - format_start) * 1e9).round() as i64,
            };
            AudioInfo {
                codec: AudioCodec::from_ffprobe(&codec, s.profile.as_deref()),
                sample_rate: num(&s.sample_rate).unwrap_or(0),
                channels: s.channels.unwrap_or(0),
                layout: s.channel_layout.clone(),
                bitrate: num(&s.bit_rate)
                    .or_else(|| tag(&s.tags, "BPS").and_then(|v| v.parse().ok())),
                frame_samples: None,
                frame_count,
                dialnorm: None,
                bsmod: None,
                mix_levels: None,
                drc_present: None,
                container_delay_ns: delay_ns,
                initial_padding: s.initial_padding.filter(|&n| n > 0).map(|n| n as u32),
                declared_samples: declared_samples(s),
                first_frame_silent: None,
                atmos: s
                    .profile
                    .as_deref()
                    .is_some_and(|p| p.contains("Atmos") || p.contains("JOC"))
                    || p.and_then(|p| p.codec_id.as_deref())
                        .is_some_and(|c| c.contains("ATMOS")),
                dts_express: codec == "dts"
                    && s.profile.as_deref().is_some_and(|p| p.contains("Express")),
            }
        });
        streams.push(StreamInfo {
            index: s.index,
            kind,
            codec,
            codec_long: s.codec_long_name.clone(),
            profile: s.profile.clone(),
            lang,
            title,
            default: p.and_then(|p| p.default_track).unwrap_or(disp("default")),
            forced: p.and_then(|p| p.forced_track).unwrap_or(disp("forced")),
            fps,
            start_secs,
            duration_secs,
            frame_count,
            mkv_track_id: mt.map(|t| t.id),
            mkv_codec_id: p.and_then(|p| p.codec_id.clone()),
            audio,
        });
    }
    let mut mkv_warnings = Vec::new();
    if let Some(m) = &mkv {
        mkv_warnings.extend(m.warnings.iter().cloned());
        mkv_warnings.extend(m.errors.iter().map(|e| format!("error: {e}")));
    }
    Ok(SourceInfo {
        container,
        mkv_container,
        duration_secs: fmt.and_then(|f| num(&f.duration)),
        size: fmt.and_then(|f| num(&f.size)).unwrap_or(0),
        bit_rate: fmt.and_then(|f| num(&f.bit_rate)),
        title: fmt.and_then(|f| tag(&f.tags, "title")).map(str::to_string),
        streams,
        mkv_warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FF: &str = r#"{
      "streams": [
        {"index": 0, "codec_type": "video", "codec_name": "h264", "profile": "High 10",
         "r_frame_rate": "24000/1001", "avg_frame_rate": "24000/1001", "start_time": "0.000000",
         "tags": {"language": "jpn", "NUMBER_OF_FRAMES-eng": "33566"},
         "disposition": {"default": 1, "forced": 1}},
        {"index": 1, "codec_type": "audio", "codec_name": "aac", "profile": "LC",
         "sample_rate": "48000", "channels": 2, "channel_layout": "stereo", "start_time": "0.000000",
         "tags": {"language": "ukr", "title": "Багатоголосе озвучення", "BPS": "212000",
                  "DURATION": "00:23:20.021333333", "NUMBER_OF_FRAMES": "65625"},
         "disposition": {"default": 1, "forced": 1}},
        {"index": 2, "codec_type": "subtitle", "codec_name": "ass", "tags": {"language": "ukr"}},
        {"index": 3, "codec_type": "attachment", "codec_name": "ttf", "tags": {"filename": "tahoma.ttf"}}
      ],
      "format": {"format_name": "matroska,webm", "duration": "1400.500000", "size": "500000000",
                 "bit_rate": "2856000", "start_time": "0.000000"}
    }"#;

    const MKV: &str = r#"{
      "container": {"type": "Matroska", "recognized": true, "supported": true},
      "tracks": [
        {"id": 0, "type": "video", "codec": "AVC", "properties": {"codec_id": "V_MPEG4/ISO/AVC", "default_track": true, "forced_track": false}},
        {"id": 1, "type": "audio", "codec": "AAC", "properties": {"codec_id": "A_AAC", "minimum_timestamp": 0, "forced_track": true}},
        {"id": 2, "type": "subtitles", "codec": "SubStationAlpha", "properties": {"codec_id": "S_TEXT/ASS", "minimum_timestamp": 1480000000}}
      ],
      "warnings": []
    }"#;

    #[test]
    fn merges_ffprobe_and_mkvmerge() {
        let i = merge(FF, Some(MKV)).unwrap();
        assert!(i.is_matroska());
        assert_eq!(i.duration_secs, Some(1400.5));
        assert_eq!(i.streams.len(), 4);
        let v = i.video().unwrap();
        assert_eq!(v.fps, Some(Rational::new(24000, 1001)));
        assert_eq!(v.frame_count, Some(33566));
        assert!(v.default && !v.forced, "mkvmerge flags win");
        let a = i.audio_streams().next().unwrap();
        assert_eq!(a.mkv_track_id, Some(1));
        assert_eq!(a.mkv_codec_id.as_deref(), Some("A_AAC"));
        assert_eq!(a.title.as_deref(), Some("Багатоголосе озвучення"));
        assert!((a.duration_secs.unwrap() - 1400.021333333).abs() < 1e-9);
        let au = a.audio.as_ref().unwrap();
        assert_eq!(
            au.codec,
            AudioCodec::Aac {
                profile: Some("LC".into())
            }
        );
        assert_eq!((au.sample_rate, au.channels), (48000, 2));
        assert_eq!(au.bitrate, Some(212000));
        assert_eq!(au.frame_count, Some(65625));
        assert_eq!(au.container_delay_ns, 0);
        assert_eq!(i.streams[3].kind, StreamKind::Attachment);
        assert_eq!(i.streams[3].mkv_track_id, None);
    }

    #[test]
    fn ffprobe_only() {
        let i = merge(FF, None).unwrap();
        assert_eq!(i.mkv_container, None);
        assert_eq!(i.streams[1].mkv_track_id, None);
        assert!(i.streams[1].forced);
    }
}
