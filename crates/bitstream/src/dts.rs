//! DTS core frame header (ETSI TS 102 114 §5.3.1) and DTS-HD extension
//! substream header (§7.5).
//!
//! Only the 16-bit big-endian bitstream format is supported (what Blu-ray,
//! mkv and eac3to/ffmpeg use). 14-bit and little-endian packings are
//! detected and rejected with a clear error.

use crate::bits::BitReader;
use crate::crc::crc16_ccitt;
use crate::error::HeaderError;
use crate::index::CrcStatus;
use crate::params::{ParamClass, UnitParams};

pub const CORE_SYNC: u32 = 0x7FFE_8001;
pub const EXSS_SYNC: u32 = 0x6458_2025;
const CORE_SYNC_LE: u32 = 0xFE7F_0180;
const CORE_SYNC_14BE: u32 = 0x1FFF_E800;
const CORE_SYNC_14LE: u32 = 0xFF1F_00E8;

/// Asset sync words that may appear inside an extension substream.
const SYNC_XLL: u32 = 0x41A2_9547;
const SYNC_XBR: u32 = 0x655E_315E;
const SYNC_X96: u32 = 0x1D95_F262;
const SYNC_XXCH: u32 = 0x4700_4A03;
const SYNC_LBR: u32 = 0x0A80_1921;

/// SFREQ → sample rate (Table 5-5). 0 = invalid.
const SFREQ: [u32; 16] = [
    0, 8000, 16000, 32000, 0, 0, 11025, 22050, 44100, 0, 0, 12000, 24000, 48000, 0, 0,
];

/// RATE → nominal bit rate in bit/s (Table 5-7). 0 = open/variable/lossless.
const RATE: [u32; 32] = [
    32_000, 56_000, 64_000, 96_000, 112_000, 128_000, 192_000, 224_000, 256_000, 320_000, 384_000,
    448_000, 512_000, 576_000, 640_000, 768_000, 960_000, 1_024_000, 1_152_000, 1_280_000,
    1_344_000, 1_408_000, 1_411_200, 1_472_000, 1_536_000, 1_920_000, 2_048_000, 3_072_000,
    3_840_000, 0, 0, 0,
];

/// AMODE → number of primary channels (Table 5-4); 16..63 are user defined.
pub fn amode_channels(amode: u8) -> Option<u8> {
    const CH: [u8; 16] = [1, 2, 2, 2, 2, 3, 3, 4, 4, 5, 6, 6, 6, 7, 8, 8];
    CH.get(amode as usize).copied()
}

/// DTS core frame header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtsCoreHeader {
    /// FTYPE: true for a normal frame, false for a termination frame.
    pub normal_frame: bool,
    /// SHORT: deficit sample count + 1 (32 for normal frames).
    pub deficit_samples: u8,
    /// CPF: header CRC present.
    pub crc_present: bool,
    /// NBLKS (raw): number of PCM sample blocks − 1.
    pub nblks: u8,
    /// FSIZE (raw): primary frame byte size − 1.
    pub fsize: u16,
    pub amode: u8,
    pub sfreq: u8,
    pub rate: u8,
    pub dynf: bool,
    pub timef: bool,
    pub auxf: bool,
    pub hdcd: bool,
    pub ext_audio_id: u8,
    pub ext_audio: bool,
    pub aspf: bool,
    /// LFF: 0 none, 1 = 128x interpolated LFE, 2 = 64x interpolated LFE.
    pub lff: u8,
    pub hflag: bool,
    pub hcrc: Option<u16>,
    pub filts: bool,
    pub vernum: u8,
    pub chist: u8,
    pub pcmr: u8,
    pub sumf: bool,
    pub sums: bool,
    /// DIALNORM / DNG code (meaning depends on VERNUM).
    pub dialnorm: u8,
}

impl DtsCoreHeader {
    /// Bytes in the core frame (FSIZE + 1).
    pub fn frame_size(&self) -> u32 {
        self.fsize as u32 + 1
    }

    /// PCM samples per channel in the frame: (NBLKS + 1) × 32.
    pub fn samples(&self) -> u32 {
        (self.nblks as u32 + 1) * 32
    }

    pub fn sample_rate(&self) -> u32 {
        SFREQ[self.sfreq as usize]
    }

