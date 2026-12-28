//! Smoke test (`--smoke DIR`): with the window off-screen, renders each
//! scenario (theme, step, size) through the page's `__dfSmoke` hook and
//! saves a screenshot via the WebView2 DevTools protocol
//! (`Page.captureScreenshot`), then writes `smoke.json` and exits.

// The DevTools call is a COM method of WebView2 (windows-rs marks every
// COM call unsafe). This module is the only unsafe code of the crate.
#![allow(unsafe_code, reason = "WebView2 COM calls for the smoke screenshots")]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};
use tauri::{LogicalPosition, LogicalSize, Manager, WebviewWindow};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;

use crate::host::Host;
use crate::mcp_host::McpStatus;
use windows::core::HSTRING;

/// One DevTools protocol call; its JSON reply.
fn cdp(w: &WebviewWindow, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let (tx, rx) = mpsc::channel::<Result<String, String>>();
    let (m, p) = (method.to_string(), params.to_string());
    w.with_webview(move |pw| {
        let ctl = pw.controller();
        let tx2 = tx.clone();
        let handler =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                let _ = tx2.send(hr.map(|_| json).map_err(|e| e.to_string()));
                Ok(())
            }));
        // SAFETY: called on the UI thread that owns the controller (tauri
        // runs `with_webview` closures there); the strings live until the
        // call returns and the handler is reference-counted by COM.
        let r = unsafe {
            ctl.CoreWebView2().and_then(|core| {
                core.CallDevToolsProtocolMethod(
                    &HSTRING::from(m.as_str()),
                    &HSTRING::from(p.as_str()),
                    &handler,
                )
            })
        };
        if let Err(e) = r {
            let _ = tx.send(Err(e.to_string()));
        }
    })
    .map_err(|e| e.to_string())?;
    let s = rx
        .recv_timeout(timeout)
        .map_err(|_| format!("{method}: no answer in {timeout:?}"))??;
    serde_json::from_str(&s).map_err(|e| e.to_string())
}

