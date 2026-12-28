//! The MCP session log: every MCP call recorded per project in the project
//! file's `mcp_calls` table, with its arguments redacted.

use std::path::Path;

use rusqlite::{Connection, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Calls kept per project (the newest).
pub const KEPT_CALLS: i64 = 5000;
/// Longer argument strings are cut.
pub const ARG_CHARS: usize = 500;
/// The error / summary text is cut at this many characters.
pub const SUMMARY_CHARS: usize = 300;

/// One recorded MCP call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpCall {
    #[serde(default)]
    pub id: i64,
    pub ts_ms: i64,
    pub session: String,
    pub actor: String,
    #[serde(default)]
    pub batch: Option<String>,
    pub tool: String,
    /// The arguments with secrets redacted and long strings cut.
    pub args: Value,
    pub ok: bool,
    /// The error kind when `ok` is false.
    #[serde(default)]
    pub error_kind: Option<String>,
    /// The error's first 300 characters, or what the reply holds.
    pub summary: String,
    #[serde(default)]
    pub job_id: Option<i64>,
    #[serde(default)]
    pub history_node_id: Option<i64>,
    pub ms: u64,
}

/// One session in the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionInfo {
    pub session: String,
    pub calls: usize,
    pub errors: usize,
    pub first_ms: i64,
    pub last_ms: i64,
    pub tools: Vec<String>,
}

/// `v` with the values of secret-looking keys replaced by `<redacted>`,
/// strings over [`ARG_CHARS`] cut, and registered secrets masked.
pub fn redact(v: &Value) -> Value {
    match v {
        Value::String(s) => {
            let s = applog::mask(s);
            Value::String(if s.chars().count() > ARG_CHARS {
                let mut t: String = s.chars().take(ARG_CHARS).collect();
                t.push('…');
                t
            } else {
                s
            })
        }
        Value::Array(a) => Value::Array(a.iter().map(redact).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| {
                    let x = if applog::is_secret_name(k) && !x.is_null() {
                        Value::String("<redacted>".into())
                    } else {
                        redact(x)
                    };
                    (k.clone(), x)
                })
                .collect(),
        ),
        x => x.clone(),
    }
}

/// The summary of a reply: on success the started job, a pending
/// approval or the reply's top-level keys.
pub fn summary_of(reply: &Value) -> (String, Option<i64>) {
    let job = reply.get("job_id").and_then(Value::as_i64).or_else(|| {
        reply
            .get("job")
            .and_then(|j| j.get("job_id"))
            .and_then(Value::as_i64)
    });
    if let Some(j) = job {
        return (format!("job {j} started"), Some(j));
    }
    if reply.get("pending_approval").is_some_and(|p| !p.is_null()) {
        return ("pending approval".into(), None);
    }
    let keys: Vec<&str> = reply
        .as_object()
        .map(|o| {
            o.keys()
                .map(String::as_str)
                .filter(|k| *k != "history_node_id")
                .take(8)
                .collect()
        })
        .unwrap_or_default();
    (cut(&format!("ok: {}", keys.join(", "))), None)
}

pub fn cut(s: &str) -> String {
    if s.chars().count() <= SUMMARY_CHARS {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(SUMMARY_CHARS).collect();
        t.push('…');
        t
    }
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS mcp_calls (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    session TEXT NOT NULL,
    call_json TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS mcp_calls_session ON mcp_calls(session);";

fn open(project: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(project)?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch(SCHEMA)?;
    Ok(c)
}

/// Appends `call` to the project's log (keeping the newest
/// [`KEPT_CALLS`]).
pub fn append(project: &Path, call: &McpCall) -> rusqlite::Result<()> {
    let c = open(project)?;
    c.execute(
        "INSERT INTO mcp_calls(ts, session, call_json) VALUES (?1, ?2, ?3)",
        params![
            call.ts_ms,
            call.session,
            serde_json::to_string(call).unwrap_or_default()
        ],
    )?;
    c.execute(
        "DELETE FROM mcp_calls WHERE id <= (SELECT MAX(id) FROM mcp_calls) - ?1",
        params![KEPT_CALLS],
    )?;
    Ok(())
}

/// The calls of `session` (all sessions when `None`), oldest first, at
/// most the newest `limit`.
pub fn calls(
    project: &Path,
    session: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<McpCall>> {
    let c = open(project)?;
    let mut out = Vec::new();
    let mut push = |id: i64, j: String| {
        if let Ok(mut x) = serde_json::from_str::<McpCall>(&j) {
            x.id = id;
            out.push(x);
        }
    };
    match session {
        Some(s) => {
            let mut st = c.prepare(
                "SELECT id, call_json FROM mcp_calls WHERE session = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![s, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for r in rows {
                let (id, j) = r?;
                push(id, j);
            }
        }
        None => {
            let mut st =
                c.prepare("SELECT id, call_json FROM mcp_calls ORDER BY id DESC LIMIT ?1")?;
            let rows = st.query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for r in rows {
                let (id, j) = r?;
                push(id, j);
            }
        }
    }
    out.reverse();
    Ok(out)
}

/// The sessions in the log, newest last.
pub fn sessions(project: &Path) -> rusqlite::Result<Vec<SessionInfo>> {
    let all = calls(project, None, KEPT_CALLS as usize)?;
    let mut v: Vec<SessionInfo> = Vec::new();
    for c in all {
        match v.iter_mut().find(|s| s.session == c.session) {
            Some(s) => {
                s.calls += 1;
                s.errors += usize::from(!c.ok);
                s.last_ms = c.ts_ms;
                if !s.tools.contains(&c.tool) {
                    s.tools.push(c.tool.clone());
                }
            }
            None => v.push(SessionInfo {
                session: c.session.clone(),
                calls: 1,
                errors: usize::from(!c.ok),
                first_ms: c.ts_ms,
                last_ms: c.ts_ms,
                tools: vec![c.tool.clone()],
            }),
        }
    }
    v.sort_by_key(|s| s.last_ms);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_secret_keys_and_cuts_long_strings() {
        let v = redact(&json!({
            "path": "x.mkv", "api_key": "sk-1", "nested": {"Token": "t"}, "long": "a".repeat(600), "n": 3
        }));
        assert_eq!(v["api_key"], "<redacted>");
        assert_eq!(v["nested"]["Token"], "<redacted>");
        assert_eq!(v["path"], "x.mkv");
        assert_eq!(v["n"], 3);
        assert_eq!(v["long"].as_str().unwrap().chars().count(), ARG_CHARS + 1);
        assert_eq!(
            summary_of(&json!({"job_id": 4, "kind": "render"})),
            ("job 4 started".into(), Some(4))
        );
        assert_eq!(
            summary_of(&json!({"a": 1, "history_node_id": 2})).0,
            "ok: a"
        );
    }
}