    /// Nominal bit rate from the RATE table (0 if open/variable/lossless).
    pub fn nominal_bitrate(&self) -> u32 {
        RATE[self.rate as usize]
    }

    pub fn channels(&self) -> u8 {
        amode_channels(self.amode).unwrap_or(0) + u8::from(self.lff != 0)
    }
}

/// Which kinds of DTS-HD assets a substream carries (found by scanning the
/// substream payload for the asset sync words).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExssAssets {
    /// Lossless (DTS-HD Master Audio).
    pub xll: bool,
    /// Extended bit rate (DTS-HD High Resolution).
    pub xbr: bool,
    pub x96: bool,
    pub xxch: bool,
    /// Low bit rate (DTS Express).
    pub lbr: bool,
}

impl ExssAssets {
    /// Union of two asset sets.
    pub fn union(self, o: ExssAssets) -> ExssAssets {
        ExssAssets {
            xll: self.xll | o.xll,
            xbr: self.xbr | o.xbr,
            x96: self.x96 | o.x96,
            xxch: self.xxch | o.xxch,
            lbr: self.lbr | o.lbr,
        }
    }

    /// Coarse DTS-HD profile name from the assets present.
    pub fn profile(&self) -> &'static str {
        if self.xll {
            "DTS-HD MA"
        } else if self.xbr || self.x96 {
            "DTS-HD HRA"
        } else if self.lbr {
            "DTS Express"
        } else {
            "DTS-HD"
        }
    }
}

/// DTS-HD extension substream header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtsExssHeader {
    pub user_defined: u8,
    /// nExtSSIndex (0..3).
    pub index: u8,
    pub wide_header: bool,
    /// Header size in bytes (nuExtSSHeaderSize + 1).
    pub header_size: u32,
    /// Substream size in bytes (nuExtSSFsize + 1).
    pub frame_size: u32,
    /// Static fields (`bStaticFieldsPresent`), if present in this frame.
    pub static_fields: Option<ExssStatic>,
    /// Size in bytes of each asset in this substream.
    pub asset_sizes: Vec<u32>,
    /// Static part of the first asset descriptor, if parsed.
    pub asset0: Option<ExssAssetInfo>,
    /// Asset sync words found in this substream's payload. An XLL frame may
    /// span several substreams, so a missing flag in one unit is normal;
    /// use [`crate::FrameIndex::dts_hd_profile`] for the stream profile.
    pub assets: ExssAssets,
    /// DTS Express (LBR): the header-type byte after the LBR sync word
    /// (1 = sync only, 2 = decoder init: an independent entry point).
    pub lbr_header: Option<u8>,
}

/// LBR header types (after the LBR sync word).
pub const LBR_HEADER_SYNC_ONLY: u8 = 1;
pub const LBR_HEADER_DECODER_INIT: u8 = 2;

impl DtsExssHeader {
    /// Samples of this substream at its asset's sample rate, from the
    /// static fields (`(nuExSSFrameDurationCode + 1) × 512` at the
    /// reference clock), if both are present.
    pub fn duration_samples(&self) -> Option<(u32, u32)> {
        let st = self.static_fields?;
        let rate = self.asset0?.max_sample_rate;
        let clock = [32_000u64, 44_100, 48_000].get(st.ref_clock_code as usize)?;
        let at_clock = (st.frame_duration_code as u64 + 1) * 512;
        Some(((at_clock * rate as u64 / clock) as u32, rate))
    }
}

/// Extension substream static fields (ETSI TS 102 114 §7.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExssStatic {
    pub ref_clock_code: u8,
    /// Substream duration = (code + 1) × 512 samples at the reference clock.
    pub frame_duration_code: u8,
    pub num_presentations: u8,
    pub num_assets: u8,
}

/// Static fields of an asset descriptor (§7.5.5), first asset only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExssAssetInfo {
    pub asset_index: u8,
    /// nuBitResolution + 1.
    pub bit_resolution: u8,
    pub max_sample_rate: u32,
    /// nuTotalNumChs + 1.
    pub channels: u16,
}

/// nuMaxSampleRate → Hz (Table 7-8).
const EXSS_SAMPLE_RATES: [u32; 16] = [
    8000, 16000, 32000, 64000, 128000, 22050, 44100, 88200, 176400, 352800, 12000, 24000, 48000,
    96000, 192000, 384000,
];

