//! AAC ADTS header (ISO/IEC 14496-3 §1.A.2.2, 13818-7 §6.2).

use crate::bits::BitReader;
use crate::error::HeaderError;
use crate::params::{ParamClass, UnitParams};

/// sampling_frequency_index → Hz (0 = reserved).
const SAMPLE_RATES: [u32; 16] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350, 0, 0,
    0,
];

/// ADTS frame header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdtsHeader {
    /// ID: 0 = MPEG-4, 1 = MPEG-2.
    pub mpeg2: bool,
    pub protection_absent: bool,
    /// `profile_ObjectType` (2 bits); audio object type = value + 1
    /// (1 = LC for MPEG-4: AOT 2).
    pub profile: u8,
    pub sf_index: u8,
    pub private_bit: bool,
    pub channel_config: u8,
    pub original: bool,
    pub home: bool,
    /// aac_frame_length: whole frame including the header.
    pub frame_length: u32,
    pub buffer_fullness: u16,
    /// number_of_raw_data_blocks_in_frame + 1.
    pub raw_blocks: u8,
    pub crc: Option<u16>,
}

impl AdtsHeader {
    pub fn header_len(&self) -> u32 {
        if self.protection_absent { 7 } else { 9 }
    }

    pub fn sample_rate(&self) -> u32 {
        SAMPLE_RATES[self.sf_index as usize]
    }

    /// Samples at the AAC core rate (1024 per raw data block). SBR (HE-AAC)
    /// decoders output twice this at twice the rate, which ADTS can't signal.
    pub fn samples(&self) -> u32 {
        1024 * self.raw_blocks as u32
    }

    /// MPEG-4 Audio Object Type (2 = AAC LC).
    pub fn object_type(&self) -> u8 {
        self.profile + 1
    }

    pub(crate) fn add_params(&self, p: &mut UnitParams) {
        use ParamClass::{Hard, Soft};
        p.push(0, "profile", self.profile.into(), Hard);
        p.push(0, "sf_index", self.sf_index.into(), Hard);
        p.push(0, "channel_config", self.channel_config.into(), Hard);
        p.push(0, "raw_blocks", self.raw_blocks.into(), Hard);
        p.push(0, "mpeg2", self.mpeg2.into(), Soft);
        p.push(0, "protection_absent", self.protection_absent.into(), Soft);
    }
}

pub fn is_sync(data: &[u8]) -> bool {
    data.len() >= 2 && data[0] == 0xFF && (data[1] & 0xF6) == 0xF0
}

/// Parses an ADTS header at the start of `data`.
pub fn parse(data: &[u8]) -> Result<AdtsHeader, HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(12)? != 0xFFF {
        return Err(HeaderError::NoSync);
    }
    let mpeg2 = r.read_bool()?;
    let layer = r.read(2)?;
    if layer != 0 {
        return Err(HeaderError::Invalid {
            field: "layer",
            value: layer,
        });
    }
    let protection_absent = r.read_bool()?;
    let profile = r.read(2)? as u8;
    let sf_index = r.read(4)? as u8;
    if SAMPLE_RATES[sf_index as usize] == 0 {
        return Err(HeaderError::Invalid {
            field: "sampling_frequency_index",
            value: sf_index as u32,
        });
    }
    let private_bit = r.read_bool()?;
    let channel_config = r.read(3)? as u8;
    let original = r.read_bool()?;
    let home = r.read_bool()?;
    r.skip(2)?; // copyright_identification_bit / _start
    let frame_length = r.read(13)?;
    let buffer_fullness = r.read(11)? as u16;
    let raw_blocks = r.read(2)? as u8 + 1;
    let crc = if protection_absent {
        None
    } else {
        Some(r.read(16)? as u16)
    };
    let hl = if protection_absent { 7 } else { 9 };
    if frame_length <= hl {
        return Err(HeaderError::Invalid {
            field: "aac_frame_length",
            value: frame_length,
        });
    }
    Ok(AdtsHeader {
        mpeg2,
        protection_absent,
        profile,
        sf_index,
        private_bit,
        channel_config,
        original,
        home,
        frame_length,
        buffer_fullness,
        raw_blocks,
        crc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fixture_header() {
        // A typical ADTS header (AAC LC, 48 kHz, stereo).
        let h = parse(&[0xFF, 0xF1, 0x4C, 0x80, 0x3C, 0x3F, 0xFC]).unwrap();
        assert!(!h.mpeg2);
        assert!(h.protection_absent);
        assert_eq!(h.object_type(), 2);
        assert_eq!(h.sample_rate(), 48_000);
        assert_eq!(h.channel_config, 2);
        assert_eq!(h.frame_length, 0x1E1);
        assert_eq!(h.buffer_fullness, 0x7FF);
        assert_eq!(h.raw_blocks, 1);
    }
}
