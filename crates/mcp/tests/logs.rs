//! The session log, job logs and app log lines over the MCP handler. Needs no
//! media or tools (only `/bin/sh` for the job).

use std::sync::Arc;
use std::time::Duration;

use dubfit_core::{Api, DeferAll};
use mcp::DubfitServer;
use serde_json::json;

fn api(rt: &tokio::runtime::Runtime) -> Api {
    Api::new(rt.handle(), 2, Arc::new(DeferAll { allow_mcp: false }))
}

/// One test, so the data folder override and the app settings it writes
/// are not shared with a parallel test.
#[test]
fn session_calls_are_recorded_per_project_and_job_logs_read_back() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let d = tempfile::tempdir().unwrap();
    applog::set_data_dir(Some(d.path().join("data")));
    applog::install();
    applog::set_level(applog::Level::Info);
    let api = api(&rt);
    let s1 = DubfitServer::new(api.clone());
    let p = d.path().join("s.dubfit");

    // ------------------------------------------------ session_calls_are_recorded_per_project
    s1.call("project_create", json!({ "path": p })).unwrap();
    s1.call("project_info", json!({})).unwrap();
    let e = s1.call("review_list", json!({})).unwrap_err();
    assert!(e["kind"].is_string(), "{e}");
    let tok = "0123456789abcdef0123456789abcdefXYZ";
    applog::register_secret(tok);
    s1.call("log_recent", json!({ "search": "nothing", "token": tok }))
        .unwrap();
    let log = s1.call("session_log", json!({})).unwrap();
    assert_eq!(log["session"], s1.session_id());
    let calls = log["calls"].as_array().unwrap();
    let tools: Vec<&str> = calls.iter().map(|c| c["tool"].as_str().unwrap()).collect();
    assert_eq!(
        tools,
        [
            "project_create",
            "project_info",
            "review_list",
            "log_recent"
        ]
    );
    assert_eq!(calls[0]["ok"], true);
    assert_eq!(calls[0]["actor"], "mcp");
    assert_eq!(calls[2]["ok"], false);
    assert_eq!(calls[2]["error_kind"], e["kind"]);
    assert_eq!(calls[3]["args"]["token"], "<redacted>");
    assert!(calls[0]["ms"].is_u64() && calls[0]["args"]["path"].is_string());
    // A second session has its own id; both are listed.
    let s2 = DubfitServer::new(api.clone());
    s2.call("history_list", json!({})).unwrap();
    assert_ne!(s1.session_id(), s2.session_id());
    let ss = s2.call("session_log", json!({ "sessions": true })).unwrap();
    let ss = ss["sessions"].as_array().unwrap();
    assert_eq!(ss.len(), 2, "{ss:?}");
    assert_eq!(ss[0]["calls"], 4);
    assert_eq!(ss[0]["errors"], 1);
    // Off: nothing more is recorded.
    applog::AppSettings {
        mcp_session_log: false,
        ..Default::default()
    }
    .save()
    .unwrap();
    s2.call("project_info", json!({})).unwrap();
    let l2 = s2.call("session_log", json!({})).unwrap();
    assert_eq!(l2["calls"].as_array().unwrap().len(), 1);
    applog::AppSettings::default().save().unwrap();

    // ------------------------------------------------ job_log_and_log_recent_over_mcp
    if std::path::Path::new("/bin/sh").exists() {
        let id = api.jobs().submit(
            jobs::JobSpec::new("render", "a test render"),
            Box::new(|ctx| {
                ctx.progress(0.1, "decoding");
                let _ = tools::ToolCommand::new("/bin/sh")
                    .args(["-c", "echo frame 1; echo bad >&2; exit 1"])
                    .cancel_token(ctx.cancel_token().clone())
                    .run();
                ctx.progress(0.6, "encoding");
                Ok(jobs::JobOutput::default())
            }),
        );
        rt.block_on(api.jobs().wait(id, Some(Duration::from_secs(20))))
            .unwrap();
        let j = s1.call("job_log", json!({ "id": id })).unwrap();
        let st: Vec<&str> = j["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(st, ["decoding", "encoding"]);
        assert_eq!(j["runs"][0]["exit_code"], 1);
        assert!(j["text"].as_str().unwrap().contains("(exit 1, "), "{j}");
        let t = s1.call("job_log", json!({ "id": id, "tail": 1 })).unwrap();
        assert_eq!(t["runs"][0]["lines"].as_array().unwrap().len(), 1);
        let lr = s1
            .call("log_recent", json!({ "job": id, "area": "tools" }))
            .unwrap();
        let lines = lr["lines"].as_array().unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l["message"].as_str().unwrap().starts_with("sh exit 1")),
            "{lr}"
        );
        assert!(
            lines
                .iter()
                .all(|l| l["seq"].is_u64() && l["level"].is_string())
        );
        let all = s1.call("log_recent", json!({ "lines": 2000 })).unwrap();
        assert!(!all.to_string().contains(tok), "the token never shows");
        let mcp = s1
            .call(
                "log_recent",
                json!({ "area": "mcp", "search": "project_create" }),
            )
            .unwrap();
        assert!(!mcp["lines"].as_array().unwrap().is_empty(), "{mcp}");
    }
    applog::set_data_dir(None);
}