/// Evaluates a script in the page, awaiting a promise; its value.
fn eval(w: &WebviewWindow, js: &str) -> Result<Value, String> {
    let r = cdp(
        w,
        "Runtime.evaluate",
        json!({ "expression": js, "awaitPromise": true, "returnByValue": true }),
        Duration::from_secs(300),
    )?;
    if let Some(e) = r.get("exceptionDetails") {
        return Err(format!("script failed: {e}"));
    }
    Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

struct Scenario {
    tag: &'static str,
    /// A route as a JS string literal (`'roles'`, `'check'`, …).
    step: &'static str,
    theme: &'static str,
    width: u32,
    height: u32,
    compact: bool,
    /// `accept_all` (Check's summary dialog), `approval` (the pending
    /// approval dialog over the screen), `drawer:<name>`, `popover:<name>`;
    /// on Check `moments`, `shared`, `precise`, `tracks`, `lanes`, `perf`.
    extra: &'static str,
}

/// A Check scenario at 1600×1000, or at 1366×768 when `compact`.
const fn check(tag: &'static str, extra: &'static str, compact: bool) -> Scenario {
    Scenario {
        tag,
        step: "'check'",
        theme: "dark",
        width: if compact { 1366 } else { 1600 },
        height: if compact { 768 } else { 1000 },
        compact,
        extra,
    }
}

/// A step screen at 1600×1000, or at 1366×768 when `compact`, in the dark
/// theme.
const fn step_at(
    tag: &'static str,
    step: &'static str,
    extra: &'static str,
    compact: bool,
) -> Scenario {
    Scenario {
        tag,
        step,
        theme: "dark",
        width: if compact { 1366 } else { 1600 },
        height: if compact { 768 } else { 1000 },
        compact,
        extra,
    }
}

const fn sc(
    tag: &'static str,
    step: &'static str,
    theme: &'static str,
    extra: &'static str,
    compact: bool,
) -> Scenario {
    Scenario {
        tag,
        step,
        theme,
        width: if compact { 1366 } else { 1920 },
        height: if compact { 768 } else { 1080 },
        compact,
        extra,
    }
}

/// Each step screen in dark, light and at 1366×768 (dark), Check's moments,
/// shared moment, precise selection and Tracks tab, the accept-all summary
/// and the approval dialog.
const SCENARIOS: &[Scenario] = &[
    sc("intake-dark", "'intake'", "dark", "", false),
    sc("intake-light", "'intake'", "light", "", false),
    sc("intake-1366", "'intake'", "dark", "", true),
    sc("track-roles-dark", "'roles'", "dark", "", false),
    sc("sync-dark", "'sync'", "dark", "", false),
    sc("sync-light", "'sync'", "light", "", false),
    sc("sync-1366", "'sync'", "dark", "", true),
    sc("check-dark", "'check'", "dark", "", false),
    sc("check-light", "'check'", "light", "", false),
    sc("check-1366", "'check'", "dark", "", true),
    sc(
        "check-accept-all-dark",
        "'check'",
        "dark",
        "accept_all",
        false,
    ),
    sc("render-dark", "'render'", "dark", "", false),
    sc("render-light", "'render'", "light", "", false),
    sc("render-1366", "'render'", "dark", "", true),
    sc(
        "render-approval-dark",
        "'render'",
        "dark",
        "approval",
        false,
    ),
    sc("mux-dark", "'mux'", "dark", "", false),
    sc("mux-light", "'mux'", "light", "", false),
    sc("mux-1366", "'mux'", "dark", "", true),
    sc("track-roles-light", "'roles'", "light", "", false),
    sc("track-roles-1366", "'roles'", "dark", "", true),
    sc("editor-perf", "'check'", "dark", "perf", false),
    sc("editor-lanes-dark", "'check'", "dark", "lanes", false),
    check("check-moments-1600", "moments", false),
    check("check-shared-1600", "shared", false),
    check("check-precise-1600", "precise", false),
    check("check-tracks-1600", "tracks", false),
    check("check-moments-1366", "moments", true),
    check("check-shared-1366", "shared", true),
    check("check-precise-1366", "precise", true),
    check("check-tracks-1366", "tracks", true),
    check("check-text-1600", "text", false),
    check("check-subs-1600", "subs", false),
    check("check-match-1600", "match", false),
    check("check-cues-1600", "cues", false),
    check("check-text-1366", "text", true),
    check("check-subs-1366", "subs", true),
    check("check-match-1366", "match", true),
    check("check-cues-1366", "cues", true),
    // Every decision, the longest cue under the video with the inspector
    // below it, the Lanes ▾ menu under its button.
    check("check-every-1600", "every", false),
    check("check-every-1366", "every", true),
    check("check-longcue-1600", "longcue", false),
    check("check-longcue-1366", "longcue", true),
    check("check-lanesmenu-1600", "lanesmenu", false),
    check("check-lanesmenu-1366", "lanesmenu", true),
    // Render + QC, the Mux tabs and the dialogs.
    step_at("render-1600", "'render'", "", false),
    step_at("render-1366", "'render'", "", true),
    step_at("render-dialog-1600", "'render'", "renderdialog", false),
    step_at("mux-naming-1600", "'mux'", "tab:naming", false),
    step_at("mux-naming-1366", "'mux'", "tab:naming", true),
    step_at("mux-extras-1600", "'mux'", "tab:extras", false),
    step_at("mux-extras-1366", "'mux'", "tab:extras", true),
    step_at("mux-after-1600", "'mux'", "tab:after", false),
    step_at("mux-after-1366", "'mux'", "tab:after", true),
    step_at("mux-dialog-1600", "'mux'", "muxdialog", false),
    step_at("mux-dialog-1366", "'mux'", "muxdialog", true),
    // Home, the MKV check, Settings over a screen (every section), Season.
    step_at("home-1600", "'home'", "", false),
    step_at("home-1366", "'home'", "", true),
    step_at("rulecheck-1600", "'rulecheck'", "", false),
    step_at("rulecheck-1366", "'rulecheck'", "", true),
    step_at("season-1600", "'season'", "", false),
    step_at("season-1366", "'season'", "", true),
    sc("season-light", "'season'", "light", "", false),
    step_at("settings-tools-1600", "'settings'", "tools", false),
    step_at("settings-tools-1366", "'settings'", "tools", true),
    sc(
        "settings-tools-light",
        "'settings'",
        "light",
        "tools",
        false,
    ),
    step_at("settings-download-1600", "'settings'", "download", false),
    step_at("settings-defaults-1600", "'settings'", "defaults", false),
    step_at("settings-defaults-1366", "'settings'", "defaults", true),
    step_at(
        "settings-classifier-1600",
        "'settings'",
        "classifier",
        false,
    ),
    step_at("settings-classifier-1366", "'settings'", "classifier", true),
    step_at("settings-corpus-1600", "'settings'", "corpus", false),
    step_at("settings-corpus-1366", "'settings'", "corpus", true),
    step_at("settings-ids-1600", "'settings'", "ids", false),
    step_at("settings-ids-1366", "'settings'", "ids", true),
    step_at("settings-audio-1600", "'settings'", "audio", false),
    step_at("settings-audio-1366", "'settings'", "audio", true),
    step_at("settings-claude-1600", "'settings'", "claude", false),
    step_at("settings-claude-1366", "'settings'", "claude", true),
    step_at("settings-computer-1600", "'settings'", "computer", false),
    step_at("settings-computer-1366", "'settings'", "computer", true),
    step_at("settings-keys-1600", "'settings'", "keys", false),
    step_at("settings-keys-1366", "'settings'", "keys", true),
    step_at("settings-about-1600", "'settings'", "about", false),
    step_at("settings-about-1366", "'settings'", "about", true),
    sc("shortcuts-dark", "'roles'", "dark", "shortcuts", false),
    sc(
        "drawer-tasks-dark",
        "'roles'",
        "dark",
        "drawer:tasks",
        false,
    ),
    sc(
        "drawer-tasks-light",
        "'roles'",
        "light",
        "drawer:tasks",
        false,
    ),
    sc("drawer-tasks-1366", "'roles'", "dark", "drawer:tasks", true),
    sc("drawer-logs-dark", "'roles'", "dark", "drawer:logs", false),
    sc("drawer-logs-1366", "'roles'", "dark", "drawer:logs", true),
    sc(
        "popover-claude-dark",
        "'roles'",
        "dark",
        "popover:claude",
        false,
    ),
    sc(
        "popover-claude-light",
        "'roles'",
        "light",
        "popover:claude",
        false,
    ),
    sc(
        "popover-claude-1366",
        "'roles'",
        "dark",
        "popover:claude",
        true,
    ),
    sc(
        "drawer-history-dark",
        "'roles'",
        "dark",
        "drawer:history",
        false,
    ),
    sc(
        "drawer-history-light",
        "'roles'",
        "light",
        "drawer:history",
        false,
    ),
    sc(
        "drawer-history-1366",
        "'roles'",
        "dark",
        "drawer:history",
        true,
    ),
    sc(
        "popover-approvals-dark",
        "'render'",
        "dark",
        "popover:approvals",
        false,
    ),
    sc("flow-render", "'render'", "dark", "flow_render", false),
    sc("flow-mux", "'mux'", "dark", "flow_mux", false),
];

fn run(w: &WebviewWindow, dir: &PathBuf, only: &[String]) -> Result<Value, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // The page is up when the hook exists.
    let mut up = false;
    for _ in 0..120 {
        if eval(w, "typeof window.__dfSmoke === 'function'").ok() == Some(Value::Bool(true)) {
            up = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if !up {
        return Err("the page never loaded".into());
    }
    let mut shots = Vec::new();
    for sc in SCENARIOS
        .iter()
        // The flow scenarios wait for a tester's approvals: only on request.
        .filter(|sc| {
            if only.is_empty() {
                !sc.tag.starts_with("flow")
            } else {
                only.iter().any(|o| sc.tag.starts_with(o.as_str()))
            }
        })
    {
        let _ = w.set_size(LogicalSize::new(sc.width, sc.height));
        cdp(
            w,
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": sc.width, "height": sc.height, "deviceScaleFactor": 1, "mobile": false }),
            Duration::from_secs(10),
        )?;
        std::thread::sleep(Duration::from_millis(400));
        let js = format!(
            "window.__dfSmoke({{ tag: '{}', theme: '{}', step: {}, select: 'ukr.aac', compact: {}, extra: '{}' }})",
            sc.tag, sc.theme, sc.step, sc.compact, sc.extra
        );
        let facts = eval(w, &js)?;
        let r = cdp(
            w,
            "Page.captureScreenshot",
            json!({ "format": "png" }),
            Duration::from_secs(30),
        )?;
        let b64 = r["data"].as_str().ok_or("no screenshot data")?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| e.to_string())?;
        let file = dir.join(format!("{}.png", sc.tag));
        std::fs::write(&file, &png).map_err(|e| e.to_string())?;
        let page = eval(
            w,
            "({ steps: document.querySelectorAll('.topsteps .topstep').length, statusbar: !!document.querySelector('.statusbar-app'), \
              pagescroll: document.documentElement.scrollHeight > window.innerHeight + 1, rows: document.querySelectorAll('.df-table tbody tr:not(.df-group)').length, \
              warnings: document.querySelectorAll('[aria-label=Warnings] .msg').length, \
              hscroll: document.documentElement.scrollWidth > window.innerWidth, \
              lanes: document.querySelectorAll('.df-lane').length, regions: document.querySelectorAll('.df-region').length, \
              canvases: document.querySelectorAll('canvas.wave-canvas').length, \
              below: (() => { const b = document.querySelector('[data-smoke-last]'); return b ? b.getBoundingClientRect().bottom > window.innerHeight : null; })(), \
              clipped: [...[...document.querySelectorAll('.tl-toolbar .tbtn, .tl-toolbar button')].filter((e) => e.getBoundingClientRect().right > window.innerWidth + 1), \
                ...[...document.querySelectorAll('.topsteps .topstep')].filter((e) => e.getBoundingClientRect().right > e.parentElement.getBoundingClientRect().right + 1)].map((e) => e.textContent.trim()).slice(0, 5), \
              menu: (() => { const m = document.querySelector('.menu'); const b = document.querySelector('[aria-haspopup=menu][aria-expanded=true]'); if (!m || !b) return null; const r = m.getBoundingClientRect(), q = b.getBoundingClientRect(); return { dx: Math.round(r.left - q.left), dy: Math.round(r.top - q.bottom) }; })(), \
              panel_h: (() => { const e = document.querySelector('.check-right .inspector__scroll'); return e ? Math.round(e.getBoundingClientRect().height) : null; })(), \
              squeezed: [...document.querySelectorAll('.check-left .ell, .check-left .mrow__what')].filter((e) => { const w = e.getBoundingClientRect().width; return w > 0 && w < 48 && e.textContent.trim().length > 3; }).map((e) => e.textContent.trim()).slice(0, 5), \
              tablescroll: [...document.querySelectorAll('.tablewrap, .table-scroll')].some((e) => e.scrollWidth > e.clientWidth + 1), \
              text: (document.querySelector('main') || document.body).innerText })",
        )?;
        shots.push(json!({ "tag": sc.tag, "file": file, "bytes": png.len(), "page": page, "facts": facts }));
    }
    Ok(json!({ "ok": true, "shots": shots }))
}

/// The in-app MCP server answers an `initialize` with the user's token
/// (the first line of the HTTP reply).
fn mcp_check(host: &Host) -> Value {
    let (status, port, token) = {
        let m = host.mcp.lock().unwrap_or_else(|e| e.into_inner());
        (m.status.clone(), m.port, m.token.clone())
    };
    if !matches!(status, McpStatus::Running { .. }) {
        return json!({ "status": status });
    }
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"dubfit-smoke","version":"1"}}}"#;
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let r = (|| -> std::io::Result<String> {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port))?;
        c.set_read_timeout(Some(Duration::from_secs(10)))?;
        c.write_all(req.as_bytes())?;
        let mut buf = [0u8; 512];
        let n = c.read(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf[..n])
            .lines()
            .next()
            .unwrap_or("")
            .to_string())
    })();
    json!({ "status": status, "port": port, "initialize": r.map_err(|e| e.to_string()) })
}

