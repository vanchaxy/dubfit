//! The MCP Streamable HTTP server inside the desktop app: the same user
//! config port and token as `dubfit mcp --http`, sharing the app's `Api`
//! (project, jobs, approvals).

use dubfit_core::Api;
use mcp::http::HttpServer;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpStatus {
    Off,
    Running {
        url: String,
        /// Set when the configured port couldn't be bound: why, and that
        /// this port is used instead.
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Failed {
        error: String,
    },
}

pub struct McpHost {
    pub status: McpStatus,
    pub port: u16,
    pub token: String,
    handle: Option<HttpServer>,
}

impl Default for McpHost {
    fn default() -> Self {
        Self {
            status: McpStatus::Off,
            port: mcp::config::DEFAULT_PORT,
            token: String::new(),
            handle: None,
        }
    }
}

impl McpHost {
    /// Reads port + token from the user config (creating the token on
    /// first use; `port` overrides and is saved) and binds 127.0.0.1.
    pub fn start(&mut self, rt: &tokio::runtime::Handle, api: &Api, port: Option<u16>) {
        self.stop(rt);
        let cfg = mcp::config::config_path()
            .map_err(|e| e.to_string())
            .and_then(|p| {
                mcp::config::UserConfig::mcp_settings(&p, port).map_err(|e| e.to_string())
            });
        let cfg = match cfg {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(target: "mcp", "MCP server: user config: {e}");
                self.status = McpStatus::Failed {
                    error: format!("user config: {e}"),
                };
                return;
            }
        };
        self.port = cfg.port;
        applog::register_secret(&cfg.token);
        self.token = cfg.token.clone();
        match rt.block_on(HttpServer::start_with_fallback(
            api.clone(),
            cfg.port,
            cfg.token,
        )) {
            Ok((h, failed)) => {
                self.port = h.addr.port();
                let note = (!failed.is_empty()).then(|| {
                    format!(
                        "{} Using port {} instead; copy the connection command again for Claude.",
                        failed[0], self.port
                    )
                });
                tracing::info!(target: "mcp", "MCP server listening on {}", h.url);
                if let Some(n) = &note {
                    tracing::warn!(target: "mcp", "{n}");
                }
                self.status = McpStatus::Running {
                    url: h.url.clone(),
                    note,
                };
                self.handle = Some(h);
            }
            Err(error) => {
                tracing::error!(target: "mcp", "MCP server did not start: {error}");
                self.status = McpStatus::Failed { error }
            }
        }
    }

    pub fn stop(&mut self, rt: &tokio::runtime::Handle) {
        if let Some(h) = self.handle.take() {
            rt.block_on(h.shutdown());
        }
        self.status = McpStatus::Off;
    }

    /// The `claude mcp add` command for this server.
    pub fn claude_command(&self) -> String {
        let url = match &self.status {
            McpStatus::Running { url, .. } => url.clone(),
            _ => format!("http://127.0.0.1:{}/mcp", self.port),
        };
        format!(
            "claude mcp add --transport http dubfit {url} --header \"Authorization: Bearer {}\"",
            self.token
        )
    }
}
