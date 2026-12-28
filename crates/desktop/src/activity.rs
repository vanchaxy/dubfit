//! What the top bar and the dock show besides the step screens: undo/redo
//! labels, the history in words, and Claude's activity (its recent
//! changes, running tasks and pending requests).

use dubfit_core::{Api, ApprovalState};
use jobs::JobState;
use project::{Actor, NodeInfo};
use serde_json::{Value, json};

/// A history node in words: its label when it has one, else the op
/// summary with the internal ids taken out.
pub fn node_text(n: &NodeInfo) -> String {
    if let Some(l) = &n.label
        && !l.is_empty()
    {
        return l.clone();
    }
    plain_summary(&n.summary)
}

/// Op summaries without labels → short phrases (no track ids, no enum
/// names).
pub fn plain_summary(s: &str) -> String {
    let s = s.trim();
    let starts = |p: &str| s.starts_with(p);
    if s == "init" {
        return "New project".into();
    }
    if starts("batch of ") {
        let n = s.trim_start_matches("batch of ");
        return if n == "1" {
            "1 change".into()
        } else {
            format!("{n} changes")
        };
    }
    if starts("accept analysis") {
        return "Analysis result".into();
    }
    if starts("resolve review") {
        return "Review decision".into();
    }
    if starts("edit") {
        return "Edit".into();
    }
    if starts("marker at") {
        // "marker at 601.200 s: note" → "Marker at 10:01: note".
        let rest = s.trim_start_matches("marker at ");
        if let Some((t, note)) = rest.split_once(" s: ")
            && let Ok(t) = t.trim().parse::<f64>()
        {
            let (m, x) = ((t / 60.0).floor() as u64, t % 60.0);
            let note = note.trim().trim_start_matches("Claude: ");
            return format!("Marker at {m}:{:02}: {note}", x.floor() as u64);
        }
        return "Add a marker".into();
    }
    if starts("remove marker") {
        return "Remove a marker".into();
    }
    if starts("add source") {
        // "add source #1 ukr.aac"
        let name = s.splitn(4, ' ').nth(3).unwrap_or("a file");
        return format!("Add {name}");
    }
    if starts("set layout") {
        return "Reorder the output tracks".into();
    }
    if starts("ads") {
        return "Ad and promo detection".into();
    }
    if starts("decision") {
        return "Decision".into();
    }
    if starts("label ad") {
        return "Ad decision".into();
    }
    if starts("accept subtitle sync") {
        return "Subtitle sync result".into();
    }
    if starts("subtitles ") {
        return "Subtitle sync method".into();
    }
    if starts("set settings") {
        return "Project settings".into();
    }
    if starts("confirm") {
        return "Confirm suggestions".into();
    }
    if s.ends_with("suggestion(s)") {
        return "Suggestions".into();
    }
    if starts("migrate legacy") {
        return "Upgrade an old project".into();
    }
    "Change".into()
}

fn actor_word(a: Actor) -> &'static str {
    match a {
        Actor::User => "you",
        Actor::Mcp => "claude",
        Actor::Auto => "auto",
    }
}

