//! Tools over MCP are status-only: no tool downloads, installs,
//! updates or copies anything, and `tools_status` lists every package's
//! source and verification.

use std::sync::Arc;

use dubfit_core::{Api, DeferAll};
use mcp::DubfitServer;
use serde_json::json;

#[test]
fn no_mcp_tool_downloads() {
    for t in mcp::tools() {
        let n = t.name.to_string();
        assert!(
            !["install", "update", "download", "apple", "fetch"]
                .iter()
                .any(|w| n.contains(w)),
            "MCP tool {n} would change the tools"
        );
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let api = Api::new(rt.handle(), 1, Arc::new(DeferAll { allow_mcp: false }));
    let tmp = tempfile::tempdir().unwrap();
    api.tools_use(None, Some(tmp.path().to_path_buf()), None);
    let s = DubfitServer::new(api);
    let v = s.call("tools_status", json!({})).unwrap();
    let pkgs = v["packages"].as_array().unwrap();
    assert!(pkgs.len() >= 12);
    let dee = pkgs.iter().find(|p| p["name"] == "dee").unwrap();
    assert_eq!(dee["installable"], false);
    assert!(dee["download_page"].is_string());
    assert!(
        pkgs.iter()
            .filter(|p| p["installable"] == true)
            .all(|p| p["verification"].is_string())
    );
    assert!(
        s.call("tools_install", json!({ "package": "sox" }))
            .is_err()
    );
}
