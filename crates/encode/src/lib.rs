//! Encoders.
//!
//! * [`encoders`]: qaac, deew/DEE (pinned flags), eac3to DTS, and the
//!   [`FakeEncoder`] test double.
//! * [`params`]: source parameters measured from the stream.
//! * [`calibrate`]: impulse calibration of the encoder delay (cached).
//! * [`silence`]: cached silence units (Dolby via DEE; AAC via the AAC
//!   encoder).
//! * [`patch_encode`]: frame-aligned patch encodes with pre/post-roll.

pub mod calibrate;
pub mod encoders;
mod error;
pub mod params;
pub mod patch_encode;
pub mod silence;
pub mod wav;

pub use calibrate::{Calibration, DecodedEs, EsDecoder, FfmpegEsDecoder, calibrate};
pub use encoders::{
    Arg, DEEW_PINNED_FLAGS, DeewEncoder, EAC3TO_DTS_MIN, Eac3toDtsEncoder, EncodeLog, Encoder,
    FakeEncoder, QaacEncoder, StandInEncoder,
};
pub use error::EncodeError;
pub use params::{EncodeParams, TargetCodec};
pub use patch_encode::{EncodedPatch, PatchSpan, encode_patch};
pub use silence::{DtsSilence, SilenceFrame, dts_copied_silence, silence_unit};
