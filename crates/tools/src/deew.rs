//! deew 5.x's folder.
//!
//! deew finds its programs **next to `deew.exe`** (then on `PATH`, which the
//! app never relies on): `ffmpeg`, `ffprobe`, the `dee\` folder with the
//! DEE 6.7 CLIs, `dee_shim` and `truehdd`. It reads `config.toml` from the
//! same folder and, when that file is missing, writes the default and
//! **stops without encoding**. [`Tools::prepare_deew`] therefore links the
//! resolved tools into deew's folder (a junction / symlink for `dee\`, hard
//! links or copies for the programs) and writes a config with the app's
//! settings, so deew always uses exactly the binaries the app resolved.

use std::path::{Path, PathBuf};

use crate::{ToolError, ToolId, Tools};

/// What [`Tools::prepare_deew`] set up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeewDir {
    pub dir: PathBuf,
    /// Companions created by this call (`dee`, `ffmpeg.exe`, …).
    pub created: Vec<String>,
    /// Whether `config.toml` was (re)written.
    pub config_written: bool,
}

/// The config the app runs deew with. deew's defaults that contradict the
/// rebuild rules (90° phase shift, LFE low-pass) are off here as well as
/// on the command line; one encode per call, no logo.
pub fn config_toml(temp_dir: &Path) -> String {
    let t = temp_dir.to_string_lossy().replace('\'', "");
    format!(
        "# Written by Dub Fitter (Tools::prepare_deew); edits are overwritten.\n\
         temp_path = '{t}'\n\
         logo = 0\n\
         max_instances = 1\n\
         surround_phase_shift = false\n\
         low_pass_filter = false\n\
         surround_3db_attenuation = false\n\
         pipe = 'auto'\n\
         \n\
         [output]\n\
         \x20   path = ''\n\
         \x20   to_input = false\n\
         \x20   template = '{{stem}}'\n\
         \n\
         # Required by deew 5.6 (deew's own defaults; the app always passes -b).\n\
         [default_bitrates]\n\
         \x20   dd_1_0 = 128\n\
         \x20   dd_2_0 = 256\n\
         \x20   dd_5_1 = 640\n\
         \x20   ddp_1_0 = 128\n\
         \x20   ddp_2_0 = 256\n\
         \x20   ddp_5_1 = 1024\n\
         \x20   ddp_7_1_standard = 1536\n\
         \x20   ddp_7_1_bluray = 1536\n\
         \x20   ddp_atmos_streaming = 1024\n\
         \x20   ddp_atmos_standard = 1536\n\
         \x20   ddp_atmos_bluray = 1536\n\
         \x20   ac4_2_0 = 256\n\
         \x20   ac4_5_1 = 448\n\
         \x20   ac4_atmos = 448\n\
         \x20   ac4_ims = 256\n\
         \x20   aac_2_0 = 256\n\
         \n\
         [default_modes]\n\
         \x20   ddp = 'standard'\n\
         \x20   ddp_atmos = 'streaming'\n\
         \x20   ac4_ims = 'general'\n\
         \n\
         [summary_sections]\n\
         \x20   deew_info = true\n\
         \x20   binaries = true\n\
         \x20   input_info = true\n\
         \x20   output_info = true\n\
         \x20   other = true\n"
    )
}

/// The tables deew 5.6 refuses to start without.
pub const REQUIRED_TABLES: [&str; 3] = ["default_bitrates", "default_modes", "summary_sections"];

