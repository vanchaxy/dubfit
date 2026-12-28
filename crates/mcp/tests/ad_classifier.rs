//! The in-app ad classifier is status-only over MCP; no tool sets it or its
//! key, and the status never holds the key.

use std::sync::Arc;

use dubfit_core::{Api, DeferAll};
use mcp::DubfitServer;
use serde_json::json;

#[test]
fn ad_classifier_status_only() {
    let names: Vec<String> = mcp::tools().iter().map(|t| t.name.to_string()).collect();
    assert!(names.iter().any(|n| n == "ad_classifier_status"));
    for n in &names {
        assert!(
            !(n.contains("classifier") || n.contains("secret") || n.contains("api_key"))
                || n == "ad_classifier_status",
            "MCP tool {n} could change the classifier or read its key"
        );
    }
    let tmp = tempfile::tempdir().unwrap();
    applog::set_data_dir(Some(tmp.path().join("data")));
    tools::secrets::set_store(Arc::new(tools::secrets::MemoryStore::new()));
    let key = "test-only-mcp-key-not-real-1";
    tools::secrets::store()
        .set(tools::secrets::AD_CLASSIFIER, key)
        .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let api = Api::new(rt.handle(), 1, Arc::new(DeferAll { allow_mcp: false }));
    api.ad_classifier_set(
        &dubfit_core::Caller::user(),
        &applog::AdClassifierSettings {
            mode: "preset".into(),
            preset: "openrouter".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let s = DubfitServer::new(api);
    let v = s.call("ad_classifier_status", json!({})).unwrap();
    assert_eq!(v["by"], "llm:openrouter/openai/gpt-4o-mini");
    assert_eq!(v["key_set"], true);
    assert_eq!(v["sends_text_off_this_computer"], true);
    assert_eq!(v["base_url"], "https://openrouter.ai/api/v1");
    assert!(!v.to_string().contains(key));
    // The GUI's own calls are not MCP tools.
    assert!(
        s.call("app_ad_classifier_key", json!({ "key": "x" }))
            .is_err()
    );
    assert!(
        s.call("app_ad_classifier_set", json!({ "mode": "off" }))
            .is_err()
    );
    applog::set_data_dir(None);
}
