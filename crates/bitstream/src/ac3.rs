//! AC3 (ATSC A/52 §5.4) and E-AC3 (A/52 Annex E §E.1.2) sync frame headers.
//!
//! Both syntaxes start with the 16-bit sync word 0x0B77 and carry `bsid` at
//! bit offset 40. `bsid` <= 10 selects the AC3 syntax (bsid 6 is the Annex D
//! alternate bit stream syntax), 11..=16 selects E-AC3.

use crate::bits::BitReader;
use crate::crc::{crc16_ansi, leading_crc_ansi};
use crate::error::HeaderError;
use crate::index::CrcStatus;
use crate::params::{ParamClass, UnitParams};

pub const SYNC: u16 = 0x0B77;

/// Samples per AC3 sync frame (6 audio blocks of 256 samples).
pub const AC3_FRAME_SAMPLES: u32 = 1536;

const AC3_BITRATES_KBPS: [u32; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];

/// AC3 frame size in bytes for `fscod` / `frmsizecod` (A/52 Table 5.18).
pub fn ac3_frame_size(fscod: u8, frmsizecod: u8) -> Option<u32> {
    let kbps = *AC3_BITRATES_KBPS.get((frmsizecod >> 1) as usize)?;
    let words = match fscod {
        0 => kbps * 2,
        // 44.1 kHz: floor(kbps * 1536 / 44.1 / 16), +1 word for odd codes.
        1 => kbps * 96_000 / 44_100 + (frmsizecod & 1) as u32,
        2 => kbps * 3,
        _ => return None,
    };
    Some(words * 2)
}

/// Downmix and mix-level metadata. All values are the raw bitstream codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MixLevels {
    /// AC3 `cmixlev` (2 bits).
    pub cmixlev: Option<u8>,
    /// AC3 `surmixlev` (2 bits).
    pub surmixlev: Option<u8>,
    /// Preferred stereo downmix mode (`dmixmod`).
    pub dmixmod: Option<u8>,
    pub ltrtcmixlev: Option<u8>,
    pub ltrtsurmixlev: Option<u8>,
    pub lorocmixlev: Option<u8>,
    pub lorosurmixlev: Option<u8>,
    /// E-AC3 `lfemixlevcod`.
    pub lfemixlevcod: Option<u8>,
}

/// AC3 sync frame header (syncinfo + bsi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ac3Header {
    pub crc1: u16,
    pub fscod: u8,
    pub frmsizecod: u8,
    pub sample_rate: u32,
    pub frame_size: u32,
    pub bitrate_kbps: u32,
    pub bsid: u8,
    pub bsmod: u8,
    pub acmod: u8,
    pub lfeon: bool,
    pub dsurmod: Option<u8>,
    pub mix: MixLevels,
    /// Dialogue normalisation code (1..=31 means -1..-31 dBFS; 0 is reserved
    /// and treated by decoders as -31).
    pub dialnorm: u8,
    /// Heavy-compression (RF mode) gain word, when present.
    pub compr: Option<u8>,
    pub langcod: Option<u8>,
    pub mixlevel: Option<u8>,
    pub roomtyp: Option<u8>,
    /// Second channel (1+1 mode) fields.
    pub dialnorm2: Option<u8>,
    pub compr2: Option<u8>,
    pub copyrightb: bool,
    pub origbs: bool,
    /// Annex D (`bsid` == 6) extended bsi 2.
    pub dsurexmod: Option<u8>,
    pub dheadphonmod: Option<u8>,
    pub adconvtyp: Option<u8>,
}

/// E-AC3 sync frame header (bsi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Eac3Header {
    /// 0 = independent, 1 = dependent, 2 = AC3 converted to E-AC3.
    pub strmtyp: u8,
    pub substreamid: u8,
    pub frame_size: u32,
    pub fscod: u8,
    pub fscod2: Option<u8>,
    pub sample_rate: u32,
    pub numblkscod: u8,
    pub numblks: u8,
    pub acmod: u8,
    pub lfeon: bool,
    pub bsid: u8,
    pub dialnorm: u8,
    pub compr: Option<u8>,
    pub dialnorm2: Option<u8>,
    pub compr2: Option<u8>,
    /// Custom channel map of a dependent substream.
    pub chanmap: Option<u16>,
    /// True if mixing metadata (`mixmdate`) is present in this frame.
    pub mixmdate: bool,
    pub mix: MixLevels,
    pub pgmscl: Option<u8>,
    pub extpgmscl: Option<u8>,
    pub mixdef: Option<u8>,
    /// True if informational metadata (`infomdate`) is present in this frame.
    pub infomdate: bool,
    pub bsmod: Option<u8>,
    pub copyrightb: Option<bool>,
    pub origbs: Option<bool>,
    pub dsurmod: Option<u8>,
    pub dheadphonmod: Option<u8>,
    pub dsurexmod: Option<u8>,
    pub mixlevel: Option<u8>,
    pub roomtyp: Option<u8>,
    pub adconvtyp: Option<u8>,
    pub sourcefscod: Option<u8>,
    pub convsync: Option<bool>,
    pub frmsizecod: Option<u8>,
    /// Joint object coding (Dolby Atmos) signalled via
    /// `flag_ec3_extension_type_a` in `addbsi`; value is the complexity index.
    pub joc_complexity: Option<u8>,
}

