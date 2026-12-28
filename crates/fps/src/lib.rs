//! fps conversion: the retime path.
//!
//! 1. [`decode_dub`]: the whole dub to float (eac3to for Dolby/DTS, ffmpeg
//!    for AAC/FLAC/PCM), addressed in stream-frame samples.
//! 2. [`retimed_dub`]: libsoxr (vendored, VHQ steep, double precision) at
//!    the EDL's exact rational ratio, cached.
//! 3. The EDL (`edl::Mode::Retime`, one-sample grid) rendered at sample
//!    precision through `patch::OutputModel` (fills, gains, crossfades).
//! 4. [`clip_guard`]: 4× true peak; minimal static gain to −1 dBTP only
//!    above −0.3 dBTP, dialnorm moved by the same gain.
//! 5. [`pitch_check`]: log-frequency (chroma-resolution) cross-correlation
//!    against the reference over matched passages.
//! 6. One encode per output track ([`choose_output`]: the codec table with
//!    the DTS and channel-count rules), frame-aligned to output sample 0.

pub mod codec;
pub mod dsp;
pub mod encode;
mod error;
pub mod pipeline;
pub mod pitch;
pub mod policy;
pub mod tempo;

pub use codec::{
    OutCodec, OutputChoice, OutputTarget, Role, SourceDesc, channel_label, choose_output,
    codec_label,
};
pub use dsp::{
    ClipGuard, RetimeStats, StageStats, TruePeakMeter, clip_guard, render_stage, retime_to_file,
};
pub use encode::{EncoderChoice, TrackEncode, encode_track};
pub use error::FpsError;
pub use pipeline::{
    DecodedDub, ItemPitch, RESAMPLER, RetimeJob, RetimePlan, RetimeRecord, compat_path, decode_dub,
    decode_dub_native, dub_ranges, edl_ratio, plan, plan_ratio, retimed_dub, run, source_desc,
};
pub use pitch::{PitchParams, PitchResult, pitch_check};
pub use policy::{EditFacts, FormatFacts, FormatPolicy, format_policy};
pub use resample::Ratio;
pub use tempo::{TempoPcm, TempoRecord, prepare_tempo, tempo_dir};
