//! Encode parameters measured from the source stream: codec, profile, rate, channels, bitrate, mode, dialnorm.

use bitstream::{Codec, FrameHeader, FrameIndex};
use serde::{Deserialize, Serialize};

use crate::error::EncodeError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetCodec {
    Aac,
    Ac3,
    Eac3,
    Dts,
}

impl TargetCodec {
    pub fn bitstream(self) -> Codec {
        match self {
            TargetCodec::Aac => Codec::Aac,
            TargetCodec::Ac3 => Codec::Ac3,
            TargetCodec::Eac3 => Codec::Eac3,
            TargetCodec::Dts => Codec::Dts,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            TargetCodec::Aac => "aac",
            TargetCodec::Ac3 => "ac3",
            TargetCodec::Eac3 => "ec3",
            TargetCodec::Dts => "dts",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodeParams {
    pub codec: TargetCodec,
    /// MPEG-4 audio object type for AAC (2 = LC, 5 = HE).
    pub aac_object_type: Option<u8>,
    pub sample_rate: u32,
    pub channels: u16,
    /// Source bitrate: nominal (AC3/DTS header) or measured (AAC/E-AC3).
    pub bitrate_kbps: u32,
    /// Measured average bitrate (bits / duration), kbps.
    pub measured_kbps: f64,
    /// VBR source (ADTS `buffer_fullness = 0x7FF`).
    pub vbr: bool,
    /// Dialnorm in dB (negative), AC3/E-AC3.
    pub dialnorm_db: Option<i8>,
    pub frame_samples: u32,
    /// qaac true VBR quality (0–127) for full AAC re-encodes, calibrated to
    /// the source bitrate (uploaders use TVBR 73–127). `None` = CVBR /
    /// CBR at `bitrate_kbps` (patches follow the source mode).
    #[serde(default)]
    pub tvbr: Option<u8>,
}

impl EncodeParams {
    /// Stable text for cache keys.
    pub fn key(&self) -> String {
        format!(
            "{:?}-aot{:?}-{}-{}ch-{}k-{}-dn{:?}-n{}",
            self.codec,
            self.aac_object_type,
            self.sample_rate,
            self.channels,
            self.bitrate_kbps,
            match self.tvbr {
                Some(q) => format!("tvbr{q}"),
                None => if self.vbr { "vbr" } else { "cbr" }.to_string(),
            },
            self.dialnorm_db,
            self.frame_samples
        )
    }

    /// Measures the parameters of an indexed stream.
    pub fn from_index(index: &FrameIndex) -> Result<Self, EncodeError> {
        let first = index
            .units
            .first()
            .ok_or_else(|| EncodeError::Unsupported("empty stream".into()))?;
        let frame_samples = index
            .unit_samples()
            .ok_or_else(|| EncodeError::Unsupported("variable unit length".into()))?;
        let bytes: u64 = index.units.iter().map(|u| u.size as u64).sum();
        let dur = index.duration_secs().max(1e-9);
        let measured_kbps = bytes as f64 * 8.0 / dur / 1000.0;
        let h = &index.unit_frames(0)[0].header;
        let rate = first.sample_rate;
        let p = match h {
            FrameHeader::Adts(a) => {
                let vbr = index.frames.iter().all(|f| match &f.header {
                    FrameHeader::Adts(x) => x.buffer_fullness == 0x7FF,
                    _ => false,
                });
                let channels = match a.channel_config {
                    0 => {
                        return Err(EncodeError::Unsupported(
                            "ADTS channel_config 0 (PCE) is not supported".into(),
                        ));
                    }
                    7 => 8,
                    c => c as u16,
                };
                EncodeParams {
                    codec: TargetCodec::Aac,
                    aac_object_type: Some(a.object_type()),
                    sample_rate: rate,
                    channels,
                    bitrate_kbps: measured_kbps.round() as u32,
                    measured_kbps,
                    vbr,
                    dialnorm_db: None,
                    frame_samples,
                    tvbr: None,
                }
            }
            FrameHeader::Ac3(a) => EncodeParams {
                codec: TargetCodec::Ac3,
                aac_object_type: None,
                sample_rate: rate,
                channels: acmod_channels(a.acmod) + a.lfeon as u16,
                bitrate_kbps: a.bitrate_kbps,
                measured_kbps,
                vbr: false,
                dialnorm_db: Some(-(a.dialnorm.max(1) as i8)),
                frame_samples,
                tvbr: None,
            },
            FrameHeader::Eac3(e) => EncodeParams {
                codec: TargetCodec::Eac3,
                aac_object_type: None,
                sample_rate: rate,
                channels: acmod_channels(e.acmod) + e.lfeon as u16,
                bitrate_kbps: measured_kbps.round() as u32,
                measured_kbps,
                vbr: false,
                dialnorm_db: Some(-(e.dialnorm.max(1) as i8)),
                frame_samples,
                tvbr: None,
            },
            FrameHeader::DtsCore(d) => EncodeParams {
                codec: TargetCodec::Dts,
                aac_object_type: None,
                sample_rate: rate,
                channels: d.channels() as u16,
                bitrate_kbps: measured_kbps.round() as u32,
                measured_kbps,
                vbr: false,
                dialnorm_db: None,
                frame_samples: frame_samples.max(d.nblks as u32 * 32),
                tvbr: None,
            },
            FrameHeader::DtsExss(_) => {
                return Err(EncodeError::Unsupported("DTS without core".into()));
            }
        };
        Ok(p)
    }
}

/// Full-bandwidth channels of an AC3 `acmod`.
pub fn acmod_channels(acmod: u8) -> u16 {
    [2, 1, 2, 3, 3, 4, 4, 5][(acmod & 7) as usize]
}