/// One plain sentence for a deew run that failed before encoding (its
/// config refused, a program it needs not found), ending with where to fix
/// it; `None` when the output says nothing of the kind.
pub fn explain_failure(output: &str) -> Option<String> {
    let low = output.to_lowercase();
    if let Some(i) = low.find("keys are missing from your config file") {
        let rest = &output[i..];
        let keys = rest
            .split_once(':')
            .map(|x| x.1)
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('.');
        return Some(format!(
            "The Dolby encoder (deew) refused its settings file: it needs {} that this Dub Fitter does not write. The installed deew is newer than this version supports; use the pinned deew 5.7.2 or update Dub Fitter (Settings → Tools).",
            if keys.is_empty() {
                "more settings".to_string()
            } else {
                format!("the settings {keys}")
            }
        ));
    }
    if low.contains("invalid config") || (low.contains("failed to read") && low.contains("config"))
    {
        return Some(
            "The Dolby encoder (deew) could not read its settings file next to deew.exe (Settings → Tools).".into(),
        );
    }
    for (needle, what) in [
        (
            "dee_ddp",
            "the DEE 6.7 folder (dee_ddp_encoder and the other DEE tools)",
        ),
        ("dee_shim", "dee_shim"),
        ("truehdd", "truehdd"),
        ("ffprobe", "ffprobe"),
        ("ffmpeg", "ffmpeg"),
        ("'dee'", "the DEE 6.7 folder"),
    ] {
        if low.contains(needle)
            && (low.contains("not found")
                || low.contains("couldn't find")
                || low.contains("could not find")
                || low.contains("missing"))
        {
            return Some(format!(
                "The Dolby encoder (deew) can't find {what} next to deew.exe (Settings → Tools)."
            ));
        }
    }
    None
}

fn setup_err(reason: impl Into<String>) -> ToolError {
    ToolError::Setup {
        tool: ToolId::Deew,
        reason: reason.into(),
    }
}

/// `p` with backslashes only: `mklink` reads a `/` as a switch.
fn mklink_path(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\")
}

/// A directory link `link` → `target`: a junction on Windows, a symlink
/// elsewhere.
fn link_dir(target: &Path, link: &Path) -> Result<(), ToolError> {
    if cfg!(windows) {
        let mut c = std::process::Command::new("cmd.exe");
        crate::process::no_window(&mut c);
        let out = c
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(mklink_path(link))
            .arg(mklink_path(target))
            .output()
            .map_err(|e| setup_err(format!("mklink /J: {e}")))?;
        tracing::info!(
            target: "tools",
            "mklink /J {} {} exit {:?}",
            link.display(),
            target.display(),
            out.status.code()
        );
        if !out.status.success() {
            return Err(setup_err(format!(
                "mklink /J {} {}: {}",
                link.display(),
                target.display(),
                String::from_utf8_lossy(&out.stdout).trim()
            )));
        }
        return Ok(());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
            .map_err(|e| setup_err(format!("symlink {}: {e}", link.display())))
    }
    #[cfg(not(unix))]
    {
        Err(setup_err("no directory links on this platform"))
    }
}

/// A hard link `dst` → `src`, else a copy (different volume).
fn link_file(src: &Path, dst: &Path) -> Result<(), ToolError> {
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    std::fs::copy(src, dst).map(|_| ()).map_err(|e| {
        setup_err(format!(
            "copying {} → {}: {e}",
            src.display(),
            dst.display()
        ))
    })
}

