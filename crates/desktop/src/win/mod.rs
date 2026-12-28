//! The Tauri 2 window (Windows, WebView2): commands for the front end,
//! the event forwarder, file pickers and the smoke-test driver.

mod shot;
pub(crate) mod video;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tauri::{Emitter, Manager, State};

use crate::host::Host;
use crate::options::Options;

/// Runs one MCP tool (as the user) or an `app_*` call.
#[tauri::command]
async fn api_call(host: State<'_, Arc<Host>>, tool: String, args: Value) -> Result<Value, Value> {
    let h = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || h.call(&tool, args))
        .await
        .map_err(|e| serde_json::json!({ "error": e.to_string(), "kind": "failed" }))?
}

const MEDIA: &[&str] = &[
    "mkv", "mka", "mp4", "m4a", "ac3", "eac3", "ec3", "aac", "dts", "dtshd", "thd", "flac", "wav",
    "opus",
];
const SUBS: &[&str] = &["srt", "ass", "ssa", "sup", "mks"];

/// Native file picker: `base` (one release) or `sources` (several files).
#[tauri::command]
async fn pick_files(kind: String) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let d = rfd::FileDialog::new()
            .add_filter("Releases, audio and subtitles", &[MEDIA, SUBS].concat());
        let picked: Vec<PathBuf> = if kind == "base" {
            d.set_title("Choose the base release")
                .pick_file()
                .into_iter()
                .collect()
        } else {
            d.set_title("Add dubs and subtitles")
                .pick_files()
                .unwrap_or_default()
        };
        picked
            .into_iter()
            .map(|p| p.display().to_string())
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Native project picker (`save` = a new project file).
#[tauri::command]
async fn pick_project(save: bool) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let d = rfd::FileDialog::new().add_filter("Dub Fitter project", &["dubfit"]);
        let p = if save {
            d.set_title("New film project")
                .set_file_name("Film.dubfit")
                .save_file()
        } else {
            d.set_title("Open a project").pick_file()
        };
        p.map(|p| {
            let p = if p.extension().is_none() {
                p.with_extension("dubfit")
            } else {
                p
            };
            p.display().to_string()
        })
    })
    .await
    .ok()
    .flatten()
}

/// Native picker for Home, Season and Settings: `file` (a tool), `folder`,
/// `files` (several), `mkv` (several MKV files), `open_any` (a project or
/// a season), `installer` (Apple's iTunes installer), `season_open`,
/// `season_save`, `save_zip` and `save_text` (a file to write, named
/// `name`).
#[tauri::command]
async fn pick_path(kind: String, title: Option<String>, name: Option<String>) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut d = rfd::FileDialog::new();
        if let Some(t) = &title {
            d = d.set_title(t);
        }
        if kind == "save_chapters" {
            return d
                .add_filter("OGM chapters", &["txt"])
                .add_filter("Matroska chapters XML", &["xml"])
                .set_file_name(name.clone().unwrap_or_else(|| "chapters.txt".into()))
                .save_file()
                .map(|p| vec![p.display().to_string()])
                .unwrap_or_default();
        }
        if kind == "save_zip" || kind == "save_text" {
            let (label, ext) = if kind == "save_zip" {
                ("Zip archive", "zip")
            } else {
                ("Text", "txt")
            };
            let d = d
                .add_filter(label, &[ext])
                .set_file_name(name.clone().unwrap_or_else(|| format!("dubfit.{ext}")));
            return d
                .save_file()
                .map(|p| {
                    if p.extension().is_none() {
                        p.with_extension(ext)
                    } else {
                        p
                    }
                })
                .map(|p| vec![p.display().to_string()])
                .unwrap_or_default();
        }
        let season = |d: rfd::FileDialog| d.add_filter("Dub Fitter season", &["dubseason"]);
        let picked: Vec<PathBuf> = match kind.as_str() {
            "folder" => d.pick_folder().into_iter().collect(),
            "files" => d
                .add_filter("Releases, audio and subtitles", &[MEDIA, SUBS].concat())
                .pick_files()
                .unwrap_or_default(),
            "season_open" => season(d).pick_file().into_iter().collect(),
            // Home: a project or a season in one dialog.
            "open_any" => d
                .add_filter("Dub Fitter project or season", &["dubfit", "dubseason"])
                .pick_file()
                .into_iter()
                .collect(),
            // Home: MKV files to check against the rules.
            "mkv" => d
                .add_filter("Matroska video", &["mkv"])
                .pick_files()
                .unwrap_or_default(),
            // Settings → Tools: Apple's iTunes installer.
            "installer" => d
                .add_filter("iTunes installer", &["exe"])
                .pick_file()
                .into_iter()
                .collect(),
            "image" => d
                .add_filter("JPEG or PNG image", &["jpg", "jpeg", "png"])
                .pick_file()
                .into_iter()
                .collect(),
            "font" => d
                .add_filter("Font (TTF, OTF, TTC)", &["ttf", "otf", "ttc"])
                .pick_file()
                .into_iter()
                .collect(),
            "chapters" => d
                .add_filter("Chapters (OGM .txt or Matroska .xml)", &["txt", "xml"])
                .pick_file()
                .into_iter()
                .collect(),
            "season_save" => season(d)
                .set_file_name("Season.dubseason")
                .save_file()
                .map(|p| {
                    if p.extension().is_none() {
                        p.with_extension("dubseason")
                    } else {
                        p
                    }
                })
                .into_iter()
                .collect(),
            _ => d.pick_file().into_iter().collect(),
        };
        picked
            .into_iter()
            .map(|p| p.display().to_string())
            .collect()
    })
    .await
    .unwrap_or_default()
}

