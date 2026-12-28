//! Frame scanning and the [`FrameIndex`].

use std::fmt;
use std::ops::Range;

use crate::aac::{self, AdtsHeader};
use crate::ac3::{self, Ac3Header, DolbyHeader, Eac3Header};
use crate::dts::{self, DtsCoreHeader, DtsExssHeader};
use crate::error::{Error, HeaderError, Result};
use crate::params::{ParamDiff, UnitParams};

/// Codec family of an elementary stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Codec {
    /// Dolby Digital (all frames use the A/52 syntax, bsid <= 8).
    Ac3,
    /// Dolby Digital Plus (at least one frame uses the Annex E syntax). This
    /// includes AC3-core + E-AC3-dependent streams (Blu-ray DD+ 7.1).
    Eac3,
    /// DTS core, optionally with DTS-HD extension substreams.
    Dts,
    /// AAC in ADTS framing.
    Aac,
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Codec::Ac3 => "AC3",
            Codec::Eac3 => "E-AC3",
            Codec::Dts => "DTS",
            Codec::Aac => "AAC (ADTS)",
        })
    }
}

/// Integrity status of a frame's CRC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrcStatus {
    /// CRC present and correct.
    Ok,
    /// CRC present and wrong (corrupted frame).
    Mismatch,
    /// The syntax has no CRC for this frame.
    NotPresent,
    /// A CRC is present but this crate does not verify it (DTS core HCRC,
    /// ADTS CRC).
    Unchecked,
}

/// Parsed header of one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameHeader {
    Ac3(Ac3Header),
    Eac3(Eac3Header),
    DtsCore(DtsCoreHeader),
    DtsExss(DtsExssHeader),
    Adts(AdtsHeader),
}

impl FrameHeader {
    pub fn as_dolby(&self) -> Option<DolbyHeader> {
        match self {
            FrameHeader::Ac3(h) => Some(DolbyHeader::Ac3(h.clone())),
            FrameHeader::Eac3(h) => Some(DolbyHeader::Eac3(h.clone())),
            _ => None,
        }
    }
}

/// One sync frame (AC3 frame, E-AC3 substream frame, DTS core frame, DTS-HD
/// extension substream or ADTS frame).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub offset: u64,
    pub size: u32,
    pub crc: CrcStatus,
    pub header: FrameHeader,
}

/// An access unit: the smallest independently decodable and editable
/// piece of the stream. AC3 / ADTS: one frame. E-AC3: an independent
/// substream-0 frame plus the dependent / additional substreams that follow
/// it. DTS: a core frame plus its extension substream(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessUnit {
    pub offset: u64,
    pub size: u32,
    /// Index of the first frame in [`FrameIndex::frames`].
    pub first_frame: u32,
    pub frame_count: u16,
    /// PCM samples per channel this unit decodes to.
    pub samples: u32,
    pub sample_rate: u32,
    /// Position of the unit's first sample in the stream.
    pub start_sample: u64,
    /// False if any frame of the unit has a CRC mismatch.
    pub crc_ok: bool,
}

impl AccessUnit {
    pub fn byte_range(&self) -> Range<usize> {
        self.offset as usize..self.offset as usize + self.size as usize
    }
}

/// A parameter change between unit `unit - 1` and `unit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamChange {
    pub unit: usize,
    pub diffs: Vec<ParamDiff>,
}

/// Exact frame index of an elementary stream. It stores offsets only; the
/// bytes stay with the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameIndex {
    pub codec: Codec,
    pub frames: Vec<Frame>,
    pub units: Vec<AccessUnit>,
    /// Byte ranges that are not part of any unit (leading garbage, orphan
    /// dependent substreams, corrupt or truncated frames).
    pub junk: Vec<Range<u64>>,
    /// Length of the scanned data.
    pub data_len: u64,
}

impl FrameIndex {
    /// Sample rate of the first unit.
    pub fn sample_rate(&self) -> u32 {
        self.units.first().map_or(0, |u| u.sample_rate)
    }

