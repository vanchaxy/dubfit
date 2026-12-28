//! Exact, lossless frame-level handling of AC3, E-AC3, DTS (core + DTS-HD
//! extension substreams) and AAC (ADTS) elementary streams.
//!
//! * [`scan`] / [`scan_as`] build a [`FrameIndex`]: every frame's offset,
//!   size, CRC status and parsed header, grouped into [`AccessUnit`]s (the
//!   edit unit: AC3 frame, E-AC3 independent frame + dependent substreams,
//!   DTS core + extension substream, ADTS frame).
//! * [`ac3::verify_crc`] / [`ac3::fix_crc`] check and recompute AC3/E-AC3
//!   CRCs.
//! * [`Splicer`] writes a stream from copied, repeated and inserted units
//!   and validates parameter continuity at every join.
//! * [`FrameGrid`] snaps sample positions to the frame grid with
//!   error-diffusion rounding.
//! * [`select_copied_frame`] picks the DTS unit used for silence.
//!
//! The crate does no I/O beyond byte slices and `std::io::Write`.
//!
//! References: ATSC A/52:2018 (incl. Annex E), ETSI TS 102 114 v1.6.1,
//! ISO/IEC 14496-3 (ADTS).

pub mod aac;
pub mod ac3;
pub mod bits;
pub mod copied_frame;
pub mod crc;
pub mod dts;
mod error;
pub mod grid;
mod index;
pub mod params;
pub mod splice;

pub use copied_frame::{
    CopiedFrame, CopiedFrameError, CopiedFrameOrigin, CopiedFrameSearch, select_copied_frame,
};
pub use error::{Error, HeaderError, Result};
pub use grid::{DiffusedStep, FrameGrid, OffsetFit, Rounding, Snapped};
pub use index::{
    AccessUnit, Codec, CrcStatus, Frame, FrameHeader, FrameIndex, ParamChange, StreamSummary,
    describe_header, detect, scan, scan_as,
};
pub use params::{Param, ParamClass, ParamDiff, UnitParams};
pub use splice::{Join, SpliceReport, SpliceUnit, Splicer};

// Silence frames (DEE-encoded AC3/E-AC3 silence per stream parameter set)
// come from the `encode` crate; this crate only repeats the bytes it is
// given (`Splicer::repeat`).
