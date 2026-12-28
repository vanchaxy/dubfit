//! Lossless stream assembly from whole access units.
//!
//! A [`Splicer`] writes a new elementary stream from a list of
//! [`SpliceUnit`]s: byte copies of source units, repetitions of one unit
//! (silence frames, DTS copied frames) and insertions of externally encoded
//! units (patches). Every join between pieces is checked for parameter
//! continuity before anything is written.

use std::io::Write;
use std::ops::Range;

use crate::error::{Error, Result};
use crate::index::{Codec, FrameIndex, scan_as};
use crate::params::{ParamClass, ParamDiff, UnitParams};

/// One piece of the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceUnit<'a> {
    /// Byte copy of units `units` of source `source`.
    Copy { source: usize, units: Range<usize> },
    /// `count` copies of `bytes`, which must be exactly one access unit.
    Repeat { bytes: &'a [u8], count: u32 },
    /// `bytes` verbatim; must be one or more complete access units.
    Insert { bytes: &'a [u8] },
}

#[derive(Debug, Clone, Copy)]
struct Source<'a> {
    data: &'a [u8],
    index: &'a FrameIndex,
}

/// A join between two consecutive non-empty pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    /// Index of the piece after the join (in the order pieces were added).
    pub piece: usize,
    /// First output unit after the join.
    pub out_unit: usize,
    /// First output sample after the join.
    pub out_sample: u64,
    /// Byte offset in the output.
    pub out_offset: u64,
    /// Parameter differences across the join (empty = seamless).
    pub diffs: Vec<ParamDiff>,
}

impl Join {
    pub fn has_hard_diff(&self) -> bool {
        self.diffs.iter().any(|d| d.class == ParamClass::Hard)
    }
}

/// What a splice produces (or would produce).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpliceReport {
    pub units: usize,
    pub samples: u64,
    pub bytes: u64,
    /// Every join between pieces, including seamless ones.
    pub joins: Vec<Join>,
    /// Output unit indices whose CRC is bad (copied as-is).
    pub crc_errors: Vec<usize>,
}

impl SpliceReport {
    /// Joins with any parameter difference.
    pub fn discontinuities(&self) -> impl Iterator<Item = &Join> {
        self.joins.iter().filter(|j| !j.diffs.is_empty())
    }
}

/// A resolved piece: a byte slice with an index and a unit range, repeated
/// `count` times.
struct Piece<'s> {
    data: &'s [u8],
    index: std::borrow::Cow<'s, FrameIndex>,
    units: Range<usize>,
    count: u32,
}

impl Piece<'_> {
    fn is_empty(&self) -> bool {
        self.units.is_empty() || self.count == 0
    }
    fn first_params(&self) -> UnitParams {
        self.index.unit_params(self.units.start)
    }
    fn last_params(&self) -> UnitParams {
        self.index.unit_params(self.units.end - 1)
    }
}

/// Builds an output stream from whole access units.
#[derive(Debug, Clone)]
pub struct Splicer<'a> {
    codec: Codec,
    sources: Vec<Source<'a>>,
    pieces: Vec<SpliceUnit<'a>>,
    allow_hard: bool,
}

impl<'a> Splicer<'a> {
    /// Creates a splicer whose source 0 is `data` with its `index`.
    pub fn new(data: &'a [u8], index: &'a FrameIndex) -> Self {
        Self {
            codec: index.codec,
            sources: vec![Source { data, index }],
            pieces: Vec::new(),
            allow_hard: false,
        }
    }

    /// Adds another source (e.g. a stream of encoded patches) and returns
    /// its id for [`Splicer::copy_from`].
    pub fn add_source(&mut self, data: &'a [u8], index: &'a FrameIndex) -> Result<usize> {
        check_codec(self.codec, index.codec)?;
        self.sources.push(Source { data, index });
        Ok(self.sources.len() - 1)
    }

    /// Allows hard parameter discontinuities (they are still reported).
    pub fn allow_hard_discontinuities(&mut self, allow: bool) -> &mut Self {
        self.allow_hard = allow;
        self
    }

    /// Copies units `units` of source 0.
    pub fn copy(&mut self, units: Range<usize>) -> &mut Self {
        self.copy_from(0, units)
    }

    pub fn copy_from(&mut self, source: usize, units: Range<usize>) -> &mut Self {
        self.pieces.push(SpliceUnit::Copy { source, units });
        self
    }

    /// Repeats one access unit `count` times.
    pub fn repeat(&mut self, bytes: &'a [u8], count: u32) -> &mut Self {
        self.pieces.push(SpliceUnit::Repeat { bytes, count });
        self
    }

    /// Inserts complete access units verbatim.
    pub fn insert(&mut self, bytes: &'a [u8]) -> &mut Self {
        self.pieces.push(SpliceUnit::Insert { bytes });
        self
    }

    pub fn pieces(&self) -> &[SpliceUnit<'a>] {
        &self.pieces
    }

