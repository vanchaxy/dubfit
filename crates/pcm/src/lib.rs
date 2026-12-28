//! Decoded-PCM cache.
//!
//! * [`Decoder`] decodes into a [`CacheDir`] keyed by [`InputHash`]:
//!   ffmpeg for analysis (mono 8 kHz f32) and preview (48 kHz f32,
//!   `-drc_scale 0`), eac3to for production (RF64 f32).
//! * [`PcmFile`] memory-maps a cached file (zero-copy `&[f32]`).
//! * [`PeakPyramid`] holds min/max peaks at 64·4ⁿ-frame blocks.
//!
//! [`InputHash`] and [`CacheDir`] live here because this is the lowest
//! crate that caches anything; `probe` and later crates reuse them.

mod cache;
mod decode;
mod error;
mod hash;
mod mmap;
pub mod peaks;
pub mod wav;

pub use cache::CacheDir;
pub use decode::{DecodeProgress, DecodeRequest, Decoded, Decoder, Purpose, to_float_rf64};
pub use error::PcmError;
pub use hash::{InputHash, PARTIAL_CHUNK};
pub use mmap::{MappedBytes, PcmFile};
pub use peaks::{PeakLevel, PeakPyramid};
pub use wav::{Rf64Writer, SampleFormat, WavInfo};

/// Peak level in dBFS of a slice (−∞ for silence).
pub fn peak_dbfs(samples: &[f32]) -> f32 {
    let p = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    20.0 * p.log10()
}
