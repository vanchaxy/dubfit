//! Approval gates: `render`, `mux`, overwriting a file and
//! deleting files never run straight from a request. The [`Approver`] of
//! the front end decides at once (CLI `--yes`, an interactive prompt) or
//! defers: the call then returns `pending_approval` with a summary (the
//! render plan with its encode budget, or the mux plan), and the operation
//! runs only after `approve(id)`.
//!
//! Pending approvals are stored in the project file (meta `approvals`),
//! so `dubfit approve ID` in a terminal can approve what Claude asked for
//! through a headless MCP server.

use project::Actor;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::types::{MuxReq, RenderReq, SubsShiftReq};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GateKind {
    Render,
    Mux,
    Overwrite,
    Delete,
}

/// The operation waiting for approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GatedOp {
    Render(RenderReq),
    /// Several renders under one approval.
    RenderBatch {
        renders: Vec<RenderReq>,
    },
    Mux(Box<MuxReq>),
    SubsShift(SubsShiftReq),
    CacheClear,
}

impl GatedOp {
    pub fn name(&self) -> &'static str {
        match self {
            GatedOp::Render(_) => "render",
            GatedOp::RenderBatch { .. } => "render_batch",
            GatedOp::Mux(_) => "mux",
            GatedOp::SubsShift(_) => "subs_shift",
            GatedOp::CacheClear => "cache_clear",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
}

/// One gated request (what an approval dialog shows).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: u64,
    pub kinds: Vec<GateKind>,
    /// The plan: units + encode budget + commands, or the mux plan.
    pub summary: String,
    /// What the request does, structured for words: `what` (`render`,
    /// `mux`, `overwrite`, `delete`) and its facts, taken when the request
    /// was made.
    #[serde(default)]
    pub plain: serde_json::Value,
    pub op: GatedOp,
    /// Who asked.
    pub actor: Actor,
    pub batch: Option<String>,
    pub created_ts: i64,
    pub state: ApprovalState,
    /// Job started on approval.
    #[serde(default)]
    pub job_id: Option<i64>,
}

/// The listing form (`approvals_list`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ApprovalInfo {
    pub id: u64,
    pub op: String,
    pub kinds: Vec<GateKind>,
    pub summary: String,
    #[serde(default)]
    pub plain: serde_json::Value,
    pub actor: String,
    pub state: ApprovalState,
    pub job_id: Option<i64>,
    #[serde(default)]
    pub created_ts: i64,
}

impl From<&ApprovalRequest> for ApprovalInfo {
    fn from(r: &ApprovalRequest) -> Self {
        Self {
            id: r.id,
            op: r.op.name().into(),
            kinds: r.kinds.clone(),
            summary: r.summary.clone(),
            plain: r.plain.clone(),
            actor: r.actor.as_str().into(),
            state: r.state,
            job_id: r.job_id,
            created_ts: r.created_ts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Run now.
    Approve,
    /// Refuse.
    Deny(String),
    /// Return `pending_approval`; run on `approve(id)`.
    Defer,
}

/// The pluggable approval policy of a front end.
///
/// * CLI: [`AutoApprove`] with `--yes`, an interactive prompt otherwise
///   (`cli::PromptApprover`), [`DeferAll`] when stdin is not a terminal.
/// * MCP headless: [`DeferAll`]; `approve` by the MCP client is allowed
///   only with `--allow-render`.
/// * GUI: an approver that queues a dialog and returns `Defer`, then
///   calls `Api::approve` / `Api::deny` from the dialog.
pub trait Approver: Send + Sync {
    /// A gated operation was requested.
    fn review(&self, req: &ApprovalRequest) -> Decision;
    /// May `actor` approve the pending `req` through `Api::approve`?
    fn may_approve(&self, req: &ApprovalRequest, actor: Actor) -> bool;
}

/// Approves everything (`--yes`).
pub struct AutoApprove;

impl Approver for AutoApprove {
    fn review(&self, _: &ApprovalRequest) -> Decision {
        Decision::Approve
    }
    fn may_approve(&self, _: &ApprovalRequest, _: Actor) -> bool {
        true
    }
}

/// Defers everything; `approve` is allowed to the user, and to MCP only
/// when `allow_mcp` (`dubfit mcp --allow-render`).
pub struct DeferAll {
    pub allow_mcp: bool,
}

impl Approver for DeferAll {
    fn review(&self, _: &ApprovalRequest) -> Decision {
        Decision::Defer
    }
    fn may_approve(&self, _: &ApprovalRequest, actor: Actor) -> bool {
        actor != Actor::Mcp || self.allow_mcp
    }
}

/// Denies everything.
pub struct DenyAll;

impl Approver for DenyAll {
    fn review(&self, _: &ApprovalRequest) -> Decision {
        Decision::Deny("approvals are disabled".into())
    }
    fn may_approve(&self, _: &ApprovalRequest, _: Actor) -> bool {
        false
    }
}