impl Eac3Header {
    /// Samples carried by this frame.
    pub fn samples(&self) -> u32 {
        self.numblks as u32 * 256
    }

    /// Bitrate in bits per second implied by the frame size.
    pub fn bitrate(&self) -> u32 {
        (self.frame_size as u64 * 8 * self.sample_rate as u64 / self.samples() as u64) as u32
    }
}

/// Either Dolby syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DolbyHeader {
    Ac3(Ac3Header),
    Eac3(Eac3Header),
}

impl DolbyHeader {
    pub fn frame_size(&self) -> u32 {
        match self {
            DolbyHeader::Ac3(h) => h.frame_size,
            DolbyHeader::Eac3(h) => h.frame_size,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        match self {
            DolbyHeader::Ac3(h) => h.sample_rate,
            DolbyHeader::Eac3(h) => h.sample_rate,
        }
    }

    pub fn samples(&self) -> u32 {
        match self {
            DolbyHeader::Ac3(_) => AC3_FRAME_SAMPLES,
            DolbyHeader::Eac3(h) => h.samples(),
        }
    }

    pub fn acmod(&self) -> u8 {
        match self {
            DolbyHeader::Ac3(h) => h.acmod,
            DolbyHeader::Eac3(h) => h.acmod,
        }
    }

    pub fn lfeon(&self) -> bool {
        match self {
            DolbyHeader::Ac3(h) => h.lfeon,
            DolbyHeader::Eac3(h) => h.lfeon,
        }
    }

    pub fn dialnorm(&self) -> u8 {
        match self {
            DolbyHeader::Ac3(h) => h.dialnorm,
            DolbyHeader::Eac3(h) => h.dialnorm,
        }
    }

    /// True if this frame begins a new access unit: any AC3 frame, or an
    /// independent (or converted) E-AC3 frame of substream 0.
    pub fn starts_unit(&self) -> bool {
        match self {
            DolbyHeader::Ac3(_) => true,
            DolbyHeader::Eac3(h) => h.strmtyp != 1 && h.substreamid == 0,
        }
    }

    pub(crate) fn add_params(&self, p: &mut UnitParams, slot: u8) {
        use ParamClass::{Hard, Soft};
        match self {
            DolbyHeader::Ac3(h) => {
                p.push(slot, "syntax", 0, Hard);
                p.push(slot, "sample_rate", h.sample_rate.into(), Hard);
                p.push(slot, "acmod", h.acmod.into(), Hard);
                p.push(slot, "lfeon", h.lfeon.into(), Hard);
                p.push(slot, "bsid", h.bsid.into(), Soft);
                p.push(slot, "bitrate_kbps", h.bitrate_kbps.into(), Soft);
                p.push(slot, "bsmod", h.bsmod.into(), Soft);
                p.push(slot, "dialnorm", h.dialnorm.into(), Soft);
                p.push_opt(slot, "dialnorm2", h.dialnorm2, Soft);
                p.push(slot, "compre", h.compr.is_some().into(), Soft);
                p.push_opt(slot, "dsurmod", h.dsurmod, Soft);
                p.push_opt(slot, "dsurexmod", h.dsurexmod, Soft);
                p.push_opt(slot, "dheadphonmod", h.dheadphonmod, Soft);
                add_mix(p, slot, &h.mix);
            }
            DolbyHeader::Eac3(h) => {
                p.push(slot, "syntax", 1, Hard);
                p.push(slot, "strmtyp", h.strmtyp.into(), Hard);
                p.push(slot, "substreamid", h.substreamid.into(), Hard);
                p.push(slot, "sample_rate", h.sample_rate.into(), Hard);
                p.push(slot, "numblks", h.numblks.into(), Hard);
                p.push(slot, "acmod", h.acmod.into(), Hard);
                p.push(slot, "lfeon", h.lfeon.into(), Hard);
                p.push_opt(slot, "chanmap", h.chanmap, Hard);
                p.push(slot, "bsid", h.bsid.into(), Soft);
                p.push(slot, "frame_size", h.frame_size.into(), Soft);
                p.push(slot, "dialnorm", h.dialnorm.into(), Soft);
                p.push_opt(slot, "dialnorm2", h.dialnorm2, Soft);
                p.push(slot, "compre", h.compr.is_some().into(), Soft);
                p.push_opt(slot, "bsmod", h.bsmod, Soft);
                p.push_opt(slot, "dsurmod", h.dsurmod, Soft);
                p.push_opt(slot, "dsurexmod", h.dsurexmod, Soft);
                p.push_opt(slot, "dheadphonmod", h.dheadphonmod, Soft);
                p.push_opt(slot, "joc_complexity", h.joc_complexity, Soft);
                add_mix(p, slot, &h.mix);
            }
        }
    }
}

fn add_mix(p: &mut UnitParams, slot: u8, m: &MixLevels) {
    use ParamClass::Soft;
    p.push_opt(slot, "cmixlev", m.cmixlev, Soft);
    p.push_opt(slot, "surmixlev", m.surmixlev, Soft);
    p.push_opt(slot, "dmixmod", m.dmixmod, Soft);
    p.push_opt(slot, "ltrtcmixlev", m.ltrtcmixlev, Soft);
    p.push_opt(slot, "ltrtsurmixlev", m.ltrtsurmixlev, Soft);
    p.push_opt(slot, "lorocmixlev", m.lorocmixlev, Soft);
    p.push_opt(slot, "lorosurmixlev", m.lorosurmixlev, Soft);
    p.push_opt(slot, "lfemixlevcod", m.lfemixlevcod, Soft);
}

/// Returns the frame size in bytes from the first 6 bytes, without a full
/// parse. Used by the scanner to locate the next sync word quickly.
pub fn peek_frame_size(data: &[u8]) -> Result<u32, HeaderError> {
    if data.len() < 6 {
        return Err(HeaderError::Truncated);
    }
    if u16::from_be_bytes([data[0], data[1]]) != SYNC {
        return Err(HeaderError::NoSync);
    }
    let bsid = data[5] >> 3;
    if bsid <= 10 {
        let fscod = data[4] >> 6;
        let frmsizecod = data[4] & 0x3F;
        if fscod == 3 {
            return Err(HeaderError::Invalid {
                field: "fscod",
                value: 3,
            });
        }
        ac3_frame_size(fscod, frmsizecod).ok_or(HeaderError::Invalid {
            field: "frmsizecod",
            value: frmsizecod as u32,
        })
    } else if bsid <= 16 {
        let frmsiz = (u32::from(data[2] & 0x07) << 8) | u32::from(data[3]);
        Ok((frmsiz + 1) * 2)
    } else {
        Err(HeaderError::Invalid {
            field: "bsid",
            value: bsid as u32,
        })
    }
}

/// Parses an AC3 or E-AC3 header. `data` must start at the sync word and
/// should contain the whole frame (the bsi may be up to ~100 bytes long).
pub fn parse(data: &[u8]) -> Result<DolbyHeader, HeaderError> {
    if data.len() < 6 {
        return Err(HeaderError::Truncated);
    }
    let bsid = data[5] >> 3;
    if bsid <= 10 {
        if bsid > 8 {
            return Err(HeaderError::Unsupported(
                "AC3 bsid 9/10 (half/quarter sample rate)",
            ));
        }
        parse_ac3(data).map(DolbyHeader::Ac3)
    } else if bsid <= 16 {
        parse_eac3(data).map(DolbyHeader::Eac3)
    } else {
        Err(HeaderError::Invalid {
            field: "bsid",
            value: bsid as u32,
        })
    }
}

fn parse_ac3(data: &[u8]) -> Result<Ac3Header, HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(16)? != SYNC as u32 {
        return Err(HeaderError::NoSync);
    }
    let crc1 = r.read(16)? as u16;
    let fscod = r.read(2)? as u8;
    let frmsizecod = r.read(6)? as u8;
    let sample_rate = match fscod {
        0 => 48_000,
        1 => 44_100,
        2 => 32_000,
        v => {
            return Err(HeaderError::Invalid {
                field: "fscod",
                value: v as u32,
            });
        }
    };
    let frame_size = ac3_frame_size(fscod, frmsizecod).ok_or(HeaderError::Invalid {
        field: "frmsizecod",
        value: frmsizecod as u32,
    })?;
    let bitrate_kbps = AC3_BITRATES_KBPS[(frmsizecod >> 1) as usize];
    let bsid = r.read(5)? as u8;
    let bsmod = r.read(3)? as u8;
    let acmod = r.read(3)? as u8;
    let mut mix = MixLevels::default();
    if (acmod & 1) != 0 && acmod != 1 {
        mix.cmixlev = Some(r.read(2)? as u8);
    }
    if (acmod & 4) != 0 {
        mix.surmixlev = Some(r.read(2)? as u8);
    }
    let dsurmod = r.read_if(acmod == 2, 2)?.map(|v| v as u8);
    let lfeon = r.read_bool()?;
    let dialnorm = r.read(5)? as u8;
    let compr = r.read_opt(8)?.map(|v| v as u8);
    let langcod = r.read_opt(8)?.map(|v| v as u8);
    let (mut mixlevel, mut roomtyp) = (None, None);
    if r.read_bool()? {
        mixlevel = Some(r.read(5)? as u8);
        roomtyp = Some(r.read(2)? as u8);
    }
    let (mut dialnorm2, mut compr2) = (None, None);
    if acmod == 0 {
        dialnorm2 = Some(r.read(5)? as u8);
        compr2 = r.read_opt(8)?.map(|v| v as u8);
        let _langcod2 = r.read_opt(8)?;
        if r.read_bool()? {
            r.skip(5 + 2)?;
        }
    }
    let copyrightb = r.read_bool()?;
    let origbs = r.read_bool()?;
    let (mut dsurexmod, mut dheadphonmod, mut adconvtyp) = (None, None, None);
    if bsid == 6 {
        // Annex D alternate bit stream syntax.
        if r.read_bool()? {
            mix.dmixmod = Some(r.read(2)? as u8);
            mix.ltrtcmixlev = Some(r.read(3)? as u8);
            mix.ltrtsurmixlev = Some(r.read(3)? as u8);
            mix.lorocmixlev = Some(r.read(3)? as u8);
            mix.lorosurmixlev = Some(r.read(3)? as u8);
        }
        if r.read_bool()? {
            dsurexmod = Some(r.read(2)? as u8);
            dheadphonmod = Some(r.read(2)? as u8);
            adconvtyp = Some(r.read(1)? as u8);
            r.skip(8 + 1)?; // xbsi2, encinfo
        }
    } else {
        // timecod1e / timecod2e
        if r.read_bool()? {
            r.skip(14)?;
        }
        if r.read_bool()? {
            r.skip(14)?;
        }
    }
    // addbsie / addbsil / addbsi: not needed (and not used by AC3 encoders).
    Ok(Ac3Header {
        crc1,
        fscod,
        frmsizecod,
        sample_rate,
        frame_size,
        bitrate_kbps,
        bsid,
        bsmod,
        acmod,
        lfeon,
        dsurmod,
        mix,
        dialnorm,
        compr,
        langcod,
        mixlevel,
        roomtyp,
        dialnorm2,
        compr2,
        copyrightb,
        origbs,
        dsurexmod,
        dheadphonmod,
        adconvtyp,
    })
}