/// Reads the first 4 bytes as a big-endian sync candidate.
pub(crate) fn sync_at(data: &[u8]) -> Option<u32> {
    data.get(..4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Returns an error if `data` starts with a DTS sync in a packing we do not
/// support.
pub fn check_unsupported_packing(data: &[u8]) -> Result<(), HeaderError> {
    match sync_at(data) {
        Some(CORE_SYNC_LE) => Err(HeaderError::Unsupported(
            "DTS little-endian (byte-swapped) packing",
        )),
        Some(CORE_SYNC_14BE) | Some(CORE_SYNC_14LE) => {
            Err(HeaderError::Unsupported("DTS 14-bit packing"))
        }
        _ => Ok(()),
    }
}

/// Parses a DTS core header at the start of `data`.
pub fn parse_core(data: &[u8]) -> Result<DtsCoreHeader, HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(32)? != CORE_SYNC {
        return Err(HeaderError::NoSync);
    }
    let normal_frame = r.read_bool()?;
    let deficit_samples = r.read(5)? as u8 + 1;
    let crc_present = r.read_bool()?;
    let nblks = r.read(7)? as u8;
    if nblks < 5 {
        return Err(HeaderError::Invalid {
            field: "NBLKS",
            value: nblks as u32,
        });
    }
    let fsize = r.read(14)? as u16;
    if fsize < 95 {
        return Err(HeaderError::Invalid {
            field: "FSIZE",
            value: fsize as u32,
        });
    }
    let amode = r.read(6)? as u8;
    let sfreq = r.read(4)? as u8;
    if SFREQ[sfreq as usize] == 0 {
        return Err(HeaderError::Invalid {
            field: "SFREQ",
            value: sfreq as u32,
        });
    }
    let rate = r.read(5)? as u8;
    let fixed = r.read(1)?;
    if fixed != 0 {
        return Err(HeaderError::Invalid {
            field: "FixedBit",
            value: fixed,
        });
    }
    let dynf = r.read_bool()?;
    let timef = r.read_bool()?;
    let auxf = r.read_bool()?;
    let hdcd = r.read_bool()?;
    let ext_audio_id = r.read(3)? as u8;
    let ext_audio = r.read_bool()?;
    let aspf = r.read_bool()?;
    let lff = r.read(2)? as u8;
    if lff == 3 {
        return Err(HeaderError::Invalid {
            field: "LFF",
            value: 3,
        });
    }
    let hflag = r.read_bool()?;
    let hcrc = r.read_if(crc_present, 16)?.map(|v| v as u16);
    let filts = r.read_bool()?;
    let vernum = r.read(4)? as u8;
    let chist = r.read(2)? as u8;
    let pcmr = r.read(3)? as u8;
    let sumf = r.read_bool()?;
    let sums = r.read_bool()?;
    let dialnorm = r.read(4)? as u8;
    Ok(DtsCoreHeader {
        normal_frame,
        deficit_samples,
        crc_present,
        nblks,
        fsize,
        amode,
        sfreq,
        rate,
        dynf,
        timef,
        auxf,
        hdcd,
        ext_audio_id,
        ext_audio,
        aspf,
        lff,
        hflag,
        hcrc,
        filts,
        vernum,
        chist,
        pcmr,
        sumf,
        sums,
        dialnorm,
    })
}

/// Reads just the sizes of an extension substream header:
/// (header_size, frame_size).
pub fn peek_exss_size(data: &[u8]) -> Result<(u32, u32), HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(32)? != EXSS_SYNC {
        return Err(HeaderError::NoSync);
    }
    r.skip(8 + 2)?;
    let wide = r.read_bool()?;
    let (hbits, fbits) = if wide { (12, 20) } else { (8, 16) };
    let header_size = r.read(hbits)? + 1;
    let frame_size = r.read(fbits)? + 1;
    if header_size < 9 || frame_size < header_size {
        return Err(HeaderError::Invalid {
            field: "nuExtSSHeaderSize",
            value: header_size,
        });
    }
    Ok((header_size, frame_size))
}

