//! Gap fill from the original audio.
//!
//! * [`channels`]: reference → dub layout (BS.775 Lo/Ro, identity, dual
//!   mono, no upmix).
//! * [`gain`]: STFT bed-gain estimation.
//! * [`place`]: quiet-point snapping of fill boundaries.
//! * [`model`]: the intended output PCM of an EDL with equal-power
//!   crossfades; patches (fills and bridges) are encoded from it with
//!   pre/post-roll (`encode::encode_patch`).
//! * [`speed`]: speed-mapped dub content, libsoxr at the exact ratio.

pub mod channels;
mod error;
pub mod gain;
pub mod model;
pub mod place;
pub mod source;
pub mod speed;

pub use channels::ChannelMap;
pub use error::PatchError;
pub use gain::{GainEstimate, GainParams, SideEstimate, estimate_gain};
pub use model::{OutputModel, TempoSource, item_fades};
pub use place::{PlaceParams, Placement, place_fill_boundaries, place_speed_joins};
pub use source::{FilePcm, PcmSource, VecPcm};
pub use speed::SpeedView;