    pub fn unit_count(&self) -> usize {
        self.units.len()
    }

    pub fn total_samples(&self) -> u64 {
        self.units
            .last()
            .map_or(0, |u| u.start_sample + u.samples as u64)
    }

    pub fn duration_secs(&self) -> f64 {
        match self.sample_rate() {
            0 => 0.0,
            sr => self.total_samples() as f64 / sr as f64,
        }
    }

    /// Samples per unit if every unit has the same length.
    pub fn unit_samples(&self) -> Option<u32> {
        let first = self.units.first()?.samples;
        self.units
            .iter()
            .all(|u| u.samples == first)
            .then_some(first)
    }

    /// Frames of unit `i`.
    pub fn unit_frames(&self, i: usize) -> &[Frame] {
        let u = &self.units[i];
        let s = u.first_frame as usize;
        &self.frames[s..s + u.frame_count as usize]
    }

    /// Bytes of unit `i` within `data` (the slice that was scanned).
    pub fn unit_bytes<'a>(&self, data: &'a [u8], i: usize) -> &'a [u8] {
        &data[self.units[i].byte_range()]
    }

    /// Byte range covered by units `range` (which are contiguous unless
    /// junk lies between them).
    pub fn units_byte_range(&self, range: Range<usize>) -> Range<u64> {
        if range.is_empty() {
            return 0..0;
        }
        let a = &self.units[range.start];
        let b = &self.units[range.end - 1];
        a.offset..b.offset + b.size as u64
    }

    /// Index of the unit containing stream sample `sample`.
    pub fn unit_at_sample(&self, sample: u64) -> Option<usize> {
        if sample >= self.total_samples() {
            return None;
        }
        Some(
            self.units
                .partition_point(|u| u.start_sample + u.samples as u64 <= sample),
        )
    }

    /// Parameters of unit `i` for continuity checks.
    pub fn unit_params(&self, i: usize) -> UnitParams {
        params_of_frames(self.unit_frames(i))
    }

    /// Every place where a unit's parameters differ from the previous one.
    pub fn param_changes(&self) -> Vec<ParamChange> {
        let mut out = Vec::new();
        let mut prev: Option<UnitParams> = None;
        for i in 0..self.units.len() {
            let p = self.unit_params(i);
            if let Some(q) = &prev
                && q != &p
            {
                let diffs = q.diff(&p);
                if !diffs.is_empty() {
                    out.push(ParamChange { unit: i, diffs });
                }
            }
            prev = Some(p);
        }
        out
    }

    /// Indices of units with a CRC mismatch.
    pub fn crc_errors(&self) -> Vec<usize> {
        (0..self.units.len())
            .filter(|&i| !self.units[i].crc_ok)
            .collect()
    }

    /// True if the units cover the whole data with no junk.
    pub fn is_clean(&self) -> bool {
        self.junk.is_empty()
            && self.units.first().is_some_and(|u| u.offset == 0)
            && self
                .units
                .last()
                .is_some_and(|u| u.offset + u.size as u64 == self.data_len)
    }

    /// DTS-HD profile of a DTS stream (from the assets seen in all its
    /// extension substreams), or `None` for core-only DTS and other codecs.
    pub fn dts_hd_profile(&self) -> Option<&'static str> {
        let mut any = false;
        let mut assets = crate::dts::ExssAssets::default();
        for f in &self.frames {
            if let FrameHeader::DtsExss(h) = &f.header {
                any = true;
                assets = assets.union(h.assets);
            }
        }
        any.then(|| assets.profile())
    }

    /// DTS Express (core-less LBR) frame independence: (units whose LBR
    /// header is a decoder init, total units). `None` for other streams.
    /// Whole-unit cuts are safe only where the unit after the cut is a
    /// decoder-init entry point.
    pub fn lbr_independence(&self) -> Option<(usize, usize)> {
        if self.codec != Codec::Dts {
            return None;
        }
        let mut init = 0;
        let mut lbr = false;
        for u in &self.units {
            match &self.frames[u.first_frame as usize].header {
                FrameHeader::DtsExss(h) if h.assets.lbr => {
                    lbr = true;
                    if h.lbr_header == Some(crate::dts::LBR_HEADER_DECODER_INIT) {
                        init += 1;
                    }
                }
                _ => return None,
            }
        }
        lbr.then_some((init, self.units.len()))
    }

    /// Whether unit `i` of a DTS Express stream is an independent entry
    /// point (an LBR decoder-init header).
    pub fn lbr_entry_point(&self, i: usize) -> bool {
        self.units.get(i).is_some_and(|u| {
            matches!(&self.frames[u.first_frame as usize].header,
                FrameHeader::DtsExss(h) if h.lbr_header == Some(crate::dts::LBR_HEADER_DECODER_INIT))
        })
    }

    /// Short human-readable summary.
    pub fn summary(&self) -> StreamSummary<'_> {
        StreamSummary(self)
    }
}

