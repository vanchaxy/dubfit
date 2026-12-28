//! `Source` / `SourceInfo` / `StreamInfo` / `AudioInfo`.

use std::fmt;
use std::path::PathBuf;

use pcm::InputHash;
use serde::{Deserialize, Serialize};

/// An exact rational (frame rates such as 24000/1001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rational {
    pub num: i64,
    pub den: i64,
}

impl Rational {
    pub fn new(num: i64, den: i64) -> Self {
        Self { num, den }
    }

    /// Parses `"24000/1001"` or `"25"`. `0/0` and zero denominators → None.
    pub fn parse(s: &str) -> Option<Self> {
        let (n, d) = match s.split_once('/') {
            Some((n, d)) => (n.trim().parse().ok()?, d.trim().parse().ok()?),
            None => (s.trim().parse().ok()?, 1),
        };
        (d != 0 && n != 0).then_some(Self { num: n, den: d })
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
    Attachment,
    Data,
}

/// Audio codec as the app distinguishes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum AudioCodec {
    Ac3,
    Eac3 {
        /// Dolby Atmos (JOC) signalled in the bitstream.
        joc: bool,
    },
    Dts {
        /// DTS-HD profile (`"DTS-HD MA"`, …) or None for core-only.
        hd: Option<String>,
    },
    Aac {
        profile: Option<String>,
    },
    TrueHd,
    Flac,
    Pcm,
    Opus,
    Other {
        name: String,
    },
}

impl AudioCodec {
    /// From ffprobe's `codec_name` / `profile`.
    pub fn from_ffprobe(codec_name: &str, profile: Option<&str>) -> Self {
        match codec_name {
            "ac3" => AudioCodec::Ac3,
            "eac3" => AudioCodec::Eac3 {
                joc: profile.is_some_and(|p| p.contains("Atmos") || p.contains("JOC")),
            },
            "dts" => AudioCodec::Dts {
                hd: profile
                    .filter(|p| p.starts_with("DTS-HD") || p.contains("Express"))
                    .map(str::to_string),
            },
            "aac" => AudioCodec::Aac {
                profile: profile.map(str::to_string),
            },
            "truehd" | "mlp" => AudioCodec::TrueHd,
            "flac" => AudioCodec::Flac,
            "opus" => AudioCodec::Opus,
            n if n.starts_with("pcm_") => AudioCodec::Pcm,
            n => AudioCodec::Other {
                name: n.to_string(),
            },
        }
    }

    /// The `bitstream` codec if frame-level editing is supported.
    pub fn bitstream_codec(&self) -> Option<bitstream::Codec> {
        match self {
            AudioCodec::Ac3 => Some(bitstream::Codec::Ac3),
            AudioCodec::Eac3 { .. } => Some(bitstream::Codec::Eac3),
            AudioCodec::Dts { .. } => Some(bitstream::Codec::Dts),
            AudioCodec::Aac { .. } => Some(bitstream::Codec::Aac),
            _ => None,
        }
    }

    /// Elementary-stream file extension / ffmpeg muxer for demuxing.
    pub fn es_format(&self) -> Option<(&'static str, &'static str)> {
        match self {
            AudioCodec::Ac3 => Some(("ac3", "ac3")),
            AudioCodec::Eac3 { .. } => Some(("eac3", "eac3")),
            AudioCodec::Dts { .. } => Some(("dts", "dts")),
            AudioCodec::Aac { .. } => Some(("aac", "adts")),
            _ => None,
        }
    }
}

/// Mix levels (raw codes from the bitstream; see A/52 tables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MixLevels {
    pub cmixlev: Option<u8>,
    pub surmixlev: Option<u8>,
    pub dmixmod: Option<u8>,
    pub ltrtcmixlev: Option<u8>,
    pub ltrtsurmixlev: Option<u8>,
    pub lorocmixlev: Option<u8>,
    pub lorosurmixlev: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioInfo {
    pub codec: AudioCodec,
    pub sample_rate: u32,
    pub channels: u16,
    pub layout: Option<String>,
    pub bitrate: Option<u64>,
    /// Samples per access unit (from the frame index).
    pub frame_samples: Option<u32>,
    /// Access units (from the frame index; else the container's count).
    pub frame_count: Option<u64>,
    /// Dialnorm in dB (negative), AC3/E-AC3 only.
    pub dialnorm: Option<i8>,
    pub bsmod: Option<u8>,
    pub mix_levels: Option<MixLevels>,
    /// Whether frames carry a DRC (`compr`) word. The DRC *profile* is not
    /// in the bitstream; None when unknown.
    pub drc_present: Option<bool>,
    /// Start of the stream relative to the container's zero, in ns.
    pub container_delay_ns: i64,
    /// Codec delay (priming) the container declares, in the stream's
    /// samples (ffprobe `initial_padding`); None when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_padding: Option<u32>,
    /// The stream's presentation length the container declares, in the
    /// stream's samples (MP4 `duration_ts` with a 1/sample-rate time base
    /// and a start at 0). Shorter than its frames by less than one frame:
    /// the encoder's padding at the end, which newer ffmpeg leaves out of
    /// the decode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_samples: Option<u64>,
    /// First access unit decodes to silence (< −70 dBFS); set by
    /// diagnostics.
    pub first_frame_silent: Option<bool>,
    /// Dolby Atmos: E-AC3 JOC or TrueHD Atmos (format policy).
    #[serde(default)]
    pub atmos: bool,
    /// DTS Express (LBR, core-less) (format policy).
    #[serde(default)]
    pub dts_express: bool,
}

