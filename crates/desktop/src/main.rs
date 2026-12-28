//! `dubfit-gui [PROJECT.dubfit | SEASON.dubseason] [--port N] [--no-mcp]
//!             [--prefs FILE] [--smoke DIR [--smoke-only TAGS]] [--exit-after SECS]`
// Release builds on Windows have no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    let opts = dubfit_desktop::options::Options::parse(std::env::args().skip(1))?;
    #[cfg(windows)]
    {
        dubfit_desktop::win::run(opts)
    }
    #[cfg(not(windows))]
    {
        let _ = opts;
        anyhow::bail!("dubfit-gui runs on Windows only (WebView2)")
    }
}