/// Display adaptor returned by [`FrameIndex::summary`].
pub struct StreamSummary<'a>(&'a FrameIndex);

impl fmt::Display for StreamSummary<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ix = self.0;
        match ix.dts_hd_profile() {
            Some(p) => writeln!(f, "codec:        {} ({p})", ix.codec)?,
            None => writeln!(f, "codec:        {}", ix.codec)?,
        }
        writeln!(f, "bytes:        {}", ix.data_len)?;
        writeln!(f, "frames:       {}", ix.frames.len())?;
        writeln!(f, "units:        {}", ix.units.len())?;
        writeln!(f, "sample rate:  {}", ix.sample_rate())?;
        match ix.unit_samples() {
            Some(s) => writeln!(f, "unit samples: {s}")?,
            None => writeln!(f, "unit samples: variable")?,
        }
        writeln!(f, "samples:      {}", ix.total_samples())?;
        writeln!(f, "duration:     {:.6} s", ix.duration_secs())?;
        writeln!(f, "crc errors:   {}", ix.crc_errors().len())?;
        let junk: u64 = ix.junk.iter().map(|r| r.end - r.start).sum();
        writeln!(f, "junk bytes:   {} in {} range(s)", junk, ix.junk.len())?;
        if let Some(i) = (!ix.units.is_empty()).then_some(0) {
            for fr in ix.unit_frames(i) {
                writeln!(f, "unit 0 frame: {}", describe_header(&fr.header, fr.size))?;
            }
        }
        Ok(())
    }
}

