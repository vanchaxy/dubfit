use crate::Codec;
use crate::params::ParamDiff;

/// Errors from parsing a single frame header.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeaderError {
    #[error("no sync word")]
    NoSync,
    #[error("header truncated")]
    Truncated,
    #[error("invalid header field {field} = {value}")]
    Invalid { field: &'static str, value: u32 },
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
}

impl From<crate::bits::OutOfBits> for HeaderError {
    fn from(_: crate::bits::OutOfBits) -> Self {
        HeaderError::Truncated
    }
}

/// Library error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no recognisable AC3/E-AC3/DTS/ADTS frames found")]
    UnknownFormat,
    #[error("unsupported stream: {0}")]
    Unsupported(String),
    #[error("stream contains no complete frames")]
    Empty,
    #[error("codec mismatch: expected {expected:?}, found {found:?}")]
    CodecMismatch { expected: Codec, found: Codec },
    #[error("unit range {start}..{end} out of bounds (source has {len} units)")]
    UnitRange {
        start: usize,
        end: usize,
        len: usize,
    },
    #[error("splice unit {unit}: {reason}")]
    SpliceUnit { unit: usize, reason: String },
    #[error("hard parameter discontinuity at output unit {out_unit}: {}", fmt_diffs(.diffs))]
    Discontinuity {
        out_unit: usize,
        diffs: Vec<ParamDiff>,
    },
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

fn fmt_diffs(d: &[ParamDiff]) -> String {
    d.iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
