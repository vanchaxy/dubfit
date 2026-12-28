//! The retime output codec table.
//!
//! | Source | Output |
//! |---|---|
//! | AC3 | DD at the source bitrate |
//! | E-AC3 | DDP at the source bitrate (JOC objects are lost: flagged) |
//! | DTS | DDP: 5.1+ @ 1024, 2.0 @ 256, 1.0 @ 192 |
//! | AAC 1.0/2.0 | AAC via qaac at the source bitrate tier |
//! | AAC > 2.0 | DDP @ 1024 (AAC > 2.0 is allowed only untouched) |
//! | FLAC/PCM 1.0/2.0 | FLAC |
//! | FLAC/PCM/TrueHD > 2.0 | TrueHD **plus** an AC3/E-AC3 compatibility track |
//!
//! Lossy outputs below 192 kbps are raised to 192; a bitrate the encoder
//! does not offer is raised to the next one it does.

use probe::AudioCodec;
use serde::{Deserialize, Serialize};

use crate::error::FpsError;

/// What the retime path knows about the source dub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceDesc {
    pub codec: AudioCodec,
    pub channels: u16,
    pub sample_rate: u32,
    /// Nominal or measured bitrate.
    pub bitrate_kbps: Option<u32>,
    /// AC3/E-AC3 dialnorm (dB, negative).
    pub dialnorm_db: Option<i8>,
    /// AAC object type (2 LC, 5 HE).
    pub aac_object_type: Option<u8>,
    pub vbr: bool,
}

impl SourceDesc {
    pub fn is_lossless(&self) -> bool {
        matches!(
            self.codec,
            AudioCodec::Flac | AudioCodec::Pcm | AudioCodec::TrueHd
        ) || matches!(&self.codec, AudioCodec::Dts { hd: Some(h) } if h.contains("MA"))
    }

    /// Short description (`AAC 2.0 212 kbps`).
    pub fn describe(&self) -> String {
        format!(
            "{} {} {}",
            codec_label(&self.codec),
            channel_label(self.channels),
            self.bitrate_kbps
                .map(|b| format!("{b} kbps"))
                .unwrap_or_else(|| "?".into())
        )
    }
}

/// `2.0`, `5.1`, … for a channel count (LFE assumed from 3 channels up
/// except 3.0/4.0 layouts, which are rare for dubs).
pub fn channel_label(ch: u16) -> String {
    match ch {
        1 => "1.0".into(),
        2 => "2.0".into(),
        3 => "2.1".into(),
        6 => "5.1".into(),
        7 => "6.1".into(),
        8 => "7.1".into(),
        n => format!("{n}.0"),
    }
}

pub fn codec_label(c: &AudioCodec) -> String {
    match c {
        AudioCodec::Ac3 => "AC-3".into(),
        AudioCodec::Eac3 { joc: true } => "E-AC-3 JOC".into(),
        AudioCodec::Eac3 { .. } => "E-AC-3".into(),
        AudioCodec::Dts { hd: Some(h) } => h.clone(),
        AudioCodec::Dts { hd: None } => "DTS".into(),
        AudioCodec::Aac { profile } => {
            if profile.as_deref().is_some_and(|p| p.contains("HE")) {
                "HE-AAC".into()
            } else {
                "AAC".into()
            }
        }
        AudioCodec::TrueHd => "TrueHD".into(),
        AudioCodec::Flac => "FLAC".into(),
        AudioCodec::Pcm => "PCM".into(),
        AudioCodec::Opus => "Opus".into(),
        AudioCodec::Other { name } => name.clone(),
    }
}

/// Retime output codecs (pages/4 §5.1 allowed set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutCodec {
    Dd,
    Ddp,
    Aac,
    Flac,
    TrueHd,
}

impl OutCodec {
    /// Track-title format (pages/40).
    pub fn title_format(self) -> &'static str {
        match self {
            OutCodec::Dd => "AC-3",
            OutCodec::Ddp => "E-AC-3",
            OutCodec::Aac => "AAC",
            OutCodec::Flac => "FLAC",
            OutCodec::TrueHd => "TrueHD",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutCodec::Dd => "ac3",
            OutCodec::Ddp => "ec3",
            OutCodec::Aac => "aac",
            OutCodec::Flac => "flac",
            OutCodec::TrueHd => "thd",
        }
    }

    pub fn is_lossless(self) -> bool {
        matches!(self, OutCodec::Flac | OutCodec::TrueHd)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Main,
    /// AC3/E-AC3 compatibility track for a TrueHD main (pages/4 §5.4.4).
    Compatibility,
}

/// One output track of the retime encode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputTarget {
    pub role: Role,
    pub codec: OutCodec,
    pub channels: u16,
    pub sample_rate: u32,
    /// None for lossless.
    pub bitrate_kbps: Option<u32>,
    /// Dialnorm passed to DEE (source value; the clip guard adjusts it).
    pub dialnorm_db: Option<i8>,
    /// AAC: constrained VBR like the source.
    pub vbr: bool,
    pub aac_object_type: Option<u8>,
    /// Why this codec/bitrate (the table row).
    pub reason: String,
}