/// Parses an extension substream header. `data` should contain the whole
/// substream so its assets can be classified.
pub fn parse_exss(data: &[u8]) -> Result<DtsExssHeader, HeaderError> {
    let mut r = BitReader::new(data);
    if r.read(32)? != EXSS_SYNC {
        return Err(HeaderError::NoSync);
    }
    let user_defined = r.read(8)? as u8;
    let index = r.read(2)? as u8;
    let wide_header = r.read_bool()?;
    let (hbits, fbits) = if wide_header { (12, 20) } else { (8, 16) };
    let header_size = r.read(hbits)? + 1;
    let frame_size = r.read(fbits)? + 1;
    let mut static_fields = None;
    let mut asset_sizes = Vec::new();
    let mut asset0 = None;
    // Best effort: a header that doesn't parse further still has valid sizes.
    let _ = parse_exss_static(
        &mut r,
        index,
        fbits,
        &mut static_fields,
        &mut asset_sizes,
        &mut asset0,
    );
    let end = (frame_size as usize).min(data.len());
    let payload = data.get(header_size as usize..end).unwrap_or(&[]);
    let mut assets = ExssAssets::default();
    let mut lbr_header = None;
    for (i, w) in payload.windows(4).enumerate() {
        match u32::from_be_bytes([w[0], w[1], w[2], w[3]]) {
            SYNC_XLL => assets.xll = true,
            SYNC_XBR => assets.xbr = true,
            SYNC_X96 => assets.x96 = true,
            SYNC_XXCH => assets.xxch = true,
            SYNC_LBR => {
                assets.lbr = true;
                if lbr_header.is_none() {
                    lbr_header = payload.get(i + 4).copied();
                }
            }
            _ => {}
        }
    }
    Ok(DtsExssHeader {
        user_defined,
        index,
        wide_header,
        header_size,
        frame_size,
        static_fields,
        asset_sizes,
        asset0,
        assets,
        lbr_header,
    })
}

fn parse_exss_static(
    r: &mut BitReader<'_>,
    index: u8,
    fbits: u32,
    static_fields: &mut Option<ExssStatic>,
    asset_sizes: &mut Vec<u32>,
    asset0: &mut Option<ExssAssetInfo>,
) -> Result<(), crate::bits::OutOfBits> {
    let static_present = r.read_bool()?;
    let mut nassets = 1u8;
    if static_present {
        let ref_clock_code = r.read(2)? as u8;
        let frame_duration_code = r.read(3)? as u8;
        if r.read_bool()? {
            r.skip(36)?; // nuTimeStamp, nLSB
        }
        let npresents = r.read(3)? as u8 + 1;
        nassets = r.read(3)? as u8 + 1;
        let mut masks = Vec::with_capacity(npresents as usize);
        for _ in 0..npresents {
            masks.push(r.read(index as u32 + 1)?);
        }
        for m in masks {
            for ss in 0..=index {
                if (m >> ss) & 1 == 1 {
                    r.skip(8)?; // nuActiveAssetMask
                }
            }
        }
        if r.read_bool()? {
            // bMixMetadataEnbl
            r.skip(2)?;
            let mask_bits = (r.read(2)? + 1) << 2;
            let nconfigs = r.read(2)? + 1;
            r.skip((mask_bits * nconfigs) as usize)?;
        }
        *static_fields = Some(ExssStatic {
            ref_clock_code,
            frame_duration_code,
            num_presentations: npresents,
            num_assets: nassets,
        });
    }
    for _ in 0..nassets {
        asset_sizes.push(r.read(fbits)? + 1);
    }
    // First asset descriptor.
    r.skip(9)?; // nuAssetDescriptFsize
    let asset_index = r.read(3)? as u8;
    if static_present {
        if r.read_bool()? {
            r.skip(4)?;
        }
        if r.read_bool()? {
            r.skip(24)?;
        }
        if r.read_bool()? {
            let n = r.read(10)? as usize + 1;
            r.skip(8 * n)?;
        }
        let bit_resolution = r.read(5)? as u8 + 1;
        let max_sample_rate = EXSS_SAMPLE_RATES[r.read(4)? as usize];
        let channels = r.read(8)? as u16 + 1;
        *asset0 = Some(ExssAssetInfo {
            asset_index,
            bit_resolution,
            max_sample_rate,
            channels,
        });
    }
    Ok(())
}