/// One-line description of a frame header.
pub fn describe_header(h: &FrameHeader, size: u32) -> String {
    match h {
        FrameHeader::Ac3(h) => format!(
            "AC3 bsid={} {} Hz {} kbps acmod={} lfe={} bsmod={} dialnorm=-{} cmix={:?} surmix={:?} dsurmod={:?} compr={:?} size={}",
            h.bsid,
            h.sample_rate,
            h.bitrate_kbps,
            h.acmod,
            u8::from(h.lfeon),
            h.bsmod,
            h.dialnorm,
            h.mix.cmixlev,
            h.mix.surmixlev,
            h.dsurmod,
            h.compr,
            size
        ),
        FrameHeader::Eac3(h) => format!(
            "E-AC3 strmtyp={} substreamid={} bsid={} {} Hz numblks={} {} bps acmod={} lfe={} dialnorm=-{} bsmod={:?} chanmap={:?} dmixmod={:?} ltrt c/s={:?}/{:?} loro c/s={:?}/{:?} compr={:?} joc={:?} size={}",
            h.strmtyp,
            h.substreamid,
            h.bsid,
            h.sample_rate,
            h.numblks,
            h.bitrate(),
            h.acmod,
            u8::from(h.lfeon),
            h.dialnorm,
            h.bsmod,
            h.chanmap,
            h.mix.dmixmod,
            h.mix.ltrtcmixlev,
            h.mix.ltrtsurmixlev,
            h.mix.lorocmixlev,
            h.mix.lorosurmixlev,
            h.compr,
            h.joc_complexity,
            size
        ),
        FrameHeader::DtsCore(h) => format!(
            "DTS core AMODE={} SFREQ={} ({} Hz) RATE={} ({} bps) LFF={} NBLKS={} ({} samples) FSIZE={} ext_audio={}/{} pcmr={} dialnorm={} size={}",
            h.amode,
            h.sfreq,
            h.sample_rate(),
            h.rate,
            h.nominal_bitrate(),
            h.lff,
            h.nblks,
            h.samples(),
            h.fsize,
            u8::from(h.ext_audio),
            h.ext_audio_id,
            h.pcmr,
            h.dialnorm,
            size
        ),
        FrameHeader::DtsExss(h) => format!(
            "DTS-HD substream index={} header={} size={} static={:?} asset0={:?} asset_sizes={:?} syncs={:?}",
            h.index,
            h.header_size,
            h.frame_size,
            h.static_fields,
            h.asset0,
            h.asset_sizes,
            h.assets
        ),
        FrameHeader::Adts(h) => format!(
            "ADTS {} AOT={} {} Hz ch_cfg={} raw_blocks={} crc={} size={}",
            if h.mpeg2 { "MPEG-2" } else { "MPEG-4" },
            h.object_type(),
            h.sample_rate(),
            h.channel_config,
            h.raw_blocks,
            !h.protection_absent,
            size
        ),
    }
}

pub(crate) fn params_of_frames(frames: &[Frame]) -> UnitParams {
    let mut p = UnitParams::default();
    p.push(
        0,
        "frame_count",
        frames.len() as i64,
        crate::params::ParamClass::Hard,
    );
    for (slot, f) in frames.iter().enumerate() {
        let slot = slot as u8;
        match &f.header {
            FrameHeader::Ac3(h) => DolbyHeader::Ac3(h.clone()).add_params(&mut p, slot),
            FrameHeader::Eac3(h) => DolbyHeader::Eac3(h.clone()).add_params(&mut p, slot),
            FrameHeader::DtsCore(h) => dts::add_core_params(h, &mut p),
            FrameHeader::DtsExss(h) => dts::add_exss_params(h, slot, &mut p),
            FrameHeader::Adts(h) => h.add_params(&mut p),
        }
    }
    p
}

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Dolby,
    Dts,
    Adts,
}

/// Size of the frame starting at `data[0]`, if a plausible header is there.
fn peek(family: Family, data: &[u8]) -> Option<u32> {
    match family {
        Family::Dolby => ac3::peek_frame_size(data).ok(),
        Family::Dts => match dts::sync_at(data)? {
            dts::CORE_SYNC => dts::parse_core(data).ok().map(|h| h.frame_size()),
            dts::EXSS_SYNC => dts::peek_exss_size(data).ok().map(|(_, s)| s),
            _ => None,
        },
        Family::Adts => {
            if aac::is_sync(data) {
                aac::parse(data).ok().map(|h| h.frame_length)
            } else {
                None
            }
        }
    }
}

