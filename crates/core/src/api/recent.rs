//! Home's recent list: what each remembered project or season is and where
//! it stands, read without opening it in the [`Api`] and without writing a
//! byte of it.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{Api, workflow_for};
use crate::pipeline::Session;
use crate::season::Season;

/// One remembered project or season.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Glance {
    pub path: PathBuf,
    /// `season`, `episode` (a project in a season's `*.episodes` folder),
    /// `film`; `missing` when the file is gone, `unreadable` when it can't
    /// be read.
    pub kind: String,
    pub name: String,
    pub folder: String,
    /// Last change (Unix seconds).
    pub modified: Option<i64>,
    /// The workflow step (`current` 1–7 and its id) of the project, or of
    /// the season's first episode not yet muxed.
    pub step: Option<usize>,
    pub step_id: Option<String>,
    /// Open review items there.
    pub open: usize,
    /// The project (every episode of the season) is muxed.
    pub muxed: bool,
    /// Seasons: the episode the state is about, and how many there are.
    pub episode: Option<String>,
    pub episodes: usize,
    /// An older project format: shown, not read further; it is updated when
    /// it is opened.
    pub old_format: bool,
    pub error: Option<String>,
}

fn modified(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// A project's name (its base's title), step, open items and muxed, read
/// read only: an older format is only marked.
fn project_glance(p: &Path, g: &mut Glance) -> anyhow::Result<()> {
    let s = match Session::read_only(p) {
        Ok(s) => s,
        Err(project::ProjectError::OldFormat(_)) => {
            g.old_format = true;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let st = s.project.state();
    if st.legacy_pending {
        g.old_format = true;
        return Ok(());
    }
    if let Some(b) = st.base_source() {
        let t = crate::roles::release_title_guess(&b.file_name());
        g.name = t.split(" · ").next().unwrap_or(&t).to_string();
    }
    g.open = st.unresolved_review().count();
    g.muxed = s.project.meta("muxed")?.is_some();
    let w = workflow_for(&s, &[], &[]).map_err(|e| anyhow::anyhow!("{e}"))?;
    g.step = Some(w.current);
    g.step_id = w
        .steps
        .get(w.current.saturating_sub(1))
        .map(|x| x.id.clone());
    Ok(())
}

fn glance(p: &Path) -> Glance {
    let mut g = Glance {
        path: p.to_path_buf(),
        folder: p
            .parent()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        name: p
            .file_stem()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ..Default::default()
    };
    if !p.is_file() {
        g.kind = "missing".into();
        return g;
    }
    g.modified = modified(p);
    let season = p
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dubseason"));
    let r = if season {
        g.kind = "season".into();
        Season::open(p).map(|s| {
            g.name = s.name.clone();
            g.episodes = s.episodes.len();
            g.muxed = !s.episodes.is_empty();
            for e in &s.episodes {
                let mut eg = Glance::default();
                if e.project.is_file() && project_glance(&e.project, &mut eg).is_ok() && eg.muxed {
                    // The newest change of any episode is the season's.
                    g.modified = g.modified.max(modified(&e.project));
                    continue;
                }
                g.muxed = false;
                g.episode = Some(e.id.clone());
                g.step = eg.step;
                g.step_id = eg.step_id;
                g.open = eg.open;
                g.old_format = eg.old_format;
                if e.project.is_file() {
                    g.modified = g.modified.max(modified(&e.project));
                }
                break;
            }
        })
    } else {
        let in_season = p
            .parent()
            .and_then(|d| d.file_name())
            .is_some_and(|n| n.to_string_lossy().ends_with(".episodes"));
        g.kind = if in_season { "episode" } else { "film" }.into();
        let stem = g.name.clone();
        let r = project_glance(p, &mut g);
        // An episode: the show's name and the episode ("Example Show S01E01").
        if in_season && g.name != stem && !g.name.contains(&stem) {
            g.name = format!("{} {stem}", g.name);
        }
        r
    };
    if let Err(e) = r {
        g.kind = "unreadable".into();
        g.error = Some(format!("{e:#}"));
    }
    g
}

impl Api {
    /// Home's recent rows: each path's kind, name, folder, step, open
    /// items, muxed and last change. Read only; the open project and season
    /// stay as they are.
    pub fn recent_glance(&self, paths: &[PathBuf]) -> Vec<Glance> {
        paths.iter().map(|p| glance(p)).collect()
    }
}
