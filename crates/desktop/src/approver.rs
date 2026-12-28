//! The desktop app's [`Approver`]: every gated request is deferred, so it
//! reaches the front end as `ApiEvent::ApprovalRequested` and waits for the
//! user's Approve / Deny there. Nothing is ever approved automatically;
//! Claude may approve its own requests only when the user turned that on.

use std::sync::atomic::{AtomicBool, Ordering};

use dubfit_core::{Actor, ApprovalRequest, Approver, Decision};

#[derive(Default)]
pub struct DesktopApprover {
    allow_mcp: AtomicBool,
}

impl DesktopApprover {
    pub fn new(allow_mcp: bool) -> Self {
        Self {
            allow_mcp: AtomicBool::new(allow_mcp),
        }
    }

    pub fn set_allow_mcp(&self, v: bool) {
        self.allow_mcp.store(v, Ordering::SeqCst);
    }

    pub fn allow_mcp(&self) -> bool {
        self.allow_mcp.load(Ordering::SeqCst)
    }
}

impl Approver for DesktopApprover {
    fn review(&self, _req: &ApprovalRequest) -> Decision {
        Decision::Defer
    }

    fn may_approve(&self, _req: &ApprovalRequest, actor: Actor) -> bool {
        actor != Actor::Mcp || self.allow_mcp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dubfit_core::{ApprovalState, GateKind, GatedOp};

    fn req(actor: Actor) -> ApprovalRequest {
        ApprovalRequest {
            id: 1,
            kinds: vec![GateKind::Render],
            summary: "RENDER".into(),
            plain: serde_json::Value::Null,
            op: GatedOp::CacheClear,
            actor,
            batch: None,
            created_ts: 0,
            state: ApprovalState::Pending,
            job_id: None,
        }
    }

    #[test]
    fn defers_everything_and_gates_claude() {
        let a = DesktopApprover::new(false);
        assert_eq!(a.review(&req(Actor::Mcp)), Decision::Defer);
        assert_eq!(a.review(&req(Actor::User)), Decision::Defer);
        assert!(a.may_approve(&req(Actor::Mcp), Actor::User));
        assert!(!a.may_approve(&req(Actor::Mcp), Actor::Mcp));
        a.set_allow_mcp(true);
        assert!(a.may_approve(&req(Actor::Mcp), Actor::Mcp));
    }
}