fn parse_eac3(data: &[u8]) -> Result<Eac3Header, HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(16)? != SYNC as u32 {
        return Err(HeaderError::NoSync);
    }
    let strmtyp = r.read(2)? as u8;
    if strmtyp == 3 {
        return Err(HeaderError::Invalid {
            field: "strmtyp",
            value: 3,
        });
    }
    let substreamid = r.read(3)? as u8;
    let frame_size = (r.read(11)? + 1) * 2;
    let fscod = r.read(2)? as u8;
    let (fscod2, numblkscod, sample_rate) = if fscod == 3 {
        let fscod2 = r.read(2)? as u8;
        let sr = match fscod2 {
            0 => 24_000,
            1 => 22_050,
            2 => 16_000,
            v => {
                return Err(HeaderError::Invalid {
                    field: "fscod2",
                    value: v as u32,
                });
            }
        };
        (Some(fscod2), 3u8, sr)
    } else {
        let sr = [48_000, 44_100, 32_000][fscod as usize];
        (None, r.read(2)? as u8, sr)
    };
    let numblks = [1u8, 2, 3, 6][numblkscod as usize];
    let acmod = r.read(3)? as u8;
    let lfeon = r.read_bool()?;
    let bsid = r.read(5)? as u8;
    let dialnorm = r.read(5)? as u8;
    let compr = r.read_opt(8)?.map(|v| v as u8);
    let (mut dialnorm2, mut compr2) = (None, None);
    if acmod == 0 {
        dialnorm2 = Some(r.read(5)? as u8);
        compr2 = r.read_opt(8)?.map(|v| v as u8);
    }
    let chanmap = if strmtyp == 1 {
        r.read_opt(16)?.map(|v| v as u16)
    } else {
        None
    };
    let mut mix = MixLevels::default();
    let (mut pgmscl, mut extpgmscl, mut mixdef) = (None, None, None);
    let mixmdate = r.read_bool()?;
    if mixmdate {
        if acmod > 2 {
            mix.dmixmod = Some(r.read(2)? as u8);
        }
        if (acmod & 1) != 0 && acmod > 2 {
            mix.ltrtcmixlev = Some(r.read(3)? as u8);
            mix.lorocmixlev = Some(r.read(3)? as u8);
        }
        if (acmod & 4) != 0 {
            mix.ltrtsurmixlev = Some(r.read(3)? as u8);
            mix.lorosurmixlev = Some(r.read(3)? as u8);
        }
        if lfeon {
            mix.lfemixlevcod = r.read_opt(5)?.map(|v| v as u8);
        }
        if strmtyp == 0 {
            pgmscl = r.read_opt(6)?.map(|v| v as u8);
            if acmod == 0 {
                let _pgmscl2 = r.read_opt(6)?;
            }
            extpgmscl = r.read_opt(6)?.map(|v| v as u8);
            let md = r.read(2)? as u8;
            mixdef = Some(md);
            match md {
                1 => r.skip(1 + 1 + 3)?, // premixcmpsel, drcsrc, premixcmpscl
                2 => r.skip(12)?,
                3 => {
                    let mixdeflen = r.read(5)? as usize;
                    r.skip(8 * (mixdeflen + 2))?;
                }
                _ => {}
            }
            if acmod < 2 {
                if r.read_bool()? {
                    r.skip(8 + 6)?; // panmean, paninfo
                }
                if acmod == 0 && r.read_bool()? {
                    r.skip(8 + 6)?;
                }
            }
            if r.read_bool()? {
                // frmmixcfginfoe
                if numblkscod == 0 {
                    r.skip(5)?;
                } else {
                    for _ in 0..numblks {
                        if r.read_bool()? {
                            r.skip(5)?;
                        }
                    }
                }
            }
        }
    }
    let infomdate = r.read_bool()?;
    let (mut bsmod, mut copyrightb, mut origbs) = (None, None, None);
    let (mut dsurmod, mut dheadphonmod, mut dsurexmod) = (None, None, None);
    let (mut mixlevel, mut roomtyp, mut adconvtyp, mut sourcefscod) = (None, None, None, None);
    if infomdate {
        bsmod = Some(r.read(3)? as u8);
        copyrightb = Some(r.read_bool()?);
        origbs = Some(r.read_bool()?);
        if acmod == 2 {
            dsurmod = Some(r.read(2)? as u8);
            dheadphonmod = Some(r.read(2)? as u8);
        }
        if acmod >= 6 {
            dsurexmod = Some(r.read(2)? as u8);
        }
        if r.read_bool()? {
            mixlevel = Some(r.read(5)? as u8);
            roomtyp = Some(r.read(2)? as u8);
            adconvtyp = Some(r.read(1)? as u8);
        }
        if acmod == 0 && r.read_bool()? {
            r.skip(5 + 2 + 1)?;
        }
        if fscod < 3 {
            sourcefscod = Some(r.read(1)? as u8);
        }
    }
    let convsync = if strmtyp == 0 && numblkscod != 3 {
        Some(r.read_bool()?)
    } else {
        None
    };
    let mut frmsizecod = None;
    if strmtyp == 2 {
        let blkid = if numblkscod == 3 {
            true
        } else {
            r.read_bool()?
        };
        if blkid {
            frmsizecod = Some(r.read(6)? as u8);
        }
    }
    let mut joc_complexity = None;
    if r.read_bool()? {
        // addbsie
        let addbsil = r.read(6)? as usize;
        let first = r.read(8)?;
        if first & 1 == 1 && addbsil >= 1 {
            joc_complexity = Some(r.read(8)? as u8);
        }
    }
    Ok(Eac3Header {
        strmtyp,
        substreamid,
        frame_size,
        fscod,
        fscod2,
        sample_rate,
        numblkscod,
        numblks,
        acmod,
        lfeon,
        bsid,
        dialnorm,
        compr,
        dialnorm2,
        compr2,
        chanmap,
        mixmdate,
        mix,
        pgmscl,
        extpgmscl,
        mixdef,
        infomdate,
        bsmod,
        copyrightb,
        origbs,
        dsurmod,
        dheadphonmod,
        dsurexmod,
        mixlevel,
        roomtyp,
        adconvtyp,
        sourcefscod,
        convsync,
        frmsizecod,
        joc_complexity,
    })
}

