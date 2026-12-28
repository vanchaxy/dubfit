//! The app's back end: one tokio runtime, the `Api` with the desktop
//! approver, the MCP HTTP server, and [`Host::call`], the single entry the
//! front end uses (the MCP tool table as the user, plus a few `app_*`
//! calls that only make sense inside the app).

use std::sync::{Arc, Mutex};

use dubfit_core::{Api, Caller};
use serde_json::{Value, json};

use crate::approver::DesktopApprover;
use crate::mcp_host::McpHost;
use crate::options::Options;
use crate::player::{ClaudePlayer, EditorPlayer};
use crate::prefs::Prefs;

pub struct Host {
    rt: tokio::runtime::Runtime,
    pub api: Api,
    pub approver: Arc<DesktopApprover>,
    pub mcp: Mutex<McpHost>,
    pub player: Arc<EditorPlayer>,
    /// The video preview uses still frames only (smoke test: a native
    /// player window would not show in the screenshots).
    pub frames_only: bool,
    port: Option<u16>,
    prefs: Mutex<Prefs>,
    prefs_path: Option<std::path::PathBuf>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Host {
    /// Builds the runtime and the Api; starts the MCP server unless
    /// `--no-mcp`; opens the project given on the command line.
    pub fn new(opts: &Options) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .thread_name("dubfit-rt")
            .build()?;
        let prefs_path = opts.prefs.clone().or_else(Prefs::default_path);
        let prefs = prefs_path.as_deref().map(Prefs::load).unwrap_or_default();
        let approver = Arc::new(DesktopApprover::new(prefs.allow_mcp_approve));
        let api = Api::new(rt.handle(), jobs::default_workers(), approver.clone());
        let player = Arc::new(EditorPlayer::new(api.clone()));
        if prefs.audio_device.is_some() {
            player.set_device(prefs.audio_device.as_deref());
        }
        api.set_player(Some(Arc::new(ClaudePlayer(player.clone()))));
        let start_mcp = !opts.no_mcp && !prefs.mcp_disabled;
        let h = Self {
            rt,
            api,
            approver,
            mcp: Mutex::new(McpHost::default()),
            player,
            frames_only: false,
            port: opts.port,
            prefs: Mutex::new(prefs),
            prefs_path,
        };
        if start_mcp {
            h.start_mcp();
        }
        if let Some(p) = &opts.season {
            h.api
                .season_open(&dubfit_core::types::SeasonOpenReq { path: p.clone() })?;
        }
        if let Some(p) = &opts.project {
            h.api
                .project_open(&dubfit_core::types::ProjectOpenReq { path: p.clone() })?;
        }
        Ok(h)
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt.handle().clone()
    }

    pub fn start_mcp(&self) {
        let h = self.rt.handle().clone();
        lock(&self.mcp).start(&h, &self.api, self.port);
    }