/// The player plays 1.5 s of the opened project: the clock advances and,
/// with a sound device, the meters move.
fn play_check(host: &Host) -> Value {
    let p = &host.player;
    let _ = p.command(&json!({ "cmd": "play", "from": 600.0, "to": 601.5 }));
    let mut peak = 0f64;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(50));
        let st = p.state();
        for m in st["meters"].as_array().into_iter().flatten() {
            peak = peak.max(m.as_f64().unwrap_or(0.0));
        }
    }
    let st = p.state();
    json!({ "pos_after": st["pos"], "playing": st["playing"], "device": st["device"], "peak_meter": peak })
}

/// libmpv in the docked child window: opens the base video, seeks, and
/// reads back the position (the screenshots use still frames).
fn video_check(w: &WebviewWindow, host: &Host) -> Value {
    let Some(lib) = super::libmpv(host) else {
        return json!({ "libmpv": "not found" });
    };
    let base = host
        .api
        .editor_timeline(&dubfit_core::api::EditorReq::default())
        .ok()
        .and_then(|t| t.video)
        .and_then(|v| v["path"].as_str().map(PathBuf::from));
    let Some(base) = base else {
        return json!({ "libmpv": lib, "error": "no base video" });
    };
    let v = Arc::new(super::video::Video::default());
    let Ok(hwnd) = w.hwnd().map(|h| h.0 as isize) else {
        return json!({ "error": "no window handle" });
    };
    let (tx, rx) = mpsc::channel();
    let v2 = v.clone();
    let _ = w.run_on_main_thread(move || {
        let parent = windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void);
        let r = v2.open(parent, Some(lib), &base, 0.0, false);
        if r.is_ok() {
            v2.place(Some((0, 0, 320, 180)));
        }
        let _ = tx.send(r);
    });
    let opened = rx
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or(Err("timeout".into()));
    if let Err(e) = opened {
        return json!({ "opened": false, "error": e });
    }
    std::thread::sleep(Duration::from_secs(2));
    v.follow(600.0, false);
    std::thread::sleep(Duration::from_millis(1500));
    json!({ "opened": true, "time_pos_after_seek_600": v.time() })
}

pub fn start(w: WebviewWindow, dir: PathBuf, host: Arc<Host>, only: Vec<String>) {
    let _ = w.set_position(LogicalPosition::new(-20000.0, -20000.0));
    let _ = w.set_skip_taskbar(true);
    let _ = w.show();
    std::thread::spawn(move || {
        let mut r = run(&w, &dir, &only).unwrap_or_else(|e| json!({ "ok": false, "error": e }));
        r["mcp"] = mcp_check(&host);
        r["playback"] = play_check(&host);
        r["video"] = video_check(&w, &host);
        let _ = std::fs::write(
            dir.join("smoke.json"),
            serde_json::to_vec_pretty(&r).unwrap_or_default(),
        );
        w.app_handle().exit(if r["ok"] == true { 0 } else { 1 });
    });
}