/// Byte length of the region protected by AC3 `crc1` (the first 5/8 of the
/// frame, A/52 §7.10.1), counted from the start of the frame.
pub fn ac3_crc1_len(frame_size: usize) -> usize {
    let words = frame_size / 2;
    ((words >> 1) + (words >> 3)) * 2
}

/// Result of checking an AC3 frame's two CRCs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Crc {
    pub crc1_ok: bool,
    pub crc2_ok: bool,
}

/// Verifies the CRC(s) of one complete AC3 or E-AC3 frame.
pub fn verify_crc(frame: &[u8]) -> CrcStatus {
    if frame.len() < 8 {
        return CrcStatus::Mismatch;
    }
    let bsid = frame[5] >> 3;
    let ok = if bsid <= 10 {
        let c = verify_ac3_crcs(frame);
        c.crc1_ok && c.crc2_ok
    } else {
        // E-AC3: crc2 covers the whole frame except the sync word.
        crc16_ansi(&frame[2..]) == 0
    };
    if ok {
        CrcStatus::Ok
    } else {
        CrcStatus::Mismatch
    }
}

/// Checks AC3 `crc1` and `crc2` separately.
pub fn verify_ac3_crcs(frame: &[u8]) -> Ac3Crc {
    let n58 = ac3_crc1_len(frame.len());
    Ac3Crc {
        crc1_ok: crc16_ansi(&frame[2..n58]) == 0,
        crc2_ok: crc16_ansi(&frame[n58..]) == 0,
    }
}