/// Fully parses the frame at `data[0]` (which holds the whole frame).
fn parse_frame(family: Family, frame: &[u8]) -> Result<(FrameHeader, CrcStatus), HeaderError> {
    match family {
        Family::Dolby => {
            let h = ac3::parse(frame)?;
            let crc = ac3::verify_crc(frame);
            Ok(match h {
                DolbyHeader::Ac3(h) => (FrameHeader::Ac3(h), crc),
                DolbyHeader::Eac3(h) => (FrameHeader::Eac3(h), crc),
            })
        }
        Family::Dts => match dts::sync_at(frame) {
            Some(dts::CORE_SYNC) => {
                let h = dts::parse_core(frame)?;
                let crc = if h.crc_present {
                    CrcStatus::Unchecked
                } else {
                    CrcStatus::NotPresent
                };
                Ok((FrameHeader::DtsCore(h), crc))
            }
            Some(dts::EXSS_SYNC) => {
                let h = dts::parse_exss(frame)?;
                let crc = dts::verify_exss_crc(frame, h.header_size);
                Ok((FrameHeader::DtsExss(h), crc))
            }
            _ => Err(HeaderError::NoSync),
        },
        Family::Adts => {
            let h = aac::parse(frame)?;
            let crc = if h.protection_absent {
                CrcStatus::NotPresent
            } else {
                CrcStatus::Unchecked
            };
            Ok((FrameHeader::Adts(h), crc))
        }
    }
}

fn family_of(codec: Codec) -> Family {
    match codec {
        Codec::Ac3 | Codec::Eac3 => Family::Dolby,
        Codec::Dts => Family::Dts,
        Codec::Aac => Family::Adts,
    }
}

/// How far into the data [`detect`] looks for the first frame.
const DETECT_WINDOW: usize = 1 << 20;

/// Detects the codec of an elementary stream from its first confirmed frame
/// (a valid header followed by another valid header or the end of data).
pub fn detect(data: &[u8]) -> Result<Codec> {
    let end = data.len().min(DETECT_WINDOW);
    for pos in 0..end {
        let rest = &data[pos..];
        if let Err(e) = dts::check_unsupported_packing(rest)
            && confirmed_unsupported_dts(rest)
        {
            return Err(Error::Unsupported(e.to_string()));
        }
        for fam in [Family::Dts, Family::Dolby, Family::Adts] {
            if let Some(size) = peek(fam, rest) {
                let size = size as usize;
                let confirmed = if size == rest.len() {
                    true
                } else {
                    size < rest.len() && peek(fam, &rest[size..]).is_some()
                };
                if confirmed {
                    return Ok(match fam {
                        Family::Dts => Codec::Dts,
                        Family::Adts => Codec::Aac,
                        Family::Dolby => {
                            if ac3::parse(&rest[..size.min(rest.len())])
                                .is_ok_and(|h| matches!(h, DolbyHeader::Eac3(_)))
                            {
                                Codec::Eac3
                            } else {
                                Codec::Ac3
                            }
                        }
                    });
                }
            }
        }
    }
    Err(Error::UnknownFormat)
}

/// A 14-bit or LE DTS sync is only reported if it repeats (to avoid false
/// positives on random data).
fn confirmed_unsupported_dts(data: &[u8]) -> bool {
    let Some(s) = dts::sync_at(data) else {
        return false;
    };
    data.windows(4)
        .skip(4)
        .take(16384)
        .any(|w| u32::from_be_bytes([w[0], w[1], w[2], w[3]]) == s)
}

/// Detects the codec and builds the frame index.
pub fn scan(data: &[u8]) -> Result<FrameIndex> {
    let codec = detect(data)?;
    scan_as(codec, data)
}

