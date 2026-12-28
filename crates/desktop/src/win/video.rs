//! The editor's video preview: libmpv in a native child window of the main
//! window, placed over the rectangle the front end reports (`video_rect`)
//! and slaved to the player's clock (exact seeks when paused or after a
//! jump; while playing, mpv plays and is re-seeked when it drifts more than
//! 150 ms). libmpv (`libmpv-2.dll`, from the tools
//! layout or its override) is loaded at runtime; without it the front end
//! shows still frames from ffmpeg instead (`app_video_frame`).
//!
//! Under the page (the default): the child window sits at the bottom of the
//! main window's children, below the WebView2 window, and the
//! webview's default background is transparent; the page leaves a hole in
//! its backgrounds over the video rectangle, so web menus and dialogs draw
//! above the video and the mouse always reaches the page. On top (the
//! older way, a setting): the child window covers the page there.

// libmpv's C API and the Win32 window calls. This module and `shot` are
// the only unsafe code of the crate.
#![allow(unsafe_code, reason = "libmpv FFI and the Win32 child window")]

use std::ffi::{CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GWL_STYLE, HWND_BOTTOM, HWND_TOP, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETREDRAW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_DISABLED,
};

/// The child window's style: under the page it must not clip the webview
/// sibling above it out of its own drawing (no `WS_CLIPSIBLINGS`).
fn style(under: bool) -> WINDOW_STYLE {
    if under {
        WS_CHILD | WS_DISABLED
    } else {
        WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED
    }
}
use windows::core::w;

type Handle = c_void;
const FORMAT_DOUBLE: c_int = 5;

