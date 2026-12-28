//! Render planner and executor.

mod error;
pub mod exec;
pub mod plan;

pub use error::RenderError;
pub use exec::{PatchRecord, RenderInputs, RenderOutput, default_threads, execute};
pub use plan::{Budget, Plan, PlannedJoin, RenderSettings, Unit, plan};