/// Undo / redo labels, the history in words, and Claude's activity.
pub fn activity(api: &Api) -> Value {
    let nodes = api.history_list().unwrap_or_default();
    let head = nodes.iter().find(|n| n.is_head);
    let undo = head.filter(|h| h.parent.is_some()).map(node_text);
    let redo = head.and_then(|h| {
        nodes
            .iter()
            .filter(|n| n.parent == Some(h.id))
            .max_by_key(|n| (n.ts, n.id))
            .map(node_text)
    });
    let mut hist: Vec<&NodeInfo> = nodes.iter().filter(|n| n.on_head_path).collect();
    hist.sort_by_key(|n| std::cmp::Reverse(n.id));
    let history: Vec<Value> = hist
        .iter()
        .take(200)
        .map(|n| {
            json!({
                "id": n.id,
                "ts": n.ts,
                "actor": actor_word(n.actor),
                "text": node_text(n),
                "current": n.is_head,
                "batch": n.batch,
                "checkpoint": n.label.as_deref().is_some_and(|l| l.starts_with("Checkpoint: ")),
                "branches": branches_at(&nodes, n.id),
            })
        })
        .collect();
    let other_branches = nodes.iter().filter(|n| !n.on_head_path).count();
    let claude_changes: Vec<Value> = {
        let mut c: Vec<&NodeInfo> = nodes.iter().filter(|n| n.actor == Actor::Mcp).collect();
        c.sort_by_key(|n| std::cmp::Reverse(n.id));
        c.iter()
            .take(20)
            .map(|n| json!({ "id": n.id, "ts": n.ts, "text": node_text(n), "batch": n.batch }))
            .collect()
    };
    // Claude's sessions (MCP batches), newest first: each one reverts as
    // one change.
    let sessions: Vec<Value> = {
        let mut by: Vec<(&str, Vec<&NodeInfo>)> = Vec::new();
        for n in nodes
            .iter()
            .filter(|n| n.actor == Actor::Mcp && n.on_head_path)
        {
            let Some(b) = n.batch.as_deref() else {
                continue;
            };
            match by.iter_mut().find(|(k, _)| *k == b) {
                Some((_, v)) => v.push(n),
                None => by.push((b, vec![n])),
            }
        }
        by.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().map(|n| n.ts).max()));
        by.into_iter()
            .map(|(b, mut v)| {
                v.sort_by_key(|n| std::cmp::Reverse(n.id));
                json!({
                    "batch": b,
                    "changes": v.len(),
                    "first_ts": v.iter().map(|n| n.ts).min(),
                    "last_ts": v.iter().map(|n| n.ts).max(),
                    "texts": v.iter().take(4).map(|n| node_text(n)).collect::<Vec<_>>(),
                })
            })
            .collect()
    };
    let jobs = api.jobs_list().unwrap_or_default();
    let claude_jobs: Vec<Value> = jobs
        .iter()
        .filter(|j| j.actor == "mcp" && matches!(j.state, JobState::Queued | JobState::Running))
        .map(|j| json!({ "id": j.id, "label": j.label, "progress": j.progress }))
        .collect();
    let approvals = api.approvals_list().unwrap_or_default();
    let requests: Vec<Value> = approvals
        .iter()
        .filter(|a| a.state == ApprovalState::Pending && a.actor == "mcp")
        .map(|a| json!({ "id": a.id, "summary": a.summary, "op": a.op }))
        .collect();
    let last_claude_ts = nodes
        .iter()
        .filter(|n| n.actor == Actor::Mcp)
        .map(|n| n.ts)
        .max();
    let pending = approvals
        .iter()
        .filter(|a| a.state == ApprovalState::Pending)
        .count();
    json!({
        "undo": undo,
        "redo": redo,
        "history": history,
        "other_branch_nodes": other_branches,
        "approvals_pending": pending,
        "claude": {
            "changes": claude_changes,
            "jobs": claude_jobs,
            "requests": requests,
            "sessions": sessions,
            "last_ts": last_claude_ts,
        },
    })
}

/// The alternatives that branch off at `id` (children not on the HEAD
/// path): each with its size and the newest node to go back to.
fn branches_at(nodes: &[NodeInfo], id: project::NodeId) -> Vec<Value> {
    nodes
        .iter()
        .filter(|c| c.parent == Some(id) && !c.on_head_path)
        .map(|c| {
            let mut sub = vec![c];
            let mut i = 0;
            while i < sub.len() {
                let p = sub[i].id;
                sub.extend(nodes.iter().filter(|n| n.parent == Some(p)));
                i += 1;
            }
            let tip = sub.iter().max_by_key(|n| (n.ts, n.id)).unwrap_or(&c);
            json!({ "changes": sub.len(), "first": node_text(c), "tip": tip.id, "tip_text": node_text(tip) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i64, parent: Option<i64>, on: bool, label: &str) -> NodeInfo {
        NodeInfo {
            id,
            parent,
            actor: Actor::User,
            ts: id,
            label: Some(label.into()),
            depth: 0,
            summary: String::new(),
            is_head: false,
            on_head_path: on,
            has_snapshot: false,
            batch: None,
        }
    }

    /// History tree: an undone branch of two changes off node 2 is offered
    /// as an alternative that leads to its newest change.
    #[test]
    fn branches_are_alternatives_with_their_tip() {
        let nodes = vec![
            node(1, None, true, "New project"),
            node(2, Some(1), true, "Add ukr.aac"),
            node(3, Some(2), false, "Cut 2 s at 5:00"),
            node(4, Some(3), false, "Fill 0.3 s at 0:00"),
            node(5, Some(2), true, "Confirm suggestions"),
        ];
        let b = branches_at(&nodes, 2);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0]["changes"], 2);
        assert_eq!(b[0]["tip"], 4);
        assert_eq!(b[0]["first"], "Cut 2 s at 5:00");
        assert!(branches_at(&nodes, 5).is_empty());
    }

    #[test]
    fn summaries_in_words_without_ids() {
        assert_eq!(plain_summary("add source #2 ukr.aac"), "Add ukr.aac");
        assert_eq!(plain_summary("batch of 12"), "12 changes");
        assert_eq!(plain_summary("track 2:0 properties"), "Change");
        assert_eq!(plain_summary("init"), "New project");
        assert_eq!(
            plain_summary("marker at 601.200 s: Claude: listen here"),
            "Marker at 10:01: listen here"
        );
        for s in ["strip 0:2", "include 1:0 (fit, jpn)", "move 0:3 to #1"] {
            assert!(!plain_summary(s).contains(':'), "{s}");
        }
    }
}
