//! What `mkvmerge -J` says about a Matroska file (the subset the mux
//! builder and the validator need).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tools::{ToolId, Tools};

use crate::error::MuxError;
use crate::title::{StreamFacts, channels_label_from_count};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Subtitles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MkvTrack {
    pub id: u32,
    pub kind: TrackKind,
    /// mkvmerge codec name (`AAC`, `E-AC-3`, `DTS-HD Master Audio`, …).
    pub codec: String,
    pub codec_id: String,
    pub lang: String,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub commentary: bool,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    /// `minimum_timestamp` (ns): the container delay of the track.
    pub delay_ns: i64,
    /// Statistics tag `BPS`.
    pub bps: Option<u64>,
    pub has_statistics: bool,
    pub pixel_dimensions: Option<String>,
    /// The track's UID (`properties.uid`): tags target it.
    #[serde(default)]
    pub uid: Option<u64>,
}

impl MkvTrack {
    pub fn is_text_subtitle(&self) -> bool {
        self.codec_id.starts_with("S_TEXT")
    }

    /// Title-style format of the codec (pages/40 names).
    pub fn title_format(&self) -> String {
        match self.codec.as_str() {
            "DTS-HD Master Audio" => "DTS-HD MA".into(),
            "DTS-HD High Resolution Audio" | "DTS-HD High Resolution" => "DTS-HD HRA".into(),
            "AC-3" if self.codec_id == "A_EAC3" => "E-AC-3".into(),
            "E-AC-3" | "EAC3" => "E-AC-3".into(),
            "MLP" | "TrueHD Atmos" | "TrueHD" => {
                if self.codec.contains("Atmos") {
                    "TrueHD Atmos".into()
                } else {
                    "TrueHD".into()
                }
            }
            c if c.starts_with("PCM") => "PCM".into(),
            c => c.to_string(),
        }
    }

    pub fn facts(&self) -> StreamFacts {
        StreamFacts {
            format: self.title_format(),
            channels: self
                .channels
                .map(channels_label_from_count)
                .unwrap_or_default(),
            bitrate_kbps: self.bps.map(|b| ((b as f64) / 1000.0).round() as u32),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MkvAttachment {
    pub id: u32,
    pub content_type: String,
    pub file_name: String,
    pub size: u64,
}

impl MkvAttachment {
    /// A Matroska cover: an image named `cover`, `cover_land`,
    /// `small_cover` or `small_cover_land`.
    pub fn is_cover(&self) -> bool {
        let c = self.content_type.to_ascii_lowercase();
        crate::image::is_cover_name(&self.file_name) && (c.is_empty() || c.starts_with("image/"))
    }

    /// Junk for a release: neither a font nor a cover (NFOs, other images,
    /// text files, …).
    pub fn is_junk(&self) -> bool {
        !self.is_font() && !self.is_cover()
    }

    /// Fonts are needed by ASS subtitles.
    pub fn is_font(&self) -> bool {
        let c = self.content_type.to_ascii_lowercase();
        let n = self.file_name.to_ascii_lowercase();
        c.contains("font")
            || c.contains("opentype")
            || c.contains("truetype")
            || [".ttf", ".otf", ".ttc", ".woff", ".woff2"]
                .iter()
                .any(|e| n.ends_with(e))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MkvFile {
    pub path: PathBuf,
    pub container: String,
    pub title: Option<String>,
    pub duration_ns: Option<u64>,
    pub tracks: Vec<MkvTrack>,
    pub attachments: Vec<MkvAttachment>,
    /// Chapter entries (all editions).
    pub chapters: usize,
    pub global_tags: usize,
}

impl MkvFile {
    pub fn track(&self, id: u32) -> Option<&MkvTrack> {
        self.tracks.iter().find(|t| t.id == id)
    }
    pub fn of_kind(&self, k: TrackKind) -> impl Iterator<Item = &MkvTrack> {
        self.tracks.iter().filter(move |t| t.kind == k)
    }
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

/// Parses `mkvmerge -J` output.
pub fn parse_identify(json: &str, path: &Path) -> Result<MkvFile, MuxError> {
    let v: Value = serde_json::from_str(json).map_err(|e| MuxError::Identify {
        path: path.to_owned(),
        message: e.to_string(),
    })?;
    let container = &v["container"];
    let mut tracks = Vec::new();
    for t in v["tracks"].as_array().into_iter().flatten() {
        let p = &t["properties"];
        let kind = match t["type"].as_str() {
            Some("video") => TrackKind::Video,
            Some("audio") => TrackKind::Audio,
            Some("subtitles") => TrackKind::Subtitles,
            _ => continue,
        };
        let num = |k: &str| -> Option<u64> {
            p.get(k).and_then(|x| {
                x.as_u64()
                    .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
            })
        };
        tracks.push(MkvTrack {
            id: t["id"].as_u64().unwrap_or(0) as u32,
            kind,
            codec: s(t, "codec").unwrap_or_default(),
            codec_id: s(p, "codec_id").unwrap_or_default(),
            lang: s(p, "language").unwrap_or_else(|| "und".into()),
            name: s(p, "track_name"),
            default: p["default_track"].as_bool().unwrap_or(false),
            forced: p["forced_track"].as_bool().unwrap_or(false),
            commentary: p["flag_commentary"].as_bool().unwrap_or(false),
            channels: num("audio_channels").map(|x| x as u16),
            sample_rate: num("audio_sampling_frequency").map(|x| x as u32),
            delay_ns: p["minimum_timestamp"].as_i64().unwrap_or(0),
            bps: num("tag_bps"),
            has_statistics: p.get("tag__statistics_tags").is_some() || p.get("tag_bps").is_some(),
            pixel_dimensions: s(p, "pixel_dimensions"),
            uid: num("uid"),
        });
    }
    let attachments = v["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| MkvAttachment {
            id: a["id"].as_u64().unwrap_or(0) as u32,
            content_type: s(a, "content_type").unwrap_or_default(),
            file_name: s(a, "file_name").unwrap_or_default(),
            size: a["size"].as_u64().unwrap_or(0),
        })
        .collect();
    let chapters = v["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c["num_entries"].as_u64().unwrap_or(0) as usize)
        .sum();
    let global_tags = v["global_tags"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c["num_entries"].as_u64().unwrap_or(0) as usize)
        .sum();
    Ok(MkvFile {
        path: path.to_owned(),
        container: s(container, "type").unwrap_or_default(),
        title: s(&container["properties"], "title"),
        duration_ns: container["properties"]["duration"].as_u64(),
        tracks,
        attachments,
        chapters,
        global_tags,
    })
}

/// Runs `mkvmerge -J`.
pub fn identify(tools: &Tools, path: &Path) -> Result<MkvFile, MuxError> {
    let out = tools
        .command(ToolId::Mkvmerge)?
        .args(["-J"])
        .path_arg(path)
        .timeout(Duration::from_secs(300))
        .run()?;
    if out.status.code().unwrap_or(2) > 1 {
        return Err(MuxError::Identify {
            path: path.to_owned(),
            message: out.stdout_lossy(),
        });
    }
    parse_identify(&out.stdout_lossy(), path)
}