/// Verifies the extension substream header CRC (`nCRC16ExtSSHeader`):
/// CRC-16-CCITT, init 0xFFFF, from byte 5 to the end of the header.
pub fn verify_exss_crc(substream: &[u8], header_size: u32) -> CrcStatus {
    match substream.get(5..header_size as usize) {
        Some(h) if crc16_ccitt(0xFFFF, h) == 0 => CrcStatus::Ok,
        Some(_) => CrcStatus::Mismatch,
        None => CrcStatus::Mismatch,
    }
}

pub(crate) fn add_core_params(h: &DtsCoreHeader, p: &mut UnitParams) {
    use ParamClass::{Hard, Soft};
    p.push(0, "sfreq", h.sfreq.into(), Hard);
    p.push(0, "amode", h.amode.into(), Hard);
    p.push(0, "lff", h.lff.into(), Hard);
    p.push(0, "nblks", h.nblks.into(), Hard);
    p.push(0, "ext_audio", h.ext_audio.into(), Hard);
    p.push(0, "ext_audio_id", h.ext_audio_id.into(), Hard);
    p.push(0, "pcmr", h.pcmr.into(), Soft);
    p.push(0, "fsize", h.fsize.into(), Soft);
    p.push(0, "rate", h.rate.into(), Soft);
    p.push(0, "dialnorm", h.dialnorm.into(), Soft);
    p.push(0, "normal_frame", h.normal_frame.into(), Soft);
}

pub(crate) fn add_exss_params(h: &DtsExssHeader, slot: u8, p: &mut UnitParams) {
    use ParamClass::{Hard, Soft};
    p.push(slot, "exss_index", h.index.into(), Hard);
    // Static fields may legally be omitted in some substreams, so their
    // presence can't be a hard requirement; a changed value is still flagged.
    if let Some(st) = &h.static_fields {
        p.push(
            slot,
            "exss_duration_code",
            st.frame_duration_code.into(),
            Soft,
        );
        p.push(slot, "exss_num_assets", st.num_assets.into(), Soft);
    }
    if let Some(a) = &h.asset0 {
        p.push(slot, "hd_bit_resolution", a.bit_resolution.into(), Soft);
        p.push(slot, "hd_sample_rate", a.max_sample_rate.into(), Soft);
        p.push(slot, "hd_channels", a.channels.into(), Soft);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::BitWriter;

    fn core_header(nblks: u32, fsize: u32, amode: u32, sfreq: u32, rate: u32, lff: u32) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.put(32, CORE_SYNC);
        w.put(1, 1); // FTYPE
        w.put(5, 31); // SHORT
        w.put(1, 0); // CPF
        w.put(7, nblks);
        w.put(14, fsize);
        w.put(6, amode);
        w.put(4, sfreq);
        w.put(5, rate);
        w.put(1, 0);
        w.put(8, 0); // DYNF TIMEF AUXF HDCD EXT_AUDIO_ID(3) EXT_AUDIO
        w.put(1, 0); // ASPF
        w.put(2, lff);
        w.put(1, 0); // HFLAG
        w.put(1, 0); // FILTS
        w.put(4, 7); // VERNUM
        w.put(2, 0);
        w.put(3, 5); // PCMR 24 bit
        w.put(2, 0);
        w.put(4, 0);
        w.into_bytes()
    }

    #[test]
    fn parse_core_fields() {
        let b = core_header(15, 2012, 9, 13, 24, 1);
        let h = parse_core(&b).unwrap();
        assert_eq!(h.samples(), 512);
        assert_eq!(h.frame_size(), 2013);
        assert_eq!(h.sample_rate(), 48_000);
        assert_eq!(h.nominal_bitrate(), 1_536_000);
        assert_eq!(h.channels(), 6);
        assert_eq!(h.vernum, 7);
        assert_eq!(h.pcmr, 5);
    }

    #[test]
    fn rejects_other_packings() {
        assert!(check_unsupported_packing(&[0x1F, 0xFF, 0xE8, 0x00]).is_err());
        assert!(check_unsupported_packing(&[0xFE, 0x7F, 0x01, 0x80]).is_err());
        assert!(check_unsupported_packing(&[0x7F, 0xFE, 0x80, 0x01]).is_ok());
    }
}