    fn app_info(&self) -> Value {
        let m = lock(&self.mcp);
        let p = lock(&self.prefs).clone();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "project": self.api.project_path(),
            "season": self.api.season_path(),
            "mcp": m.status,
            "mcp_port": m.port,
            "mcp_token": m.token,
            "mcp_enabled": !p.mcp_disabled,
            "claude_command": m.claude_command(),
            "allow_claude_approve": self.approver.allow_mcp(),
            "audio": {
                "device": self.player.device_words(),
                "name": self.player.device_name(),
                "chosen": p.audio_device,
            },
            "video_preview": !p.video_off,
            "video_under_page": !p.video_on_top,
        })
    }

    /// The video preview under the page (the default) or on top.
    pub fn video_under_page(&self) -> bool {
        !lock(&self.prefs).video_on_top
    }

    fn save_prefs(&self, f: impl FnOnce(&mut Prefs)) {
        let mut p = lock(&self.prefs);
        f(&mut p);
        if let Some(path) = &self.prefs_path
            && let Err(e) = p.save(path)
        {
            tracing::warn!(target: "ui-bridge", "preferences not saved: {e}");
        }
    }

    /// Approves the listed pending requests as the user (Season → "Approve
    /// all pending"); never reachable from MCP.
    fn approve_all(&self, args: &Value) -> Value {
        let ids: Vec<u64> = args["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .collect();
        let mut done = Vec::new();
        let mut failed = Vec::new();
        for id in ids {
            let mut c = Caller::user();
            match mcp::dispatch(&self.api, &mut c, "approve", json!({ "id": id })) {
                Some(Ok(_)) => done.push(id),
                Some(Err(e)) => failed.push(json!({ "id": id, "error": e.to_string() })),
                None => failed.push(json!({ "id": id, "error": "approve is not available" })),
            }
        }
        json!({ "approved": done, "failed": failed })
    }

    /// Starts the installs the user confirmed in the dialog: one
    /// `tools_install` job in the Tasks dock, cancellable there.
    fn tools_install(&self, args: Value) -> Result<Value, Value> {
        let req: dubfit_core::types::ToolInstallReq = serde_json::from_value(args)
            .map_err(|e| json!({ "error": e.to_string(), "kind": "invalid" }))?;
        self.api
            .tools_install_start(&Caller::user(), &req)
            .map(|j| json!(j))
            .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }))
    }

    /// Runs one call: an MCP tool (as the user) or an `app_*` call.
    /// Blocking. The reply carries `history_node_id` like MCP replies;
    /// errors are `{error, kind}`.
    pub fn call(&self, tool: &str, args: Value) -> Result<Value, Value> {
        let head = || self.api.head();
        match tool {
            "app_info" => return Ok(self.app_info()),
            "app_activity" => return Ok(crate::activity::activity(&self.api)),
            "app_mcp_restart" => {
                self.start_mcp();
                return Ok(self.app_info());
            }
            "app_player" => {
                return self
                    .player
                    .command(&args)
                    .map_err(|e| json!({ "error": e, "kind": "invalid" }));
            }
            // An option preview before Confirm: a temporary edit list the
            // player and the lanes use; nothing is written.
            "app_review_preview" => {
                let r: dubfit_core::api::ReviewPreviewReq = serde_json::from_value(args)
                    .map_err(|e| json!({ "error": e.to_string(), "kind": "invalid" }))?;
                return self
                    .api
                    .review_preview(&r)
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_video_frame" => {
                let t = args.get("t").and_then(Value::as_f64).unwrap_or(0.0);
                let w = args.get("width").and_then(Value::as_u64).unwrap_or(480) as u32;
                return self
                    .api
                    .video_frame(t, w)
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_allow_claude_approve" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(false);
                self.approver.set_allow_mcp(on);
                self.save_prefs(|p| p.allow_mcp_approve = on);
                return Ok(self.app_info());
            }
            "app_mcp_set" => {
                // Claude connection on/off and the port (saved in the user
                // config by the server start).
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                self.save_prefs(|p| p.mcp_disabled = !on);
                if on {
                    let port = args
                        .get("port")
                        .and_then(Value::as_u64)
                        .and_then(|p| u16::try_from(p).ok())
                        .filter(|p| *p >= 1024)
                        .or(self.port);
                    let h = self.rt.handle().clone();
                    lock(&self.mcp).start(&h, &self.api, port);
                } else {
                    let h = self.rt.handle().clone();
                    lock(&self.mcp).stop(&h);
                }
                return Ok(self.app_info());
            }
            "app_port_check" => {
                // Settings: test-bind a typed port before saving it. The
                // running server's own port is fine.
                let port = args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok())
                    .unwrap_or(0);
                let running = {
                    let m = lock(&self.mcp);
                    matches!(m.status, crate::mcp_host::McpStatus::Running { .. }) && m.port == port
                };
                return Ok(if port < 1024 {
                    json!({ "ok": false, "error": "Use a port from 1024 to 65535." })
                } else if running {
                    json!({ "ok": true })
                } else {
                    match mcp::config::check_port(port) {
                        Ok(()) => json!({ "ok": true }),
                        Err(e) => json!({ "ok": false, "error": e }),
                    }
                });
            }
            "app_approve_all" => return Ok(self.approve_all(&args)),
            // Home's recent rows: read only.
            "app_recent" => {
                let paths: Vec<std::path::PathBuf> = args["paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(std::path::PathBuf::from)
                    .collect();
                return Ok(json!({ "recent": self.api.recent_glance(&paths) }));
            }
            "app_season_close" => {
                return self
                    .api
                    .season_close()
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_log" => {
                // Front-end errors and unhandled rejections.
                let msg = args["message"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(4000)
                    .collect::<String>();
                let at = args["where"].as_str().unwrap_or("");
                match args["level"].as_str().unwrap_or("error") {
                    "warn" | "warning" => tracing::warn!(target: "ui-bridge", "{msg} {at}"),
                    "info" => tracing::info!(target: "ui-bridge", "{msg} {at}"),
                    "debug" => tracing::debug!(target: "ui-bridge", "{msg} {at}"),
                    _ => tracing::error!(target: "ui-bridge", "{msg} {at}"),
                }
                return Ok(json!({ "ok": true }));
            }
            "app_settings" => return Ok(app_settings()),
            "app_settings_set" => {
                let mut st = applog::AppSettings::load();
                if let Some(l) = args["log_level"].as_str() {
                    let lv = applog::Level::parse(l).ok_or_else(
                        || json!({ "error": format!("log level '{l}'"), "kind": "invalid" }),
                    )?;
                    st.log_level = lv.name().into();
                    applog::set_level(lv);
                    tracing::info!(target: "app", "log level set to {}", lv.name());
                }
                if let Some(b) = args["ads_corpus"].as_bool() {
                    st.ads_corpus = b;
                }
                if let Some(b) = args["mcp_session_log"].as_bool() {
                    st.mcp_session_log = b;
                }
                st.save()
                    .map_err(|e| json!({ "error": e.to_string(), "kind": "failed" }))?;
                return Ok(app_settings());
            }
            // Settings → Defaults → Ad classifier: the user only; MCP has
            // `ad_classifier_status` alone. The key is passed straight to
            // the secret store and never echoed.
            "app_ad_classifier_set" | "app_ad_classifier_test" => {
                let st = applog::AppSettings::load().ad_classifier;
                let str_or = |k: &str, d: &str| args[k].as_str().unwrap_or(d).to_string();
                let s = applog::AdClassifierSettings {
                    mode: str_or("mode", &st.mode),
                    preset: str_or("preset", &st.preset),
                    base_url: str_or("base_url", &st.base_url),
                    model: str_or("model", &st.model),
                };
                let r = if tool == "app_ad_classifier_set" {
                    self.api.ad_classifier_set(&Caller::user(), &s)
                } else {
                    self.api
                        .ad_classifier_test(&Caller::user(), &s, args["key"].as_str())
                };
                return r.map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_ad_classifier_key" => {
                return self
                    .api
                    .ad_classifier_key_set(&Caller::user(), args["key"].as_str())
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_log_info" => {
                let dir = applog::log_dir();
                let (bytes, files) = dir.as_deref().map(applog::folder_size).unwrap_or((0, 0));
                return Ok(json!({
                    "folder": dir, "bytes": bytes, "files": files,
                    "keep_days": applog::KEEP_DAYS, "cap_bytes": applog::FOLDER_CAP,
                    "file": applog::current_file(), "level": applog::level(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "platform": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
                }));
            }
            "app_debug_report" => {
                let path = args["path"]
                    .as_str()
                    .ok_or_else(|| json!({ "error": "path needed", "kind": "invalid" }))?;
                let opts = applog::report::ReportOptions {
                    days: args["days"].as_u64().unwrap_or(2).clamp(1, 30) as u32,
                    hide_paths: args["hide_paths"].as_bool().unwrap_or(true),
                };
                let tools = self
                    .api
                    .tools_status()
                    .ok()
                    .and_then(|t| serde_json::to_value(t).ok());
                let info = json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
                    "mcp": lock(&self.mcp).status, "tools": tools,
                });
                let dir = applog::log_dir();
                return applog::report::write(std::path::Path::new(path), dir.as_deref(), &opts, info)
                    .map(|r| {
                        tracing::info!(target: "app", "debug report saved: {} ({} files)", r.path, r.files.len());
                        json!(r)
                    })
                    .map_err(|e| json!({ "error": e.to_string(), "kind": "failed" }));
            }
            // Review → the corpus note: a saved record's category / studio.
            "app_corpus_edit" => {
                let key = args["key"]
                    .as_str()
                    .ok_or_else(|| json!({ "error": "key needed", "kind": "invalid" }))?;
                return self
                    .api
                    .ads_corpus_edit(
                        &Caller::user(),
                        &None,
                        key,
                        args["category"].as_str(),
                        args["studio"].as_str(),
                    )
                    .map(|m| json!(m))
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_corpus_export" => {
                let path = args["path"]
                    .as_str()
                    .ok_or_else(|| json!({ "error": "path needed", "kind": "invalid" }))?;
                let dir = dubfit_core::corpus::dir()
                    .ok_or_else(|| json!({ "error": "no app data folder", "kind": "failed" }))?;
                return dubfit_core::corpus::export_in(&dir, std::path::Path::new(path))
                    .map(|n| json!({ "files": n, "path": path }))
                    .map_err(|e| json!({ "error": e.to_string(), "kind": "failed" }));
            }
            "app_save_text" => {
                let (Some(path), Some(text)) = (args["path"].as_str(), args["text"].as_str())
                else {
                    return Err(json!({ "error": "path and text needed", "kind": "invalid" }));
                };
                return std::fs::write(path, text)
                    .map(|_| json!({ "path": path }))
                    .map_err(|e| json!({ "error": e.to_string(), "kind": "failed" }));
            }
            "app_open_folder" => {
                let dir = match args["what"].as_str().unwrap_or("logs") {
                    "corpus" => dubfit_core::corpus::dir(),
                    // The folder of the muxed release file (Mux → After the mux).
                    "output" => self.api.muxed_folder().ok().flatten(),
                    // A package folder under the bundled tools\ (never an
                    // arbitrary path from the page).
                    "tools" => Some(self.api.tools_folder(args["package"].as_str())),
                    _ => applog::log_dir(),
                }
                .ok_or_else(|| json!({ "error": "no app data folder", "kind": "failed" }))?;
                let _ = std::fs::create_dir_all(&dir);
                return open_folder(&dir)
                    .map(|_| json!({ "folder": dir }))
                    .map_err(|e| json!({ "error": e, "kind": "failed" }));
            }
            "app_tools_install" => return self.tools_install(args),
            // The newest install job (older front ends poll this).
            "app_tools_install_state" => {
                let j = self
                    .api
                    .jobs()
                    .list()
                    .into_iter()
                    .filter(|j| j.kind == "tools_install")
                    .max_by_key(|j| j.id);
                return Ok(json!(j));
            }
            // Network: only when the user clicks Check for updates.
            "app_tools_updates" => {
                return self
                    .api
                    .tools_check_updates()
                    .map(|u| json!({ "updates": u }))
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            "app_tools_apple_dlls" => {
                // Extract from an installer… (an iTunes installer file).
                if let Some(exe) = args["installer"].as_str() {
                    return self
                        .api
                        .tools_apple_installer(&Caller::user(), std::path::Path::new(exe))
                        .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
                }
                let from = args["from"].as_str().map(std::path::PathBuf::from);
                return self
                    .api
                    .tools_apple_dlls(&Caller::user(), from.as_deref())
                    .map_err(|e| json!({ "error": e.to_string(), "kind": error_kind(&e) }));
            }
            // A page from the download table (homepage, download page) in
            // the browser; never an arbitrary address from the page.
            "app_open_url" => {
                let url = args["url"].as_str().unwrap_or_default();
                if !known_tool_url(url) {
                    return Err(
                        json!({ "error": "not a link from the tools table", "kind": "invalid" }),
                    );
                }
                return open_url(url)
                    .map(|_| json!({ "url": url }))
                    .map_err(|e| json!({ "error": e, "kind": "failed" }));
            }
            "app_tools_apple_folder" => {
                return Ok(
                    json!({ "folder": tools::apple::default_apple_folder().filter(|d| d.is_dir()) }),
                );
            }
            "app_audio_devices" => {
                return Ok(
                    json!({ "devices": playback::device_names(), "name": self.player.device_name() }),
                );
            }
            "app_audio_device" => {
                let name = args.get("name").and_then(Value::as_str).map(str::to_string);
                self.player.set_device(name.as_deref());
                tracing::info!(
                    target: "playback",
                    "audio device: {} ({})",
                    name.as_deref().unwrap_or("system default"),
                    self.player.device_words()
                );
                self.save_prefs(|p| p.audio_device = name);
                return Ok(self.app_info());
            }
            "app_video_preview" => {
                let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
                self.save_prefs(|p| p.video_off = !on);
                return Ok(self.app_info());
            }
            // The video under the page (default) or on top.
            "app_video_layer" => {
                let under = args.get("under").and_then(Value::as_bool).unwrap_or(true);
                self.save_prefs(|p| p.video_on_top = !under);
                return Ok(self.app_info());
            }
            _ => {}
        }
        let mut c = Caller::user();
        match mcp::dispatch(&self.api, &mut c, tool, args) {
            None => Err(json!({ "error": format!("unknown call '{tool}'"), "kind": "invalid" })),
            Some(Ok(v)) => Ok(mcp::server::with_head(v, head())),
            Some(Err(e)) => Err(json!({ "error": e.to_string(), "kind": error_kind(&e) })),
        }
    }
}

