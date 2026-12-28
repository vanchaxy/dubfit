//! Test support shared by the workspace's tests. Nothing here is part of the
//! app.
//!
//! * **Fixtures**: the small tracked files in `<workspace>/testdata`
//!   ([`fixture`]).
//! * **Tools** resolve through the normal [`tools::Tools`] resolver:
//!   `$DUBFIT_TOOLS_DIR`, else `<workspace>/dev-tools.toml` — a folder laid
//!   out like the bundled `tools\<name>\`. PATH is never searched;
//!   `$DUBFIT_FFMPEG` / `$DUBFIT_FFPROBE` still override those two. Tests that
//!   need a tool call [`have_tools`] and skip with a message without it.
//! * **Work folders** for big intermediates: `$DUBFIT_TEST_WORK/<name>`,
//!   default `<target>/tmp/<name>`.
//! * **[`http`]**: a small local HTTP server.

use std::path::{Path, PathBuf};

pub use tools::ToolId;
use tools::{ToolSettings, Tools};

pub mod http;

/// Overrides the root of the test work folders.
const WORK_ENV: &str = "DUBFIT_TEST_WORK";

/// The workspace root (the folder holding the top-level `Cargo.toml`).
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/testkit sits two levels below the workspace root")
        .to_path_buf()
}

/// Small tracked fixtures: `<workspace>/testdata/<rel>`.
pub fn fixture(rel: &str) -> PathBuf {
    workspace_root().join("testdata").join(rel)
}

/// Tool settings for tests (see the crate docs). With no configuration at
/// all the tools folder is an empty placeholder, so every tool resolves as
/// missing instead of picking up something unrelated.
pub fn tool_settings() -> ToolSettings {
    let root = workspace_root();
    let mut s = match ToolSettings::dev(&root) {
        Ok(Some(s)) => s,
        Ok(None) => ToolSettings::default(),
        Err(e) => panic!("{e}"),
    };
    if s.tools_dir.is_none() {
        s.tools_dir = Some(target_dir().join("tmp").join("no-tools"));
    }
    for (env, t) in [
        ("DUBFIT_FFMPEG", ToolId::Ffmpeg),
        ("DUBFIT_FFPROBE", ToolId::Ffprobe),
    ] {
        if let Some(p) = std::env::var_os(env).filter(|v| !v.is_empty()) {
            s.overrides.insert(t, p.into());
        }
    }
    s
}

/// A resolver over [`tool_settings`].
pub fn tools() -> Tools {
    Tools::new(tool_settings())
}

/// The tools folder of [`tool_settings`], for front ends that take a
/// folder (`dubfit new --tools-dir`, `SettingsReq::tools_dir`).
pub fn tools_dir() -> PathBuf {
    tool_settings()
        .tools_dir
        .expect("tool_settings always sets tools_dir")
}

/// True when every tool resolves; otherwise prints the first missing one.
pub fn have_tools(list: &[ToolId]) -> bool {
    let t = tools();
    for &id in list {
        if let Err(e) = t.path(id) {
            eprintln!(
                "skipping: {e} (set {} or write dev-tools.toml)",
                tools::TOOLS_DIR_ENV
            );
            return false;
        }
    }
    true
}

/// The cargo target folder (`$CARGO_TARGET_DIR`, else `<workspace>/target`).
fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => workspace_root().join("target"),
    }
}

/// A work folder for big intermediates, created if needed:
/// `$DUBFIT_TEST_WORK/<name>`, else `<target>/tmp/<name>`.
pub fn work_dir(name: &str) -> PathBuf {
    let d = match std::env::var_os(WORK_ENV).filter(|v| !v.is_empty()) {
        Some(w) => PathBuf::from(w).join(name),
        None => target_dir().join("tmp").join(name),
    };
    std::fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{}: {e}", d.display()));
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_holds_the_workspace_manifest() {
        let root = workspace_root();
        let toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(toml.contains("[workspace]"));
        assert!(fixture("subs/sample.srt").is_file());
    }
}