/// Recomputes and writes the CRC word(s) of one complete AC3 or E-AC3
/// frame in place (after a header edit, for example). The `crcrsv` bit is
/// left untouched.
pub fn fix_crc(frame: &mut [u8]) -> Result<(), HeaderError> {
    let size = peek_frame_size(frame)? as usize;
    if frame.len() != size {
        return Err(HeaderError::Invalid {
            field: "frame length",
            value: frame.len() as u32,
        });
    }
    let bsid = frame[5] >> 3;
    if bsid <= 10 {
        let n58 = ac3_crc1_len(size);
        let crc1 = leading_crc_ansi(&frame[4..n58]);
        frame[2..4].copy_from_slice(&crc1.to_be_bytes());
        let crc2 = crc16_ansi(&frame[n58..size - 2]);
        frame[size - 2..].copy_from_slice(&crc2.to_be_bytes());
    } else {
        let crc2 = crc16_ansi(&frame[2..size - 2]);
        frame[size - 2..].copy_from_slice(&crc2.to_be_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_table() {
        // A/52 Table 5.18 spot checks (in 16-bit words * 2).
        assert_eq!(ac3_frame_size(0, 0), Some(128));
        assert_eq!(ac3_frame_size(1, 0), Some(138));
        assert_eq!(ac3_frame_size(1, 1), Some(140));
        assert_eq!(ac3_frame_size(2, 0), Some(192));
        assert_eq!(ac3_frame_size(0, 30), Some(1792)); // 448 kbps
        assert_eq!(ac3_frame_size(1, 30), Some(1950));
        assert_eq!(ac3_frame_size(1, 37), Some(2788)); // 640 kbps, 1394 words
        assert_eq!(ac3_frame_size(0, 36), Some(2560));
        assert_eq!(ac3_frame_size(2, 37), Some(3840));
        assert_eq!(ac3_frame_size(0, 38), None);
    }

    #[test]
    fn crc1_region() {
        // 448 kbps @ 48 kHz: 896 words, 5/8 = 448 + 112 = 560 words.
        assert_eq!(ac3_crc1_len(1792), 1120);
    }
}
