//! The mkvmerge command builder: base video with its kept
//! tracks, chapters and font attachments, plus the fitted dub (and its
//! compatibility track) and subtitles, in validator order and with explicit
//! flags; then `mkvpropedit --add-track-statistics-tags`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::{Arg, ToolCommand, ToolId, Tools};

use crate::error::MuxError;
use crate::mkv::TrackKind;

/// One track taken from an input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MuxTrack {
    /// mkvmerge track id within its input (0 for an elementary stream).
    pub id: u32,
    pub kind: TrackKind,
    pub lang: String,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub commentary: bool,
    /// `--sync TID:ms`: container delay (the reference's, for a fitted
    /// dub), or a constant subtitle shift.
    pub sync_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Attachments {
    None,
    All,
    Ids(Vec<u32>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MuxInput {
    pub path: PathBuf,
    pub tracks: Vec<MuxTrack>,
    pub chapters: bool,
    pub attachments: Attachments,
    pub global_tags: bool,
    /// Tracks whose own tags are not copied (`--track-tags !ids`): the
    /// app writes them.
    #[serde(default)]
    pub track_tags_off: Vec<u32>,
    /// `--tags ID:FILE` per track.
    #[serde(default)]
    pub track_tags: Vec<(u32, PathBuf)>,
}

/// A file attached by the app (`--attach-file`): a cover or a font.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttachFile {
    pub path: PathBuf,
    /// The attachment's name in the file (`cover.jpg`, the font's name).
    pub name: String,
    pub mime: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MuxSpec {
    pub output: PathBuf,
    /// MKV Title: `Some("")` writes an empty title.
    pub title: Option<String>,
    pub inputs: Vec<MuxInput>,
    /// Output order as (input index, track id).
    pub order: Vec<(usize, u32)>,
    /// `--global-tags` XML (TMDB/IMDB/TVDB IDs, [`crate::tags`]).
    #[serde(default)]
    pub global_tags: Option<PathBuf>,
    /// `--chapters` XML (an edited list); every input then has
    /// `--no-chapters`.
    #[serde(default)]
    pub chapters: Option<PathBuf>,
    /// Covers and fonts attached from files.
    #[serde(default)]
    pub attach: Vec<AttachFile>,
}

fn plain(s: impl Into<String>) -> Arg {
    Arg::Str(s.into().into())
}

fn yn(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

impl MuxSpec {
    /// Checks that `order` lists exactly the selected tracks.
    pub fn validate(&self) -> Result<(), MuxError> {
        let mut all: Vec<(usize, u32)> = self
            .inputs
            .iter()
            .enumerate()
            .flat_map(|(i, inp)| inp.tracks.iter().map(move |t| (i, t.id)))
            .collect();
        let mut ord = self.order.clone();
        all.sort();
        ord.sort();
        if all != ord {
            return Err(MuxError::Spec(format!(
                "track order {:?} does not list the selected tracks {:?}",
                self.order, all
            )));
        }
        Ok(())
    }

    /// mkvmerge arguments (without the program).
    pub fn args(&self) -> Result<Vec<Arg>, MuxError> {
        self.validate()?;
        let mut a: Vec<Arg> = vec![plain("-o"), Arg::Path(self.output.clone())];
        if let Some(t) = &self.title {
            a.push(plain("--title"));
            a.push(plain(t.clone()));
        }
        if let Some(g) = &self.global_tags {
            a.push(plain("--global-tags"));
            a.push(Arg::Path(g.clone()));
        }
        if let Some(c) = &self.chapters {
            a.push(plain("--chapters"));
            a.push(Arg::Path(c.clone()));
        }
        for f in &self.attach {
            a.push(plain("--attachment-name"));
            a.push(plain(f.name.clone()));
            a.push(plain("--attachment-mime-type"));
            a.push(plain(f.mime.clone()));
            a.push(plain("--attach-file"));
            a.push(Arg::Path(f.path.clone()));
        }
        for inp in &self.inputs {
            let ids = |k: TrackKind| -> Vec<String> {
                inp.tracks
                    .iter()
                    .filter(|t| t.kind == k)
                    .map(|t| t.id.to_string())
                    .collect()
            };
            for (k, sel, none) in [
                (TrackKind::Video, "--video-tracks", "--no-video"),
                (TrackKind::Audio, "--audio-tracks", "--no-audio"),
                (TrackKind::Subtitles, "--subtitle-tracks", "--no-subtitles"),
            ] {
                let v = ids(k);
                if v.is_empty() {
                    a.push(plain(none));
                } else {
                    a.push(plain(sel));
                    a.push(plain(v.join(",")));
                }
            }
            if !inp.chapters || self.chapters.is_some() {
                a.push(plain("--no-chapters"));
            }
            if !inp.track_tags_off.is_empty() {
                a.push(plain("--track-tags"));
                a.push(plain(format!(
                    "!{}",
                    inp.track_tags_off
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )));
            }
            for (id, f) in &inp.track_tags {
                a.push(plain("--tags"));
                a.push(Arg::PrefixedPath(format!("{id}:"), f.clone()));
            }
            if !inp.global_tags {
                a.push(plain("--no-global-tags"));
            }
            match &inp.attachments {
                Attachments::None => a.push(plain("--no-attachments")),
                Attachments::All => {}
                Attachments::Ids(v) if v.is_empty() => a.push(plain("--no-attachments")),
                Attachments::Ids(v) => {
                    a.push(plain("--attachments"));
                    a.push(plain(
                        v.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
                    ));
                }
            }
            for t in &inp.tracks {
                let id = t.id;
                a.push(plain("--language"));
                a.push(plain(format!("{id}:{}", t.lang)));
                a.push(plain("--track-name"));
                a.push(plain(format!(
                    "{id}:{}",
                    t.name.clone().unwrap_or_default()
                )));
                a.push(plain("--default-track-flag"));
                a.push(plain(format!("{id}:{}", yn(t.default))));
                a.push(plain("--forced-display-flag"));
                a.push(plain(format!("{id}:{}", yn(t.forced))));
                if t.kind != TrackKind::Video {
                    a.push(plain("--commentary-flag"));
                    a.push(plain(format!("{id}:{}", yn(t.commentary))));
                }
                if let Some(ms) = t.sync_ms {
                    a.push(plain("--sync"));
                    a.push(plain(format!("{id}:{ms}")));
                }
            }
            a.push(Arg::Path(inp.path.clone()));
        }
        a.push(plain("--track-order"));
        a.push(plain(
            self.order
                .iter()
                .map(|(f, t)| format!("{f}:{t}"))
                .collect::<Vec<_>>()
                .join(","),
        ));
        Ok(a)
    }

    pub fn command(&self, tools: &Tools) -> Result<ToolCommand, MuxError> {
        let mut c = tools.command(ToolId::Mkvmerge)?;
        for a in self.args()? {
            c = c.push(a);
        }
        Ok(c.timeout(Duration::from_secs(3600))
            .idle_timeout(Duration::from_secs(600)))
    }

    /// The command line shown for approval.
    pub fn display(&self, tools: &Tools) -> Result<String, MuxError> {
        Ok(format!(
            "{}\n{}",
            self.command(tools)?.display(),
            propedit_command(tools, &self.output)?.display()
        ))
    }

    /// Runs mkvmerge (exit 1 = warnings) and then mkvpropedit.
    pub fn run(&self, tools: &Tools) -> Result<MuxRun, MuxError> {
        if let Some(d) = self.output.parent() {
            std::fs::create_dir_all(d).map_err(|e| MuxError::Io(d.to_owned(), e))?;
        }
        let o = self.command(tools)?.run()?;
        let code = o.status.code();
        if code.unwrap_or(2) > 1 {
            return Err(MuxError::Tool {
                tool: "mkvmerge".into(),
                code,
                tail: tail(&o.stdout_lossy(), 12),
            });
        }
        let warnings: Vec<String> = o
            .stdout_lossy()
            .lines()
            .filter(|l| l.starts_with("Warning"))
            .map(str::to_string)
            .collect();
        let p = propedit_command(tools, &self.output)?.run()?;
        if !p.success() {
            return Err(MuxError::Tool {
                tool: "mkvpropedit".into(),
                code: p.status.code(),
                tail: tail(&p.stdout_lossy(), 12),
            });
        }
        Ok(MuxRun {
            output: self.output.clone(),
            mkvmerge_warnings: warnings,
            secs: (o.elapsed + p.elapsed).as_secs_f64(),
        })
    }
}

fn tail(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().collect();
    v[v.len().saturating_sub(n)..].join("\n")
}

/// `mkvpropedit FILE --add-track-statistics-tags`.
pub fn propedit_command(tools: &Tools, file: &Path) -> Result<ToolCommand, MuxError> {
    Ok(tools
        .command(ToolId::Mkvpropedit)?
        .path_arg(file)
        .arg("--add-track-statistics-tags")
        .timeout(Duration::from_secs(1800)))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MuxRun {
    pub output: PathBuf,
    pub mkvmerge_warnings: Vec<String>,
    pub secs: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &[Arg]) -> Vec<String> {
        a.iter()
            .map(|x| match x {
                Arg::Str(s) => s.to_string_lossy().into_owned(),
                Arg::Path(p) => p.display().to_string(),
                Arg::PrefixedPath(pre, p) => format!("{pre}{}", p.display()),
            })
            .collect()
    }

    #[test]
    fn attaches_files_with_name_and_type() {
        let spec = MuxSpec {
            output: "out.mkv".into(),
            title: None,
            inputs: vec![MuxInput {
                path: "base.mkv".into(),
                tracks: vec![MuxTrack {
                    id: 0,
                    kind: TrackKind::Video,
                    lang: "und".into(),
                    name: None,
                    default: true,
                    forced: false,
                    commentary: false,
                    sync_ms: None,
                }],
                chapters: true,
                attachments: Attachments::Ids(vec![3]),
                global_tags: false,
                track_tags_off: vec![0],
                track_tags: vec![(0, "t0.xml".into())],
            }],
            order: vec![(0, 0)],
            global_tags: Some("g.xml".into()),
            chapters: Some("ch.xml".into()),
            attach: vec![AttachFile {
                path: "grab.jpg".into(),
                name: "cover.jpg".into(),
                mime: "image/jpeg".into(),
            }],
        };
        let a = s(&spec.args().unwrap()).join(" ");
        assert!(a.contains("--global-tags g.xml --chapters ch.xml"), "{a}");
        assert!(
            a.contains("--attachment-name cover.jpg --attachment-mime-type image/jpeg --attach-file grab.jpg"),
            "{a}"
        );
        // The edited list replaces the input's chapters.
        assert!(a.contains("--no-chapters"), "{a}");
        assert!(a.contains("--no-global-tags --attachments 3"), "{a}");
        assert!(a.contains("--track-tags !0 --tags 0:t0.xml"), "{a}");
    }
}
