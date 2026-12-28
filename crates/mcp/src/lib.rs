//! The Dub Fitter MCP server on `rmcp`.
//!
//! * `dubfit mcp --stdio`: headless, one session over stdin/stdout.
//! * `dubfit mcp --http [--port N]`: Streamable HTTP on `127.0.0.1` only,
//!   with a bearer token stored in the user config ([`config`]). The GUI
//!   runs [`http::HttpServer`] in its own process.
//!
//! Every tool is listed ([`server::tools`]), including the season, ads and
//! provenance tools; the player tools answer "GUI not
//! attached" until the GUI attaches a `Player`. Every reply carries
//! `history_node_id`.

pub mod config;
pub mod http;
pub mod server;

use dubfit_core::Api;
use rmcp::ServiceExt;

pub use server::{AD_PROMPT, DubfitServer, dispatch, tools};

/// Serves one MCP session on stdin/stdout until the client disconnects.
pub async fn serve_stdio(api: Api) -> Result<(), String> {
    let svc = DubfitServer::new(api)
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| e.to_string())?;
    svc.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