impl Tools {
    /// Places deew's companions next to `deew.exe` and writes its
    /// `config.toml` (temp files in `temp_dir`). Idempotent: present files
    /// are kept, the config is rewritten only when it differs. ffmpeg,
    /// ffprobe and DEE are required; dee_shim and truehdd are linked when
    /// the app has them (deew then refuses only the encodes needing them).
    pub fn prepare_deew(&self, temp_dir: &Path) -> Result<DeewDir, ToolError> {
        let deew = self.path(ToolId::Deew)?;
        let dir = deew
            .parent()
            .ok_or_else(|| setup_err("deew has no folder"))?
            .to_path_buf();
        let mut created = Vec::new();
        let dee_exe = self.path(ToolId::Dee)?;
        let dee_dir = dee_exe
            .parent()
            .ok_or_else(|| setup_err("DEE has no folder"))?;
        let dee_link = dir.join("dee");
        if !dee_link.join(ToolId::Dee.file_name()).is_file() {
            if dee_link.symlink_metadata().is_ok() {
                return Err(setup_err(format!(
                    "{} exists but holds no {}; remove it so the app can link the DEE folder",
                    dee_link.display(),
                    ToolId::Dee.file_name()
                )));
            }
            link_dir(dee_dir, &dee_link)?;
            created.push("dee".to_string());
        }
        for (tool, required) in [
            (ToolId::Ffmpeg, true),
            (ToolId::Ffprobe, true),
            (ToolId::DeeShim, false),
            (ToolId::Truehdd, false),
        ] {
            let src = match self.path(tool) {
                Ok(p) => p,
                Err(e) if required => return Err(e),
                Err(_) => continue,
            };
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| tool.file_name().to_string());
            let dst = dir.join(&name);
            if !dst.is_file() {
                link_file(&src, &dst)?;
                created.push(name);
            }
        }
        std::fs::create_dir_all(temp_dir)
            .map_err(|e| setup_err(format!("{}: {e}", temp_dir.display())))?;
        let cfg = config_toml(temp_dir);
        let path = dir.join("config.toml");
        let config_written = std::fs::read_to_string(&path).ok().as_deref() != Some(cfg.as_str());
        if config_written {
            std::fs::write(&path, &cfg)
                .map_err(|e| setup_err(format!("{}: {e}", path.display())))?;
        }
        Ok(DeewDir {
            dir,
            created,
            config_written,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::ToolSettings;

    #[test]
    fn config_has_the_pinned_settings() {
        let c = config_toml(Path::new("D:\\work\\deew"));
        assert!(c.contains("temp_path = 'D:\\work\\deew'"));
        assert!(c.contains("surround_phase_shift = false"));
        assert!(c.contains("low_pass_filter = false"));
        assert!(c.contains("template = '{stem}'"));
        let t = toml::from_str::<toml::Table>(&c).unwrap();
        for k in REQUIRED_TABLES {
            assert!(t.get(k).is_some_and(|v| v.is_table()), "{k} missing");
        }
        assert_eq!(t["default_bitrates"]["ddp_2_0"].as_integer(), Some(256));
        assert_eq!(t["summary_sections"]["binaries"].as_bool(), Some(true));
    }

    /// deew 5.6.1 refusing an older config, and missing programs: one
    /// sentence naming what is missing, ending with Settings → Tools.
    #[test]
    fn deew_failures_name_what_is_missing() {
        let e = explain_failure(
            "ERROR: the following keys are missing from your config file: default_bitrates, summary_sections.\nUpdate your config file.",
        )
        .unwrap();
        assert!(e.contains("default_bitrates, summary_sections"), "{e}");
        assert!(e.ends_with("(Settings → Tools)."), "{e}");
        let e = explain_failure("ERROR: dee_shim not found next to deew or in PATH").unwrap();
        assert!(
            e.contains("dee_shim") && e.contains("Settings → Tools"),
            "{e}"
        );
        assert!(explain_failure("encoding 45%").is_none());
    }

    #[test]
    fn mklink_paths_have_backslashes() {
        assert_eq!(
            mklink_path(Path::new("C:/tools/deew\\dee")),
            "C:\\tools\\deew\\dee"
        );
        assert_eq!(mklink_path(Path::new("rel/dee")), "rel\\dee");
    }

    #[cfg(unix)]
    #[test]
    fn links_companions_next_to_deew() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        for (d, f) in [
            ("deew", "deew.exe"),
            ("ffmpeg", "ffmpeg.exe"),
            ("ffmpeg", "ffprobe.exe"),
            ("dee", "dee_ddp_encoder.exe"),
            ("dee_shim", "dee_shim.exe"),
        ] {
            std::fs::create_dir_all(t.join(d)).unwrap();
            std::fs::write(t.join(d).join(f), d).unwrap();
        }
        let tools = Tools::new(ToolSettings {
            tools_dir: Some(t.to_path_buf()),
            ..Default::default()
        });
        let r = tools.prepare_deew(&t.join("work/deew-temp")).unwrap();
        assert_eq!(r.dir, t.join("deew"));
        assert_eq!(
            r.created,
            ["dee", "ffmpeg.exe", "ffprobe.exe", "dee_shim.exe"]
        );
        assert!(r.config_written);
        assert!(t.join("deew/dee/dee_ddp_encoder.exe").is_file());
        assert_eq!(
            std::fs::read(t.join("deew/ffprobe.exe")).unwrap(),
            b"ffmpeg"
        );
        assert!(t.join("work/deew-temp").is_dir());
        // Second call: nothing to do.
        let r = tools.prepare_deew(&t.join("work/deew-temp")).unwrap();
        assert!(r.created.is_empty() && !r.config_written);
        // Without DEE it fails, naming DEE.
        let none = Tools::new(ToolSettings {
            tools_dir: Some(t.join("nothing")),
            ..Default::default()
        });
        assert!(none.prepare_deew(t).is_err());
    }
}