/// DD bitrates DEE 6.7 offers (kbps; `dee_ddp_encoder --morehelp data-rate`),
/// from 128 up. DEE also lists 272, which is no AC3 bitrate code, so it is
/// left out. 5.1 needs at least 224.
pub const DD_RATES: [u32; 11] = [128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640];
/// DDP bitrates DEE 6.7 offers (kbps, same source), from 128 up.
pub const DDP_RATES: [u32; 33] = [
    128, 144, 160, 176, 192, 200, 208, 216, 224, 232, 240, 248, 256, 272, 288, 304, 320, 336, 352,
    368, 384, 400, 448, 512, 576, 640, 704, 768, 832, 896, 960, 1008, 1024,
];

/// The rutracker floor for lossy outputs.
pub const MIN_LOSSY_KBPS: u32 = 192;

/// The smallest offered rate ≥ `kbps` (the largest when none is).
pub fn snap_up(kbps: u32, rates: &[u32]) -> u32 {
    rates
        .iter()
        .copied()
        .find(|&r| r >= kbps)
        .unwrap_or(*rates.last().expect("rate table"))
}

/// Output plan for a source: the main track and, for TrueHD, the
/// compatibility track; plus notes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputChoice {
    pub main: OutputTarget,
    pub compat: Option<OutputTarget>,
    pub notes: Vec<String>,
}

