//! `dubfit mcp --stdio` starts and answers a raw JSON-RPC `initialize` +
//! `tools/list` exchange (what `claude mcp add … -- dubfit mcp --stdio`
//! does first).

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[test]
fn mcp_stdio_initialize_and_list_tools() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dubfit"))
        .env(
            "DUBFIT_DATA_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/dubfit-data"),
        )
        .args(["mcp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut send = |v: Value| {
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    };
    let recv = |id: i64| -> Value {
        let t0 = Instant::now();
        loop {
            let left = Duration::from_secs(20).saturating_sub(t0.elapsed());
            let line = rx
                .recv_timeout(left)
                .expect("reply from dubfit mcp --stdio");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    };
    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1.0"}
        }}),
    );
    let init = recv(1);
    assert_eq!(init["result"]["serverInfo"]["name"], "dubfit", "{init}");
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "{init}"
    );
    assert!(
        init["result"]["capabilities"]["resources"].is_object(),
        "{init}"
    );
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}));
    let list = recv(2);
    let tools = list["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names.len(), mcp::tools().len());
    for want in [
        "project_create",
        "sources_import",
        "analyze_sync",
        "render_plan",
        "render",
        "qc_run",
        "mux",
        "history_list",
        "revert",
        "jobs_list",
        "job_status",
        "job_cancel",
        "approve",
        "player_seek",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
    }
    // A call without a project still carries history_node_id.
    send(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "history_list", "arguments": {}}}));
    let r = recv(3);
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    let v: Value = serde_json::from_str(text).unwrap();
    assert!(v.get("history_node_id").is_some(), "{v}");
    assert_eq!(r["result"]["isError"], true);
    drop(send);
    let _ = child.kill();
    let _ = child.wait();
}