/// Builds the frame index of `data`, which must be an elementary stream of
/// `codec`'s family (AC3 and E-AC3 are scanned the same way; the resulting
/// `codec` reflects what was actually found).
pub fn scan_as(codec: Codec, data: &[u8]) -> Result<FrameIndex> {
    let family = family_of(codec);
    let mut frames: Vec<Frame> = Vec::new();
    let mut junk: Vec<Range<u64>> = Vec::new();
    let mut add_junk = |r: Range<u64>| {
        if let Some(last) = junk.last_mut()
            && last.end == r.start
        {
            last.end = r.end;
            return;
        }
        junk.push(r);
    };

    let len = data.len();
    let mut pos = 0usize;
    while pos < len {
        let rest = &data[pos..];
        let accepted = match peek(family, rest) {
            Some(size) if (size as usize) <= rest.len() => {
                let size = size as usize;
                match parse_frame(family, &rest[..size]) {
                    Ok((header, crc)) => {
                        let next_ok = size == rest.len() || peek(family, &rest[size..]).is_some();
                        if next_ok || crc == CrcStatus::Ok {
                            frames.push(Frame {
                                offset: pos as u64,
                                size: size as u32,
                                crc,
                                header,
                            });
                            Some(size)
                        } else {
                            None
                        }
                    }
                    Err(_) => None,
                }
            }
            _ => None,
        };
        match accepted {
            Some(size) => pos += size,
            None => {
                // Resync: skip to the next candidate sync word.
                let next = (pos + 1..len)
                    .find(|&p| peek(family, &data[p..]).is_some())
                    .unwrap_or(len);
                add_junk(pos as u64..next as u64);
                pos = next;
            }
        }
    }

    // Group frames into access units. A DTS stream without any core frame
    // (DTS Express: extension substreams with LBR only) has one unit per
    // index-0 substream, timed by its static fields.
    let coreless = family == Family::Dts
        && !frames
            .iter()
            .any(|f| matches!(f.header, FrameHeader::DtsCore(_)));
    let mut exss_timing: Option<(u32, u32)> = None;
    let mut units: Vec<AccessUnit> = Vec::new();
    let mut kept: Vec<Frame> = Vec::with_capacity(frames.len());
    let mut sample_pos = 0u64;
    for f in frames {
        let (starts, samples, rate) = match &f.header {
            FrameHeader::DtsExss(h) if coreless && h.index == 0 => {
                if let Some(t) = h.duration_samples() {
                    exss_timing = Some(t);
                }
                match exss_timing {
                    Some((n, r)) => (true, n, r),
                    // No static fields yet: cannot time it.
                    None => (false, 0, 0),
                }
            }
            FrameHeader::Ac3(h) => (true, ac3::AC3_FRAME_SAMPLES, h.sample_rate),
            FrameHeader::Eac3(h) => (
                h.strmtyp != 1 && h.substreamid == 0,
                h.samples(),
                h.sample_rate,
            ),
            FrameHeader::DtsCore(h) => (true, h.samples(), h.sample_rate()),
            FrameHeader::DtsExss(_) => (false, 0, 0),
            FrameHeader::Adts(h) => (true, h.samples(), h.sample_rate()),
        };
        if starts {
            if let Some(u) = units.last() {
                sample_pos = u.start_sample + u.samples as u64;
            }
            units.push(AccessUnit {
                offset: f.offset,
                size: f.size,
                first_frame: kept.len() as u32,
                frame_count: 1,
                samples,
                sample_rate: rate,
                start_sample: sample_pos,
                crc_ok: f.crc != CrcStatus::Mismatch,
            });
            kept.push(f);
        } else {
            match units.last_mut() {
                Some(u) if u.offset + u.size as u64 == f.offset => {
                    u.size += f.size;
                    u.frame_count += 1;
                    u.crc_ok &= f.crc != CrcStatus::Mismatch;
                    kept.push(f);
                }
                // Orphan dependent substream (no unit to attach to).
                _ => add_junk(f.offset..f.offset + f.size as u64),
            }
        }
    }
    junk.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<u64>> = Vec::with_capacity(junk.len());
    for r in junk {
        if let Some(last) = merged.last_mut()
            && last.end == r.start
        {
            last.end = r.end;
            continue;
        }
        merged.push(r);
    }

    if units.is_empty() {
        return Err(Error::Empty);
    }
    let codec = match family {
        Family::Dolby => {
            if kept
                .iter()
                .any(|f| matches!(f.header, FrameHeader::Eac3(_)))
            {
                Codec::Eac3
            } else {
                Codec::Ac3
            }
        }
        Family::Dts => Codec::Dts,
        Family::Adts => Codec::Aac,
    };
    Ok(FrameIndex {
        codec,
        frames: kept,
        units,
        junk: merged,
        data_len: len as u64,
    })
}