pub(crate) fn libmpv(host: &Host) -> Option<PathBuf> {
    let from_tools = host
        .api
        .tools_status()
        .ok()
        .and_then(|t| serde_json::to_value(t).ok())
        .and_then(|v| {
            v["tools"]
                .as_array()?
                .iter()
                .find(|x| x["tool"] == "libmpv")?["path"]
                .as_str()
                .map(PathBuf::from)
        });
    from_tools.or_else(|| {
        let p = std::env::current_exe()
            .ok()?
            .parent()?
            .join("tools")
            .join("mpv")
            .join("libmpv-2.dll");
        p.is_file().then_some(p)
    })
}

/// Opens the base video in the docked player (libmpv); `frames` when it
/// can't, with the reason (the front end then shows still frames).
#[tauri::command]
async fn video_open(
    w: tauri::WebviewWindow,
    host: State<'_, Arc<Host>>,
    video: State<'_, Arc<video::Video>>,
    path: String,
    delay: f64,
) -> Result<Value, String> {
    if host.frames_only {
        return Ok(serde_json::json!({ "mode": "frames", "reason": "still frames (smoke test)" }));
    }
    let lib = libmpv(&host);
    let mut under = host.video_under_page();
    if under {
        // The webview's default background transparent (WebView2
        // DefaultBackgroundColor alpha 0): the page decides where it paints.
        // Without it the video goes back on top of the page.
        if let Err(e) = w.set_background_color(Some(tauri::window::Color(0, 0, 0, 0))) {
            tracing::warn!(target: "mpv", "video under the page unavailable ({e}): video on top");
            under = false;
        }
    }
    let hwnd = w.hwnd().map_err(|e| e.to_string())?.0 as isize;
    let v = video.inner().clone();
    let (tx, rx) = std::sync::mpsc::channel();
    w.run_on_main_thread(move || {
        let parent = windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void);
        let _ = tx.send(v.open(parent, lib, std::path::Path::new(&path), delay, under));
    })
    .map_err(|e| e.to_string())?;
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => {
            tracing::info!(target: "mpv", "video preview opened (libmpv, {})", if under { "under the page" } else { "on top" });
            Ok(serde_json::json!({ "mode": "mpv", "under": under }))
        }
        Ok(Err(e)) => {
            tracing::warn!(target: "mpv", "video preview: still frames ({e})");
            Ok(serde_json::json!({ "mode": "frames", "reason": e }))
        }
        Err(_) => {
            tracing::warn!(target: "mpv", "video preview: the player did not start in 10 s");
            Ok(serde_json::json!({ "mode": "frames", "reason": "the player did not start" }))
        }
    }
}

/// Where the video placeholder is (CSS pixels of the page), or hidden.
#[tauri::command]
fn video_rect(
    w: tauri::WebviewWindow,
    video: State<'_, Arc<video::Video>>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    visible: bool,
) {
    let k = w.scale_factor().unwrap_or(1.0);
    let r = visible.then(|| {
        (
            (x * k).round() as i32,
            (y * k).round() as i32,
            (width * k).round() as i32,
            (height * k).round() as i32,
        )
    });
    let v = video.inner().clone();
    let _ = w.run_on_main_thread(move || v.place(r));
}

/// The front end reports a smoke scenario as rendered (the driver waits
/// on the page's promise instead; kept for manual checks).
#[tauri::command]
fn smoke_ready(tag: String) -> String {
    tag
}

pub fn run(opts: Options) -> anyhow::Result<()> {
    applog::init("gui");
    let mut h = match Host::new(&opts) {
        Ok(h) => h,
        Err(e) => {
            tracing::error!(target: "app", "dubfit-gui did not start: {e:#}");
            return Err(e);
        }
    };
    h.frames_only = opts.smoke.is_some();
    let host = Arc::new(h);
    {
        let a = host.api.clone();
        std::thread::Builder::new()
            .name("startup-log".into())
            .spawn(move || a.log_startup("dubfit-gui"))?;
    }
    let video = Arc::new(video::Video::default());
    let ctx = tauri::generate_context!();
    let o = opts.clone();
    tauri::Builder::default()
        .manage(host.clone())
        .manage(video.clone())
        .invoke_handler(tauri::generate_handler![
            api_call,
            pick_files,
            pick_path,
            pick_project,
            smoke_ready,
            video_open,
            video_rect
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            // Core events → the front end.
            let mut rx = host.api.subscribe();
            let h2 = handle.clone();
            std::thread::Builder::new()
                .name("api-events".into())
                .spawn(move || {
                    loop {
                        match rx.blocking_recv() {
                            Ok(ev) => {
                                let _ = h2.emit("api-event", ev);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        }
                    }
                })?;
            // The playhead → the front end (30 Hz while playing) and the
            // video.
            let (h4, p4, v4) = (handle.clone(), host.player.clone(), video.clone());
            std::thread::Builder::new()
                .name("player-tick".into())
                .spawn(move || {
                    let mut last = Value::Null;
                    loop {
                        std::thread::sleep(Duration::from_millis(33));
                        let st = p4.state();
                        let playing = st["playing"] == true;
                        if playing || st != last {
                            let _ = h4.emit("player-tick", &st);
                            if v4.active() {
                                v4.follow(st["pos"].as_f64().unwrap_or(0.0), playing);
                            }
                            last = st;
                        }
                    }
                })?;
            let w = app
                .get_webview_window("main")
                .expect("main window from tauri.conf.json");
            if let Some(dir) = o.smoke.clone() {
                shot::start(w, dir, host.clone(), o.smoke_only.clone());
            } else {
                w.show()?;
            }
            if let Some(secs) = o.exit_after {
                let h3 = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(secs));
                    h3.exit(0);
                });
            }
            Ok(())
        })
        .run(ctx)
        .map_err(|e| anyhow::anyhow!("{e}"))
}
