//! `core::Api`: the one facade over the pipeline crates that
//! the CLI, the MCP server and the GUI all drive, so a human and Claude
//! always do things the same way.
//!
//! * Typed requests/responses ([`types`]) with JSON Schema.
//! * Mutating calls record history as `User`, `Mcp` or `Auto`, in the
//!   caller's batch ([`Caller`]); a whole MCP batch reverts at once.
//! * Long operations (analyze, render, retime, mux, QC) run as [`jobs`]
//!   and return a job id.
//! * Gated operations go through the front end's [`approval::Approver`].
//!
//! The pipeline itself lives in [`pipeline::Session`] and [`release`].

pub mod ads;
pub mod api;
pub mod approval;
pub mod classifier;
pub mod corpus;
pub mod drift;
pub mod editor;
pub mod fonts;
pub mod jobtimes;
pub mod layout_mux;
pub mod mediainfo;
pub mod mux_extras;
pub mod pauses;
pub mod pipeline;
pub mod pool;
pub mod predict;
pub mod provenance;
pub mod refcheck;
pub mod release;
pub mod roles;
pub mod season;
pub mod sessions;
pub mod speedpitch;
pub mod steps;
pub mod subads;
pub mod subedit;
pub mod subrender;
pub mod subsync;
pub mod subtext;
pub mod synchand;
pub mod syncstages;
pub mod types;
pub mod workflow;

pub use ::ads::llm::AD_PROMPT;
pub use api::{Api, ApiError, ApiEvent, ApiResult, Caller, Player, Reply};
pub use approval::{
    ApprovalInfo, ApprovalRequest, ApprovalState, Approver, AutoApprove, Decision, DeferAll,
    DenyAll, GateKind, GatedOp,
};
pub use jobs::{JobRecord, JobState};
pub use project::Actor;
/// The request an approved tool download shows (`Api::tools_install`).
pub use tools::download::DownloadRequest;
