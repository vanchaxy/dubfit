//! Dub Fitter desktop app: a Tauri 2 shell around the web front end in
//! `ui/`. Everything the front end does goes through [`host::Host::call`],
//! which runs the MCP tool table (`mcp::dispatch`) as the user, so the UI
//! and Claude share one surface. The webview glue is Windows-only
//! (`win`); the rest is platform-neutral, so its tests run on any OS.

pub mod activity;
pub mod approver;
pub mod host;
pub mod mcp_host;
pub mod options;
pub mod player;
pub mod prefs;

#[cfg(windows)]
pub mod win;
