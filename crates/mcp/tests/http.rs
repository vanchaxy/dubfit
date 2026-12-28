//! Streamable HTTP: 127.0.0.1 only, bearer token required; the token is
//! created once in the user config.

use std::sync::Arc;

use dubfit_core::{Api, DeferAll};
use mcp::config::{DEFAULT_PORT, UserConfig};
use mcp::http::HttpServer;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn post(addr: std::net::SocketAddr, token: Option<&str>) -> String {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_needs_the_token_and_binds_loopback() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("dubfit").join("config.toml");
    let m = UserConfig::mcp_settings(&cfg, None).unwrap();
    assert_eq!(m.port, DEFAULT_PORT);
    assert_eq!(m.token.len(), 64);
    // Stable across loads; a port override is saved.
    let m2 = UserConfig::mcp_settings(&cfg, Some(48_000)).unwrap();
    assert_eq!((m2.token.as_str(), m2.port), (m.token.as_str(), 48_000));
    assert_eq!(UserConfig::mcp_settings(&cfg, None).unwrap().port, 48_000);

    let api = Api::new(
        &tokio::runtime::Handle::current(),
        1,
        Arc::new(DeferAll { allow_mcp: false }),
    );
    let srv = HttpServer::start(api, 0, m.token.clone()).await.unwrap();
    assert!(srv.addr.ip().is_loopback());
    let no = post(srv.addr, None).await;
    assert!(no.starts_with("HTTP/1.1 401"), "{no}");
    let wrong = post(srv.addr, Some("nope")).await;
    assert!(wrong.starts_with("HTTP/1.1 401"), "{wrong}");
    let yes = post(srv.addr, Some(&m.token)).await;
    assert!(yes.starts_with("HTTP/1.1 200"), "{yes}");
    assert!(yes.contains("\"dubfit\""), "{yes}");
    srv.shutdown().await;
}