    fn resolve(&self) -> Result<Vec<Piece<'a>>> {
        let mut out = Vec::with_capacity(self.pieces.len());
        for (i, p) in self.pieces.iter().enumerate() {
            let piece = match p {
                SpliceUnit::Copy { source, units } => {
                    let src = self.sources.get(*source).ok_or_else(|| Error::SpliceUnit {
                        unit: i,
                        reason: format!("unknown source {source}"),
                    })?;
                    if units.start > units.end || units.end > src.index.units.len() {
                        return Err(Error::UnitRange {
                            start: units.start,
                            end: units.end,
                            len: src.index.units.len(),
                        });
                    }
                    Piece {
                        data: src.data,
                        index: std::borrow::Cow::Borrowed(src.index),
                        units: units.clone(),
                        count: 1,
                    }
                }
                SpliceUnit::Repeat { bytes, count } => {
                    let ix = self.scan_piece(i, bytes)?;
                    if ix.units.len() != 1 {
                        return Err(Error::SpliceUnit {
                            unit: i,
                            reason: format!(
                                "repeat needs exactly one access unit, got {}",
                                ix.units.len()
                            ),
                        });
                    }
                    Piece {
                        data: bytes,
                        index: std::borrow::Cow::Owned(ix),
                        units: 0..1,
                        count: *count,
                    }
                }
                SpliceUnit::Insert { bytes } => {
                    let ix = self.scan_piece(i, bytes)?;
                    let n = ix.units.len();
                    Piece {
                        data: bytes,
                        index: std::borrow::Cow::Owned(ix),
                        units: 0..n,
                        count: 1,
                    }
                }
            };
            out.push(piece);
        }
        Ok(out)
    }

    fn scan_piece(&self, i: usize, bytes: &[u8]) -> Result<FrameIndex> {
        let ix = scan_as(self.codec, bytes).map_err(|e| Error::SpliceUnit {
            unit: i,
            reason: e.to_string(),
        })?;
        if !ix.is_clean() {
            return Err(Error::SpliceUnit {
                unit: i,
                reason: "bytes are not whole access units".into(),
            });
        }
        if ix.codec != self.codec {
            // AC3 silence into an E-AC3 stream (or vice versa) is legal only
            // for AC3-core E-AC3 streams; the parameter check decides.
            if !matches!(
                (self.codec, ix.codec),
                (Codec::Eac3, Codec::Ac3) | (Codec::Ac3, Codec::Eac3)
            ) {
                check_codec(self.codec, ix.codec)?;
            }
        }
        Ok(ix)
    }

    /// Validates the splice and returns what it would produce, without
    /// writing. Fails on a hard discontinuity unless allowed.
    pub fn validate(&self) -> Result<SpliceReport> {
        let pieces = self.resolve()?;
        self.report(&pieces)
    }

    fn report(&self, pieces: &[Piece<'_>]) -> Result<SpliceReport> {
        let mut rep = SpliceReport::default();
        let mut prev_last: Option<UnitParams> = None;
        for (pi, p) in pieces.iter().enumerate() {
            if p.is_empty() {
                continue;
            }
            let first = p.first_params();
            if let Some(prev) = &prev_last {
                let diffs = prev.diff(&first);
                let join = Join {
                    piece: pi,
                    out_unit: rep.units,
                    out_sample: rep.samples,
                    out_offset: rep.bytes,
                    diffs,
                };
                if join.has_hard_diff() && !self.allow_hard {
                    return Err(Error::Discontinuity {
                        out_unit: join.out_unit,
                        diffs: join.diffs,
                    });
                }
                rep.joins.push(join);
            }
            // Repeating a unit is a join of the unit with itself: always
            // seamless parameter-wise.
            for _ in 0..p.count {
                for u in p.units.clone() {
                    let unit = &p.index.units[u];
                    if !unit.crc_ok {
                        rep.crc_errors.push(rep.units);
                    }
                    rep.units += 1;
                    rep.samples += unit.samples as u64;
                    rep.bytes += unit.size as u64;
                }
            }
            prev_last = Some(p.last_params());
        }
        Ok(rep)
    }

    /// Validates and writes the stream.
    pub fn write<W: Write>(&self, mut w: W) -> Result<SpliceReport> {
        let pieces = self.resolve()?;
        let rep = self.report(&pieces)?;
        for p in &pieces {
            if p.is_empty() {
                continue;
            }
            for _ in 0..p.count {
                // Coalesce byte-contiguous units into one write.
                let mut run: Option<Range<usize>> = None;
                for u in p.units.clone() {
                    let r = p.index.units[u].byte_range();
                    run = match run {
                        Some(cur) if cur.end == r.start => Some(cur.start..r.end),
                        Some(cur) => {
                            w.write_all(&p.data[cur])?;
                            Some(r)
                        }
                        None => Some(r),
                    };
                }
                if let Some(cur) = run {
                    w.write_all(&p.data[cur])?;
                }
            }
        }
        w.flush()?;
        Ok(rep)
    }

    /// Validates and writes the stream into a new buffer.
    pub fn to_vec(&self) -> Result<(Vec<u8>, SpliceReport)> {
        let mut out = Vec::new();
        let rep = self.write(&mut out)?;
        Ok((out, rep))
    }
}

fn check_codec(expected: Codec, found: Codec) -> Result<()> {
    if expected == found {
        Ok(())
    } else {
        Err(Error::CodecMismatch { expected, found })
    }
}