/// The app-wide settings (log level, ad corpus, MCP session log).
fn app_settings() -> Value {
    json!(applog::AppSettings::load())
}

/// Opens a folder in the system file manager.
fn open_folder(dir: &std::path::Path) -> Result<(), String> {
    let program = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut c = std::process::Command::new(program);
    tools::process::no_window(&mut c);
    c.arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

/// A homepage, download page or download of the tools table, or qaac's
/// makeportable instructions.
fn known_tool_url(url: &str) -> bool {
    const EXTRA: [&str; 1] = ["https://github.com/nu774/makeportable"];
    url.starts_with("https://")
        && (EXTRA.contains(&url)
            || tools::LockFile::embedded().tools.iter().any(|e| {
                e.homepage == url || e.url == url || e.download_page.as_deref() == Some(url)
            }))
}

fn open_url(url: &str) -> Result<(), String> {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    tools::process::no_window(&mut c);
    c.arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("opening {url}: {e}"))
}

fn error_kind(e: &dubfit_core::ApiError) -> &'static str {
    use dubfit_core::ApiError as E;
    match e {
        E::NoProject => "no_project",
        E::NotAvailable { .. } => "not_available",
        E::GuiNotAttached => "gui_not_attached",
        E::Invalid(_) => "invalid",
        E::NotFound(_) => "not_found",
        E::Approval(_) => "approval",
        E::Failed(_) => "failed",
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let h = self.rt.handle().clone();
        lock(&self.mcp).stop(&h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_tools_as_the_user_and_answers_app_calls() {
        let dir = tempfile::tempdir().unwrap();
        let h = Host::new(&Options {
            no_mcp: true,
            prefs: Some(dir.path().join("desktop.json")),
            ..Default::default()
        })
        .unwrap();
        let e = h.call("track_roles", json!({})).unwrap_err();
        assert_eq!(e["kind"], "no_project");
        let p = dir.path().join("t.dubfit");
        let v = h.call("project_create", json!({ "path": p })).unwrap();
        assert!(v.get("history_node_id").is_some(), "{v}");
        let r = h.call("track_roles", json!({})).unwrap();
        assert_eq!(r["counts"]["tracks"], 0);
        let w = h.call("workflow_status", json!({})).unwrap();
        assert_eq!(w["steps"][0]["state"], "not_started");
        let info = h.call("app_info", json!({})).unwrap();
        assert_eq!(info["mcp"]["state"], "off");
        let a = h.call("app_activity", json!({})).unwrap();
        let p = h
            .call("app_player", json!({ "cmd": "seek", "t": 1.5 }))
            .unwrap();
        assert_eq!(p["pos"], 1.5);
        let t = h.call("editor_timeline", json!({})).unwrap();
        assert!(t["lanes"].as_array().unwrap().is_empty());
        assert!(a["history"].is_array());
        assert!(h.call("nope", json!({})).is_err());
        // The desktop never approves: a render request stays pending.
        assert!(!h.approver.allow_mcp());
        // Approve all: nothing pending, nothing approved; unknown ids fail.
        let r = h.call("app_approve_all", json!({ "ids": [999] })).unwrap();
        assert_eq!(r["approved"].as_array().unwrap().len(), 0);
        assert_eq!(r["failed"][0]["id"], 999);
        // Home's recent rows: a file that is gone says so.
        let r = h
            .call(
                "app_recent",
                json!({ "paths": [dir.path().join("gone.dubfit")] }),
            )
            .unwrap();
        assert_eq!(r["recent"][0]["kind"], "missing");
        // Extract from an installer…: a file that isn't one is refused.
        let bad = dir.path().join("x.exe");
        std::fs::write(&bad, "text").unwrap();
        assert!(
            h.call("app_tools_apple_dlls", json!({ "installer": bad }))
                .is_err()
        );
        // Preferences are saved and read back.
        h.call("app_allow_claude_approve", json!({ "on": true }))
            .unwrap();
        h.call("app_video_preview", json!({ "on": false })).unwrap();
        assert_eq!(
            h.call("app_info", json!({})).unwrap()["video_under_page"],
            true
        );
        h.call("app_video_layer", json!({ "under": false }))
            .unwrap();
        let p = crate::prefs::Prefs::load(&dir.path().join("desktop.json"));
        assert!(p.allow_mcp_approve && p.video_off && p.video_on_top);
        assert_eq!(
            h.call("app_info", json!({})).unwrap()["video_preview"],
            false
        );
        // A download needs a package; the state is the newest install job.
        assert!(h.call("app_tools_install", json!({})).is_err());
        assert!(
            h.call("app_tools_install", json!({ "package": "dee" }))
                .is_err()
        );
        assert!(
            h.call("app_open_url", json!({ "url": "https://example.com/" }))
                .is_err()
        );
        assert!(known_tool_url("https://mkvtoolnix.download/"));
        assert!(!known_tool_url("http://mkvtoolnix.download/"));
        assert!(
            h.call("app_tools_install_state", json!({}))
                .unwrap()
                .is_null()
        );
        assert!(h.call("app_audio_devices", json!({})).unwrap()["devices"].is_array());
        // A preview needs an analyzed fit; bad arguments are invalid.
        assert!(
            h.call("app_review_preview", json!({ "item": 1, "option": "keep" }))
                .is_err()
        );
        assert_eq!(
            h.call("app_review_preview", json!({ "option": 3 }))
                .unwrap_err()["kind"],
            "invalid"
        );
    }

    /// Tests that point the app data folder somewhere run one at a time.
    static DATA: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The level and switches round-trip; a debug report is written;
    /// front-end errors reach the log.
    #[test]
    fn app_log_calls_set_level_and_save_a_report() {
        let _g = DATA.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        applog::set_data_dir(Some(dir.path().join("data")));
        applog::install();
        let h = Host::new(&Options {
            no_mcp: true,
            prefs: Some(dir.path().join("desktop.json")),
            ..Default::default()
        })
        .unwrap();
        let s = h
            .call(
                "app_settings_set",
                json!({ "log_level": "debug", "ads_corpus": false }),
            )
            .unwrap();
        assert_eq!(s["log_level"], "debug");
        assert_eq!(s["ads_corpus"], false);
        assert_eq!(applog::level(), applog::Level::Debug);
        assert_eq!(
            h.call("app_settings", json!({})).unwrap()["ads_corpus"],
            false
        );
        assert!(
            h.call("app_settings_set", json!({ "log_level": "loud" }))
                .is_err()
        );
        h.call(
            "app_settings_set",
            json!({ "log_level": "info", "ads_corpus": true }),
        )
        .unwrap();
        h.call(
            "app_log",
            json!({ "message": "TypeError: x is undefined epsilon-5", "where": "editor.tsx:12" }),
        )
        .unwrap();
        let l = applog::recent(&applog::Filter {
            search: Some("epsilon-5".into()),
            ..Default::default()
        });
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].area, "ui-bridge");
        assert_eq!(l[0].level, applog::Level::Error);
        let z = dir.path().join("r.zip");
        let r = h
            .call("app_debug_report", json!({ "path": z, "hide_paths": true }))
            .unwrap();
        assert_eq!(r["files"][0], "report.json");
        assert!(z.exists());
        let info = h.call("app_log_info", json!({})).unwrap();
        assert_eq!(info["keep_days"], 14);
        let t = dir.path().join("log.txt");
        h.call("app_save_text", json!({ "path": t, "text": "$ ffmpeg" }))
            .unwrap();
        assert_eq!(std::fs::read_to_string(&t).unwrap(), "$ ffmpeg");
        assert_eq!(h.call("ads_corpus_stats", json!({})).unwrap()["entries"], 0);
        applog::set_data_dir(None);
    }

    /// The classifier's settings round-trip through the `app_*` calls; the
    /// key goes to the secret store and never comes back, nor into
    /// `app.json`.
    #[test]
    fn ad_classifier_settings_round_trip_without_the_key() {
        let _g = DATA.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        applog::set_data_dir(Some(dir.path().join("data")));
        tools::secrets::set_store(std::sync::Arc::new(tools::secrets::MemoryStore::new()));
        let h = Host::new(&Options {
            no_mcp: true,
            prefs: Some(dir.path().join("desktop.json")),
            ..Default::default()
        })
        .unwrap();
        let st = h.call("ad_classifier_status", json!({})).unwrap();
        assert_eq!(
            (st["mode"].as_str(), st["enabled"].as_bool()),
            (Some("off"), Some(false))
        );
        let st = h
            .call(
                "app_ad_classifier_set",
                json!({ "mode": "preset", "preset": "openai" }),
            )
            .unwrap();
        assert_eq!(st["by"], "llm:openai/gpt-4o-mini");
        assert_eq!(st["key_set"], false);
        assert!(st["problem"].as_str().unwrap().contains("no API key"));
        let secret = "test-only-not-a-key-77Q";
        let st = h
            .call("app_ad_classifier_key", json!({ "key": secret }))
            .unwrap();
        assert_eq!(st["key_set"], true);
        assert_eq!(st["key_store"], "memory");
        assert!(st["problem"].is_null());
        assert_eq!(st["sends_text_off_this_computer"], true);
        assert!(!st.to_string().contains(secret));
        let app = std::fs::read_to_string(applog::AppSettings::path().unwrap()).unwrap();
        assert!(!app.contains(secret));
        assert!(app.contains("\"ad_classifier\""));
        assert!(
            !h.call("app_settings", json!({}))
                .unwrap()
                .to_string()
                .contains(secret)
        );
        // A custom address must be https (or http on this computer).
        assert_eq!(
            h.call(
                "app_ad_classifier_set",
                json!({ "mode": "custom", "base_url": "http://10.0.0.2/v1", "model": "m" })
            )
            .unwrap_err()["kind"],
            "invalid"
        );
        // The test call without a running local server: an error in words.
        let t = h
            .call(
                "app_ad_classifier_test",
                json!({ "mode": "custom", "base_url": "http://127.0.0.1:9/v1", "model": "m" }),
            )
            .unwrap();
        assert_eq!(t["ok"], false);
        assert!(!t.to_string().contains(secret));
        let st = h
            .call("app_ad_classifier_key", json!({ "key": null }))
            .unwrap();
        assert_eq!(st["key_set"], false);
        h.call("app_ad_classifier_set", json!({ "mode": "off" }))
            .unwrap();
        applog::set_data_dir(None);
    }
}
