//! The CLI's approval policy: `--yes` approves, a terminal gets a y/N
//! prompt showing the plan, anything else defers (the request stays
//! pending for `dubfit approve ID`).

use std::io::{BufRead, IsTerminal, Write};

use dubfit_core::{Actor, ApprovalRequest, Approver, AutoApprove, Decision, DeferAll};

/// Asks on the terminal.
pub struct PromptApprover;

impl Approver for PromptApprover {
    fn review(&self, req: &ApprovalRequest) -> Decision {
        let mut err = std::io::stderr();
        let _ = writeln!(err, "{}", req.summary);
        let _ = write!(err, "approve {} ({:?})? [y/N] ", req.op.name(), req.kinds);
        let _ = err.flush();
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line).is_err() {
            return Decision::Defer;
        }
        match line.trim().to_lowercase().as_str() {
            "y" | "yes" => Decision::Approve,
            _ => Decision::Deny("declined at the prompt".into()),
        }
    }

    fn may_approve(&self, _: &ApprovalRequest, _: Actor) -> bool {
        true
    }
}

/// `--yes` → approve; a terminal → prompt; otherwise defer (`dubfit approve
/// ID` later).
pub fn for_cli(yes: bool) -> std::sync::Arc<dyn Approver> {
    if yes {
        std::sync::Arc::new(AutoApprove)
    } else if std::io::stdin().is_terminal() {
        std::sync::Arc::new(PromptApprover)
    } else {
        std::sync::Arc::new(DeferAll { allow_mcp: false })
    }
}
