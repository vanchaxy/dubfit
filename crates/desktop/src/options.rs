//! Command line of `dubfit-gui` (the desktop app).

use std::path::PathBuf;

use anyhow::{Context, bail};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// Project to open at start.
    pub project: Option<PathBuf>,
    /// Season to open at start (`.dubseason`).
    pub season: Option<PathBuf>,
    /// MCP port (overrides and saves the user config's port).
    pub port: Option<u16>,
    /// Do not start the MCP HTTP server.
    pub no_mcp: bool,
    /// Smoke test: take the screenshots into this folder, write
    /// `smoke.json` there and exit.
    pub smoke: Option<PathBuf>,
    /// Quit after this many seconds (tests).
    pub exit_after: Option<u64>,
    /// Smoke test: only the scenarios whose tag starts with one of these.
    pub smoke_only: Vec<String>,
    /// The preferences file (default: `desktop.json` beside the user
    /// config).
    pub prefs: Option<PathBuf>,
}

pub const USAGE: &str = "dubfit-gui [PROJECT.dubfit | SEASON.dubseason] [--season FILE] [--port N] [--no-mcp] [--prefs FILE] [--smoke DIR [--smoke-only TAG,...]] [--exit-after SECS]";

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> anyhow::Result<Self> {
        let mut o = Options::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            let mut val = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
            match a.as_str() {
                "--port" => o.port = Some(val("--port")?.parse().context("--port")?),
                "--no-mcp" => o.no_mcp = true,
                "--smoke" => o.smoke = Some(PathBuf::from(val("--smoke")?)),
                "--smoke-only" => {
                    o.smoke_only = val("--smoke-only")?
                        .split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect()
                }
                "--prefs" => o.prefs = Some(PathBuf::from(val("--prefs")?)),
                "--season" => o.season = Some(PathBuf::from(val("--season")?)),
                "--exit-after" => {
                    o.exit_after = Some(val("--exit-after")?.parse().context("--exit-after")?)
                }
                "--project" | "-p" => o.project = Some(PathBuf::from(val("--project")?)),
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                x if x.starts_with('-') => bail!("unknown option {x}\n{USAGE}"),
                x if x.ends_with(".dubseason") => o.season = Some(PathBuf::from(x)),
                x => o.project = Some(PathBuf::from(x)),
            }
        }
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_project_port_and_smoke() {
        let a = |v: &[&str]| Options::parse(v.iter().map(|s| s.to_string()));
        let o = a(&[
            "P.dubfit",
            "--port",
            "47111",
            "--smoke",
            "shots",
            "--smoke-only",
            "season,tools",
        ])
        .unwrap();
        assert_eq!(o.smoke_only, ["season", "tools"]);
        assert_eq!(o.project, Some(PathBuf::from("P.dubfit")));
        assert_eq!(o.port, Some(47111));
        assert_eq!(o.smoke, Some(PathBuf::from("shots")));
        assert!(a(&["--nope"]).is_err());
        assert_eq!(
            a(&["S1.dubseason"]).unwrap().season,
            Some(PathBuf::from("S1.dubseason"))
        );
        assert!(a(&["--port"]).is_err());
        assert!(a(&["--no-mcp"]).unwrap().no_mcp);
    }
}