/// The retime output codec table.
pub fn choose_output(src: &SourceDesc) -> Result<OutputChoice, FpsError> {
    let ch = src.channels;
    let mut notes = Vec::new();
    let lossy = |kbps: Option<u32>, rates: &[u32], notes: &mut Vec<String>| -> u32 {
        let k = kbps.unwrap_or(MIN_LOSSY_KBPS);
        if k < MIN_LOSSY_KBPS {
            notes.push(format!(
                "source {k} kbps is below {MIN_LOSSY_KBPS}: raised to {MIN_LOSSY_KBPS} (rutracker)"
            ));
        }
        let want = k.max(MIN_LOSSY_KBPS);
        let r = snap_up(want, rates);
        if r != want {
            notes.push(format!(
                "{want} kbps is not offered: next one above, {r} kbps"
            ));
        }
        r
    };
    let target = |codec, kbps, reason: &str| OutputTarget {
        role: Role::Main,
        codec,
        channels: ch,
        sample_rate: src.sample_rate,
        bitrate_kbps: kbps,
        dialnorm_db: src.dialnorm_db,
        vbr: false,
        aac_object_type: None,
        reason: reason.into(),
    };
    let compat = |notes: &mut Vec<String>| {
        let (codec, kbps) = if ch > 6 {
            (OutCodec::Ddp, 1024)
        } else {
            (OutCodec::Dd, 640)
        };
        notes.push(format!(
            "TrueHD needs an AC3/E-AC3 compatibility track (pages/4 §5.4.4): {} {} kbps",
            codec.title_format(),
            kbps
        ));
        OutputTarget {
            role: Role::Compatibility,
            codec,
            channels: ch,
            sample_rate: src.sample_rate,
            bitrate_kbps: Some(kbps),
            // A lossless source has no dialnorm: −31 = no attenuation.
            dialnorm_db: Some(-31),
            vbr: false,
            aac_object_type: None,
            reason: "compatibility track for TrueHD (pages/4 §5.4.4)".into(),
        }
    };
    let choice = match &src.codec {
        AudioCodec::Ac3 => {
            let k = lossy(src.bitrate_kbps, &DD_RATES, &mut notes);
            OutputChoice {
                main: target(OutCodec::Dd, Some(k), "AC3 → DD at the source bitrate"),
                compat: None,
                notes,
            }
        }
        AudioCodec::Eac3 { joc } => {
            if *joc {
                notes.push(
                    "E-AC3 JOC (Atmos) source: the retimed DDP is plain channel-based; \
                     the objects are lost"
                        .into(),
                );
            }
            let k = lossy(src.bitrate_kbps, &DDP_RATES, &mut notes);
            OutputChoice {
                main: target(OutCodec::Ddp, Some(k), "E-AC3 → DDP at the source bitrate"),
                compat: None,
                notes,
            }
        }
        AudioCodec::Dts { .. } => {
            let k = match ch {
                1 => 192,
                2 => 256,
                _ => 1024,
            };
            let mut t = target(
                OutCodec::Ddp,
                Some(k),
                "DTS → DDP: 5.1 @ 1024, 2.0 @ 256, 1.0 @ 192",
            );
            // DTS carries no dialnorm; −31 keeps the playback level.
            t.dialnorm_db = Some(-31);
            OutputChoice {
                main: t,
                compat: None,
                notes,
            }
        }
        AudioCodec::Aac { .. } if ch <= 2 => {
            let k0 = src.bitrate_kbps.unwrap_or(MIN_LOSSY_KBPS);
            if k0 < MIN_LOSSY_KBPS {
                notes.push(format!(
                    "source {k0} kbps is below {MIN_LOSSY_KBPS}: raised to {MIN_LOSSY_KBPS} (rutracker)"
                ));
            }
            // qaac picks its nearest tier for the requested rate.
            let k = k0.clamp(MIN_LOSSY_KBPS, 320);
            let mut t = target(
                OutCodec::Aac,
                Some(k),
                "AAC 1.0/2.0 → AAC via qaac at the source tier",
            );
            t.vbr = src.vbr;
            t.aac_object_type = src.aac_object_type.or(Some(2));
            OutputChoice {
                main: t,
                compat: None,
                notes,
            }
        }
        AudioCodec::Aac { .. } => {
            notes.push(
                "AAC above 2.0 is allowed only untouched (pages/4 §5.1); a retime is not: DDP"
                    .into(),
            );
            let mut t = target(OutCodec::Ddp, Some(1024), "multichannel AAC → DDP 1024");
            t.dialnorm_db = Some(-31);
            OutputChoice {
                main: t,
                compat: None,
                notes,
            }
        }
        AudioCodec::Flac | AudioCodec::Pcm if ch <= 2 => OutputChoice {
            main: target(OutCodec::Flac, None, "FLAC/PCM 1.0/2.0 → FLAC"),
            compat: None,
            notes,
        },
        AudioCodec::Flac | AudioCodec::Pcm | AudioCodec::TrueHd => {
            notes.push("multichannel FLAC is forbidden (pages/4 §5.1): TrueHD (lossless)".into());
            let c = compat(&mut notes);
            OutputChoice {
                main: target(
                    OutCodec::TrueHd,
                    None,
                    "multichannel lossless → TrueHD + compatibility track",
                ),
                compat: Some(c),
                notes,
            }
        }
        c => {
            return Err(FpsError::Unsupported(format!(
                "no retime output rule for {}",
                codec_label(c)
            )));
        }
    };
    Ok(choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(codec: AudioCodec, ch: u16, kbps: Option<u32>) -> SourceDesc {
        SourceDesc {
            codec,
            channels: ch,
            sample_rate: 48000,
            bitrate_kbps: kbps,
            dialnorm_db: Some(-27),
            aac_object_type: None,
            vbr: true,
        }
    }

    #[test]
    fn table() {
        let c = choose_output(&src(AudioCodec::Ac3, 6, Some(448))).unwrap();
        assert_eq!(
            (c.main.codec, c.main.bitrate_kbps),
            (OutCodec::Dd, Some(448))
        );
        let c = choose_output(&src(AudioCodec::Ac3, 2, Some(128))).unwrap();
        assert_eq!(c.main.bitrate_kbps, Some(192));
        let c = choose_output(&src(AudioCodec::Eac3 { joc: true }, 6, Some(768))).unwrap();
        assert_eq!(
            (c.main.codec, c.main.bitrate_kbps),
            (OutCodec::Ddp, Some(768))
        );
        assert!(c.notes[0].contains("objects"));
        let dts = AudioCodec::Dts {
            hd: Some("DTS-HD MA".into()),
        };
        for (ch, k) in [(6, 1024), (2, 256), (1, 192), (8, 1024)] {
            let c = choose_output(&src(dts.clone(), ch, Some(1509))).unwrap();
            assert_eq!(
                (c.main.codec, c.main.bitrate_kbps),
                (OutCodec::Ddp, Some(k))
            );
            assert_eq!(c.main.dialnorm_db, Some(-31));
        }
        let aac = AudioCodec::Aac {
            profile: Some("LC".into()),
        };
        let c = choose_output(&src(aac.clone(), 2, Some(212))).unwrap();
        assert_eq!(
            (c.main.codec, c.main.bitrate_kbps),
            (OutCodec::Aac, Some(212))
        );
        assert!(c.main.vbr);
        let c = choose_output(&src(aac.clone(), 2, Some(128))).unwrap();
        assert_eq!(c.main.bitrate_kbps, Some(192));
        let c = choose_output(&src(aac, 6, Some(384))).unwrap();
        assert_eq!(
            (c.main.codec, c.main.bitrate_kbps),
            (OutCodec::Ddp, Some(1024))
        );
        let c = choose_output(&src(AudioCodec::Flac, 2, None)).unwrap();
        assert_eq!(c.main.codec, OutCodec::Flac);
        assert!(c.compat.is_none());
        for codec in [AudioCodec::Flac, AudioCodec::Pcm, AudioCodec::TrueHd] {
            let c = choose_output(&src(codec, 6, None)).unwrap();
            assert_eq!(c.main.codec, OutCodec::TrueHd);
            let k = c.compat.unwrap();
            assert_eq!((k.codec, k.bitrate_kbps), (OutCodec::Dd, Some(640)));
        }
        let c = choose_output(&src(AudioCodec::Pcm, 8, None)).unwrap();
        assert_eq!(c.compat.unwrap().codec, OutCodec::Ddp);
        assert!(choose_output(&src(AudioCodec::Opus, 2, Some(128))).is_err());
    }

    #[test]
    fn snapping() {
        assert_eq!(snap_up(200, &DD_RATES), 224);
        assert_eq!(snap_up(700, &DD_RATES), 640);
        assert_eq!(snap_up(1024, &DDP_RATES), 1024);
    }
}
