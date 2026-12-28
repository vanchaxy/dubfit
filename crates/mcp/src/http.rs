//! Streamable HTTP on `127.0.0.1:<port>/mcp`, protected by a bearer token.
//!
//! Lifecycle (the GUI runs this in-process): [`HttpServer::start`]
//! binds and serves in the background; [`HttpServer::shutdown`] stops it
//! (or drop the handle's `cancel`).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use dubfit_core::Api;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

use crate::server::DubfitServer;

pub struct HttpServer {
    pub addr: SocketAddr,
    pub url: String,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

fn eq_ct(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

async fn auth(token: Arc<String>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| eq_ct(t.trim().as_bytes(), token.as_bytes()));
    if ok {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "missing or wrong bearer token (see the dubfit user config)",
        )
            .into_response()
    }
}

impl HttpServer {
    /// Binds `127.0.0.1:port` (0 = any free port) and serves.
    pub async fn start(api: Api, port: u16, token: String) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
        Self::start_on(api, listener, token).await
    }

    /// Binds the configured port, else the default, else a fallback
    /// (`config::bind_first`); returns the server and, when it fell back,
    /// why the earlier ports failed (in words). Fails with every port's
    /// reason when none binds.
    pub async fn start_with_fallback(
        api: Api,
        port: u16,
        token: String,
    ) -> Result<(Self, Vec<String>), String> {
        let words = |f: Vec<(u16, std::io::Error)>| -> Vec<String> {
            f.into_iter()
                .map(|(p, e)| {
                    crate::config::bind_error_words(p, &e, crate::config::port_answers(p))
                })
                .collect()
        };
        match crate::config::bind_first(port, |p| std::net::TcpListener::bind(("127.0.0.1", p))) {
            Ok((_, l, failed)) => Self::start_on(api, l, token)
                .await
                .map(|s| (s, words(failed)))
                .map_err(|e| e.to_string()),
            Err(failed) => Err(words(failed).into_iter().next().unwrap_or_default()),
        }
    }

    /// Serves on a bound loopback listener.
    pub async fn start_on(
        api: Api,
        listener: std::net::TcpListener,
        token: String,
    ) -> std::io::Result<Self> {
        let cancel = CancellationToken::new();
        let mut cfg = StreamableHttpServerConfig::default();
        cfg.cancellation_token = cancel.child_token();
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let addr = listener.local_addr()?;
        cfg.allowed_hosts = vec![
            "localhost".into(),
            "127.0.0.1".into(),
            format!("localhost:{}", addr.port()),
            format!("127.0.0.1:{}", addr.port()),
        ];
        let svc: StreamableHttpService<DubfitServer, LocalSessionManager> =
            StreamableHttpService::new(
                move || Ok(DubfitServer::new(api.clone())),
                Default::default(),
                cfg,
            );
        applog::register_secret(&token);
        let token = Arc::new(token);
        let router =
            axum::Router::new()
                .nest_service("/mcp", svc)
                .layer(axum::middleware::from_fn(
                    move |req: Request, next: Next| auth(token.clone(), req, next),
                ));
        let c = cancel.clone();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move { c.cancelled_owned().await })
                .await;
        });
        Ok(Self {
            addr,
            url: format!("http://127.0.0.1:{}/mcp", addr.port()),
            cancel,
            task,
        })
    }

    /// Stops accepting requests and ends the sessions.
    pub async fn shutdown(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }

    /// Serves until the server stops (Ctrl-C handling is the caller's).
    pub async fn wait(self) {
        let _ = self.task.await;
    }
}
