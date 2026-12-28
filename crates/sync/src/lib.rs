//! Sync analysis → MatchMap.
//!
//! * Stage A ([`fingerprint`]): chromaprint sub-fingerprints and windowed
//!   Hough voting give a coarse offset per 20 s dub window.
//! * Stage B ([`anchors`]): GCC-PHAT ([`gcc`]) on 8 s chunks around the coarse
//!   offsets gives fine anchors.
//! * Stage C ([`speed`]): Theil–Sen slope, snapped to a standard ratio.
//! * Stage D ([`segment`]): PELT on the offset track → matched intervals,
//!   with diff-style gap classification.
//! * Stage E ([`refine`]): boundaries refined at 48 kHz.
//! * Variable speed ([`vspeed`]): when the constant-speed result shows
//!   stretches at other speeds, piecewise offset **and** speed segments,
//!   each with its exact ratio and pitch class ([`pitch`]).
//!
//! All MatchMap times are **stream-frame time** (see [`model`] docs).

pub mod activity;
mod analyze;
pub mod anchors;
mod error;
pub mod fingerprint;
pub mod gcc;
pub mod model;
pub mod onset;
mod params;
pub mod pitch;
pub mod refcheck;
pub mod refine;
pub mod segment;
pub mod signal;
mod source;
pub mod speed;
pub mod stats;
pub mod vspeed;

pub use analyze::{
    FIXED_PSR, Progress, SyncInput, TrackInput, analyze, analyze_tracks, analyze_tracks_with,
    analyze_window, analyze_with,
};
pub use error::SyncError;
pub use fingerprint::CoarseWindow;
pub use model::*;
pub use params::*;
pub use signal::Signal;
pub use source::*;
