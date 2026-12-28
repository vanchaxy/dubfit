//! Edit Decision List.
//!
//! * [`model`]: [`Edl`] and [`EdlItem`] on the output timeline (the
//!   reference's stream-frame samples).
//! * [`derive`]: MatchMap → frame-snapped EDL + review items + residuals.
//! * [`ops`]: deterministic edit ops ([`EdlOp`]) used by the history.
//! * [`review`]: review items with precomputed alternatives.

pub mod derive;
pub mod drift;
mod error;
pub mod model;
pub mod ops;
pub mod predict;
pub mod review;

pub use derive::{
    DeriveOptions, Derived, MAX_PATCH_JOINS, MAX_PATCH_PERCENT, Residual, SpeedPlan, SpeedStrategy,
    Split, derive, needs_tempo, retimed_map, speed_plan, split_speed,
};
pub use drift::{DriftChoice, DriftOptions, DriftPlans, FrameCopyModel, FrameCopyPlan, FrameFix};
pub use error::EdlError;
pub use model::{Edl, EdlItem, Gains, Mode, Samples, Speed};
pub use ops::EdlOp;
pub use predict::{SectionLevel, Stretch, StretchFix, StretchKind, SyncPrediction};
pub use review::{ReviewItem, ReviewKind, ReviewOption};