struct Lib {
    _lib: libloading::Library,
    create: unsafe extern "C" fn() -> *mut Handle,
    initialize: unsafe extern "C" fn(*mut Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(*mut Handle),
    set_option_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int,
    command: unsafe extern "C" fn(*mut Handle, *mut *const c_char) -> c_int,
}

impl Lib {
    fn load(path: &Path) -> Result<Self, String> {
        // SAFETY: libmpv is loaded from the tools layout or the user's
        // override only; its initialisers are those of a normal DLL.
        let lib = unsafe { libloading::Library::new(path) }
            .map_err(|e| format!("{}: {e}", path.display()))?;
        macro_rules! sym {
            ($n:literal) => {
                // SAFETY: the signatures match libmpv's client.h (API v2).
                *unsafe { lib.get($n) }.map_err(|e| format!("missing symbol: {e}"))?
            };
        }
        Ok(Self {
            create: sym!(b"mpv_create\0"),
            initialize: sym!(b"mpv_initialize\0"),
            terminate_destroy: sym!(b"mpv_terminate_destroy\0"),
            set_option_string: sym!(b"mpv_set_option_string\0"),
            set_property_string: sym!(b"mpv_set_property_string\0"),
            get_property: sym!(b"mpv_get_property\0"),
            command: sym!(b"mpv_command\0"),
            _lib: lib,
        })
    }
}

struct Mpv {
    lib: Lib,
    h: *mut Handle,
    /// The child window (as an integer: HWNDs are not Send).
    wnd: isize,
    file: Option<PathBuf>,
    last_seek: f64,
    /// Below the webview or on top of it.
    under: bool,
}

// SAFETY: the mpv handle is thread-safe by libmpv's contract (every
// client API call may come from any thread); the window handle is only an
// integer here and every window call goes through the UI thread.
unsafe impl Send for Mpv {}

fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl Mpv {
    fn opt(&self, k: &str, v: &str) {
        let (k, v) = (cs(k), cs(v));
        // SAFETY: `h` is a live handle; the strings outlive the call.
        unsafe { (self.lib.set_option_string)(self.h, k.as_ptr(), v.as_ptr()) };
    }
    fn prop(&self, k: &str, v: &str) {
        let (k, v) = (cs(k), cs(v));
        // SAFETY: as above.
        unsafe { (self.lib.set_property_string)(self.h, k.as_ptr(), v.as_ptr()) };
    }
    fn cmd(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cs(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: a NULL-terminated array of live C strings.
        unsafe { (self.lib.command)(self.h, ptrs.as_mut_ptr()) };
    }
    fn time(&self) -> Option<f64> {
        let k = cs("time-pos");
        let mut v = 0f64;
        // SAFETY: FORMAT_DOUBLE writes one f64 into `v`.
        let r = unsafe {
            (self.lib.get_property)(
                self.h,
                k.as_ptr(),
                FORMAT_DOUBLE,
                &mut v as *mut f64 as *mut c_void,
            )
        };
        (r >= 0).then_some(v)
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: the handle is destroyed once, here.
        unsafe { (self.lib.terminate_destroy)(self.h) };
    }
}

#[derive(Default)]
pub struct Video {
    mpv: Mutex<Option<Mpv>>,
    /// The base video's delay (output second t is video second t+delay).
    delay: Mutex<f64>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Video {
    /// Creates the child window and mpv on first use (UI thread).
    pub fn open(
        &self,
        parent: HWND,
        lib: Option<PathBuf>,
        file: &Path,
        delay: f64,
        under: bool,
    ) -> Result<(), String> {
        *lock(&self.delay) = delay;
        let mut g = lock(&self.mpv);
        if g.is_none() {
            let lib = lib.ok_or("Video preview needs the player library (Settings → Tools)")?;
            let lib = Lib::load(&lib)?;
            // SAFETY: a plain STATIC child of the main window; mpv draws
            // into it. Disabled so mouse input goes to nobody.
            let wnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!(""),
                    style(under),
                    0,
                    0,
                    16,
                    16,
                    Some(parent),
                    None,
                    None,
                    None,
                )
            }
            .map_err(|e| e.to_string())?;
            // SAFETY: mpv_create has no preconditions.
            let h = unsafe { (lib.create)() };
            if h.is_null() {
                // SAFETY: the window was created above.
                unsafe {
                    let _ = DestroyWindow(wnd);
                }
                return Err("the player library could not start".into());
            }
            let m = Mpv {
                lib,
                h,
                wnd: wnd.0 as isize,
                file: None,
                last_seek: -1.0,
                under,
            };
            m.opt("wid", &(wnd.0 as isize).to_string());
            for (k, v) in [
                ("vo", "gpu"),
                ("hwdec", "auto-safe"),
                ("aid", "no"),
                ("sid", "no"),
                ("osc", "no"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("keep-open", "always"),
                ("idle", "yes"),
                ("pause", "yes"),
                ("hr-seek", "yes"),
            ] {
                m.opt(k, v);
            }
            // SAFETY: a fresh handle.
            if unsafe { (m.lib.initialize)(m.h) } < 0 {
                return Err("the player library failed to initialise".into());
            }
            *g = Some(m);
        }
        let m = g.as_mut().expect("created above");
        if m.under != under {
            // The setting changed: restyle the window in place.
            let wnd = HWND(m.wnd as *mut c_void);
            // SAFETY: our own child window, on the UI thread.
            unsafe {
                SetWindowLongPtrW(wnd, GWL_STYLE, style(under).0 as isize);
                let _ = SetWindowPos(
                    wnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            m.under = under;
        }
        if m.file.as_deref() != Some(file) {
            m.cmd(&["loadfile", &file.display().to_string()]);
            m.file = Some(file.to_owned());
        }
        Ok(())
    }

    /// Places the child window (physical pixels) or hides it (UI thread).
    pub fn place(&self, rect: Option<(i32, i32, i32, i32)>) {
        let g = lock(&self.mpv);
        let Some(m) = g.as_ref() else { return };
        let wnd = HWND(m.wnd as *mut c_void);
        // SAFETY: our own child window, on the UI thread.
        unsafe {
            match rect {
                Some((x, y, w, h)) if w > 0 && h > 0 => {
                    // Under the page: the bottom of the main window's
                    // children, so the webview stays above it.
                    let z = if m.under { HWND_BOTTOM } else { HWND_TOP };
                    let _ = SetWindowPos(wnd, Some(z), x, y, w, h, SWP_NOACTIVATE);
                    let _ = ShowWindow(wnd, SW_SHOWNOACTIVATE);
                    SendMessageW(wnd, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
                }
                _ => {
                    let _ = ShowWindow(wnd, SW_HIDE);
                }
            }
        }
    }

    /// Follows the player: `t` output seconds, playing or not.
    pub fn follow(&self, t: f64, playing: bool) {
        let mut g = lock(&self.mpv);
        let Some(m) = g.as_mut() else { return };
        let vt = t + *lock(&self.delay);
        if playing {
            m.prop("pause", "no");
            if m.time().is_some_and(|x| (x - vt).abs() > 0.15) {
                m.cmd(&["seek", &format!("{vt:.3}"), "absolute+exact"]);
            }
            m.last_seek = -1.0;
        } else {
            m.prop("pause", "yes");
            if (m.last_seek - vt).abs() > 0.0005 {
                // Half a millisecond early, six decimals: a seek to a
                // frame's own timestamp shows that frame, not the next.
                let at = (vt - 0.0005).max(0.0);
                m.cmd(&["seek", &format!("{at:.6}"), "absolute+exact"]);
                m.last_seek = vt;
            }
        }
    }

    /// mpv's position (video seconds).
    pub fn time(&self) -> Option<f64> {
        lock(&self.mpv).as_ref().and_then(|m| m.time())
    }

    pub fn active(&self) -> bool {
        lock(&self.mpv).is_some()
    }
}