impl AudioInfo {
    /// The encoder's padding at the end that the container declares: the
    /// frames' length (`index_samples`) minus the declared length and
    /// priming, when that is more than 0 and less than one frame.
    pub fn end_padding(&self, index_samples: u64, frame_samples: u32) -> u64 {
        let Some(d) = self.declared_samples else {
            return 0;
        };
        let p = self.initial_padding.unwrap_or(0) as u64;
        let e = index_samples.saturating_sub(d + p);
        if e < frame_samples as u64 { e } else { 0 }
    }

    /// The decoder lead (stream samples the decode lacks at its **start**)
    /// from the frames' length and the decoded length (both in the
    /// stream's samples). Samples missing because the container declares
    /// them as end padding (newer ffmpeg leaves them out) are not a lead.
    pub fn decoder_lead(&self, index_samples: u64, frame_samples: u32, decoded: f64) -> f64 {
        let gap = index_samples as f64 - decoded;
        let end = self.end_padding(index_samples, frame_samples) as f64;
        if end > 0.0 && gap >= end - 2.0 {
            gap - end
        } else {
            gap
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    /// ffprobe stream index (`-map 0:<index>`).
    pub index: u32,
    pub kind: StreamKind,
    /// ffprobe codec name (`aac`, `hevc`, `ass`, …).
    pub codec: String,
    pub codec_long: Option<String>,
    pub profile: Option<String>,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub fps: Option<Rational>,
    pub start_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    /// Frame/packet count from container statistics tags, if any.
    pub frame_count: Option<u64>,
    /// mkvmerge track id (== mkvextract track id).
    pub mkv_track_id: Option<u32>,
    pub mkv_codec_id: Option<String>,
    pub audio: Option<AudioInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// ffprobe `format_name` (e.g. `matroska,webm`, `aac`).
    pub container: String,
    /// mkvmerge container type (e.g. `Matroska`), if mkvmerge recognised it.
    pub mkv_container: Option<String>,
    pub duration_secs: Option<f64>,
    pub size: u64,
    pub bit_rate: Option<u64>,
    pub title: Option<String>,
    pub streams: Vec<StreamInfo>,
    /// Warnings/errors reported by mkvmerge -J.
    pub mkv_warnings: Vec<String>,
}

impl SourceInfo {
    pub fn is_matroska(&self) -> bool {
        self.container.contains("matroska") || self.mkv_container.as_deref() == Some("Matroska")
    }

    pub fn stream(&self, index: u32) -> Option<&StreamInfo> {
        self.streams.iter().find(|s| s.index == index)
    }

    pub fn audio_streams(&self) -> impl Iterator<Item = &StreamInfo> {
        self.streams.iter().filter(|s| s.kind == StreamKind::Audio)
    }

    pub fn video(&self) -> Option<&StreamInfo> {
        self.streams.iter().find(|s| s.kind == StreamKind::Video)
    }
}

/// A probed input file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub path: PathBuf,
    pub hash: InputHash,
    pub info: SourceInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rationals() {
        assert_eq!(
            Rational::parse("24000/1001"),
            Some(Rational::new(24000, 1001))
        );
        assert_eq!(Rational::parse("25"), Some(Rational::new(25, 1)));
        assert_eq!(Rational::parse("0/0"), None);
        assert_eq!(Rational::new(24000, 1001).to_string(), "24000/1001");
    }

    #[test]
    fn codecs() {
        assert_eq!(
            AudioCodec::from_ffprobe("eac3", Some("Dolby Digital Plus + Dolby Atmos")),
            AudioCodec::Eac3 { joc: true }
        );
        assert_eq!(
            AudioCodec::from_ffprobe("dts", Some("DTS-HD MA")),
            AudioCodec::Dts {
                hd: Some("DTS-HD MA".into())
            }
        );
        assert_eq!(
            AudioCodec::from_ffprobe("dts", Some("DTS")),
            AudioCodec::Dts { hd: None }
        );
        assert_eq!(AudioCodec::from_ffprobe("pcm_s24le", None), AudioCodec::Pcm);
        assert_eq!(
            AudioCodec::from_ffprobe("aac", Some("LC")).es_format(),
            Some(("aac", "adts"))
        );
    }
}
