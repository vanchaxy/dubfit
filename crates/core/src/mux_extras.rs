//! The Mux step's cover, chapters, tags and fonts: the parts of the mux
//! plan built from `ProjectState::mux_extras`, and the report
//! `output_preview` and `mux_extras` show.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use mux::chapters::{self, Chapter};
use mux::image::{ImageInfo, image_info};
use mux::scenes::{self, SceneMap};
use mux::tags::{SimpleTag, TagGroup, is_statistics, junk_reason};
use mux::{AttachFile, Finding, MkvFile, Severity};
use project::{ChapterChoice, ChapterEntry, CoverSrc, MuxExtras, TagAction};
use serde::{Deserialize, Serialize};

use crate::pipeline::Session;

/// A cover slot as it will be attached.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverLine {
    /// `portrait` or `landscape`.
    pub slot: String,
    /// `file`, `base` or `frame`.
    pub from: String,
    /// The base's own cover, kept by default (nobody chose this slot).
    #[serde(default)]
    pub auto: bool,
    /// "from cover.jpg of the base", "frame at 0:01:10.000", the file name.
    pub from_words: String,
    pub src: CoverSrc,
    pub file: PathBuf,
    /// The attachment's name in the output (`cover.jpg`, `cover_land.png`).
    pub name: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// An image attachment of the base (a cover candidate).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseImage {
    pub id: u32,
    pub name: String,
    pub mime: String,
    pub bytes: u64,
}

/// One chapter as it will be muxed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterLine {
    pub n: usize,
    pub start: f64,
    pub time: String,
    pub name: String,
    pub lang: String,
    pub name_uk: Option<String>,
    pub note: Option<String>,
    /// Against the base video's scenes; `None`: not checked.
    #[serde(default)]
    pub scene: Option<SceneLine>,
}

/// A chapter against the scenes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneLine {
    /// The frame the chapter falls in starts a scene.
    pub on_start: bool,
    /// Frames to the nearest scene start (positive: the chapter is early).
    pub frames_off: i64,
    /// The scene start to snap to (`None`: none within 2 s).
    pub start: Option<f64>,
    /// "on the first frame of a scene", "6 frames before …", "mid-scene".
    pub words: String,
}

/// One tag line: a base tag (kept, edited, stripped), one of ours
/// (added) or the app's database IDs (`app`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagLine {
    /// `global` or a layout track id.
    pub target: String,
    pub target_words: String,
    pub level: Option<u32>,
    pub name: String,
    pub value: String,
    pub base_value: Option<String>,
    /// `kept`, `edited`, `stripped` (a source tag left out: the default),
    /// `added` or `app`.
    pub state: String,
    pub junk: Option<String>,
}

/// One font the subtitles need, or a font file the user added.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontLine {
    pub name: String,
    /// `attached`, `system`, `missing` or `unused` (an added file the
    /// subtitles don't use).
    pub status: String,
    /// Where an attached font comes from ("the base", a file name).
    pub from: Option<String>,
    /// The output subtitle tracks using it (names).
    pub tracks: Vec<String>,
    /// Per track: how many dialogue lines use it (style or `\fn`).
    #[serde(default)]
    pub uses: Vec<FontUse>,
    /// The user's font file, when it is one.
    pub file: Option<PathBuf>,
}

/// How many dialogue lines of a track use a font.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontUse {
    pub track: String,
    pub cues: usize,
}

/// One attachment of the output, or a base attachment left out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachLine {
    pub name: String,
    pub mime: String,
    pub from: String,
    /// `font`, `cover` or `other`.
    pub kind: String,
    /// In the output.
    pub kept: bool,
    /// The base attachment id (for keep / strip).
    pub id: Option<u32>,
}

/// Something "Strip junk" would remove.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JunkLine {
    /// `tag` or `attachment`.
    pub kind: String,
    pub target: String,
    pub target_words: String,
    pub name: String,
    pub value: String,
    pub reason: String,
    pub id: Option<u32>,
    /// Already left out of the output (a junk attachment not kept).
    pub already: bool,
}

/// Everything the Mux step shows about cover, chapters, tags and fonts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtrasReport {
    pub cover: Vec<CoverLine>,
    pub base_images: Vec<BaseImage>,
    /// `base`, `source <id>`, `none` or `edited`.
    pub chapters_from: String,
    pub chapters_from_words: String,
    pub chapters_edited: bool,
    pub chapter_list: Vec<ChapterLine>,
    pub tags: Vec<TagLine>,
    pub fonts_report: Vec<FontLine>,
    pub attachments_list: Vec<AttachLine>,
    pub junk: Vec<JunkLine>,
    /// The scene threshold the chapters were checked with.
    #[serde(default)]
    pub scene_threshold: f64,
}

/// How a chapter time is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Snap {
    /// The first frame of a scene within 2 s, else an I-frame within 5 s.
    #[default]
    Auto,
    Keyframe,
    Scene,
    None,
}

/// The scene check of a planned list: a line per chapter (`None` past the
/// video's end) and a `chapter_scene` Warn per chapter that is not on the
/// first frame of a scene.
pub fn scene_check(
    list: &[Chapter],
    map: &SceneMap,
    threshold: f64,
    duration: Option<f64>,
) -> (Vec<Option<SceneLine>>, Vec<Finding>) {
    let mut lines = Vec::new();
    let mut findings = Vec::new();
    for (i, c) in list.iter().enumerate() {
        if duration.is_some_and(|d| c.start >= d) {
            lines.push(None);
            continue;
        }
        let p = map.place(c.start, scenes::SCENE_REACH, threshold);
        let words = scenes::placement_words(&p);
        if !p.on_start {
            let who = if c.name.trim().is_empty() {
                format!("chapter {}", i + 1)
            } else {
                format!("chapter {} '{}'", i + 1, c.name.trim())
            };
            let at = chapters::fmt_time(c.start, false);
            let message = match p.start {
                Some(s) => format!(
                    "{who} at {at} is {words} ({})",
                    chapters::fmt_time(s, false)
                ),
                None => format!(
                    "{who} at {at} is mid-scene: no scene start within {} s at threshold {threshold:.2} (a fade? lower the scene threshold)",
                    scenes::SCENE_REACH
                ),
            };
            findings.push(Finding {
                severity: Severity::Warn,
                rule: "chapter_scene".into(),
                track: None,
                message,
            });
        }
        lines.push(Some(SceneLine {
            on_start: p.on_start,
            frames_off: p.frames_off,
            start: p.start,
            words,
        }));
    }
    (lines, findings)
}

/// An output track the tags can target.
#[derive(Debug, Clone)]
pub struct TrackRef {
    /// Layout track id.
    pub track: String,
    pub words: String,
    /// Mux input index and track id there.
    pub input: usize,
    pub mkv_id: u32,
    /// The source file a kept / synced track comes from.
    pub source: Option<PathBuf>,
    pub uid: Option<u64>,
}

/// The tag part of a plan.
#[derive(Debug, Default)]
pub struct TagsPart {
    pub lines: Vec<TagLine>,
    /// Groups the app writes as the global tags (`None`: none; the base's
    /// own are never copied).
    pub global: Option<Vec<TagGroup>>,
    /// Per output track: (input, mkv id, tags XML; `None`: no tags).
    pub per_track: Vec<(usize, u32, Option<String>)>,
}

pub fn chapter_of(e: &ChapterEntry) -> Chapter {
    Chapter {
        start: e.start,
        name: e.name.clone(),
        lang: e.lang.clone(),
        name_uk: e.name_uk.clone(),
    }
}

pub fn entry_of(c: &Chapter) -> ChapterEntry {
    ChapterEntry {
        start: c.start,
        name: c.name.clone(),
        lang: c.lang.clone(),
        name_uk: c.name_uk.clone(),
        note: None,
    }
}

fn line_of(n: usize, c: &Chapter, note: Option<String>) -> ChapterLine {
    ChapterLine {
        n,
        start: c.start,
        time: chapters::fmt_time(c.start, false),
        name: c.name.clone(),
        lang: c.lang.clone(),
        name_uk: c.name_uk.clone(),
        note,
        scene: None,
    }
}

fn file_name_of(p: &Path) -> String {
    p.file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// The images of a base that can be covers.
pub fn base_images(base: &MkvFile) -> Vec<BaseImage> {
    base.attachments
        .iter()
        .filter(|a| {
            let c = a.content_type.to_ascii_lowercase();
            c == "image/jpeg" || c == "image/png" || a.is_cover()
        })
        .map(|a| BaseImage {
            id: a.id,
            name: a.file_name.clone(),
            mime: a.content_type.clone(),
            bytes: a.size,
        })
        .collect()
}

/// The base attachment a cover slot takes when nobody chose one:
/// `cover.*` (`cover_land.*`), else `small_cover.*`
/// (`small_cover_land.*`).
pub fn base_cover_default(base: &MkvFile, landscape: bool) -> Option<u32> {
    let stem = if landscape { "cover_land" } else { "cover" };
    let of = |want: &str| {
        base.attachments.iter().find(|a| {
            a.is_cover()
                && a.file_name
                    .to_ascii_lowercase()
                    .rsplit_once('.')
                    .is_some_and(|(s, _)| s == want)
        })
    };
    of(stem)
        .or_else(|| of(&format!("small_{stem}")))
        .map(|a| a.id)
}

/// The cover a slot gets: the choice, or the base's own cover by default
/// (`true`: kept from the base automatically).
pub fn slot_cover(
    choice: &Option<CoverSrc>,
    base: Option<&MkvFile>,
    landscape: bool,
) -> (Option<CoverSrc>, bool) {
    match choice {
        Some(CoverSrc::None) => (None, false),
        Some(c) => (Some(c.clone()), false),
        None => match base.and_then(|b| base_cover_default(b, landscape)) {
            Some(id) => (Some(CoverSrc::Base { attachment: id }), true),
            None => (None, false),
        },
    }
}

/// Applies the tag edits for `target` to a source's tag groups (statistics
/// dropped) and adds ours; returns the groups and the lines.
fn edit_groups(
    ex: &MuxExtras,
    target: &str,
    words: &str,
    groups: &[TagGroup],
    add_level: Option<u32>,
) -> (Vec<TagGroup>, Vec<TagLine>) {
    let edits: Vec<&project::TagEdit> = ex.tags.iter().filter(|e| e.target == target).collect();
    let mut out = Vec::new();
    let mut lines = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for g in groups {
        let mut ng = TagGroup {
            simples: vec![],
            ..g.clone()
        };
        for t in g.simples.iter().filter(|t| !is_statistics(&t.name)) {
            // The first base tag of a name is the one an edit means.
            let first = !seen.contains(&t.name);
            seen.push(t.name.clone());
            let e = edits
                .iter()
                .find(|e| first && e.name == t.name && e.action != TagAction::Add);
            // Source tags are left out unless kept or edited.
            let (state, value) = match e.map(|e| e.action) {
                Some(TagAction::Keep) => ("kept", t.value.clone()),
                Some(TagAction::Edit) => (
                    "edited",
                    e.and_then(|e| e.value.clone()).unwrap_or_default(),
                ),
                _ => ("stripped", t.value.clone()),
            };
            if state != "stripped" {
                ng.simples.push(SimpleTag {
                    value: value.clone(),
                    ..t.clone()
                });
            }
            lines.push(TagLine {
                target: target.into(),
                target_words: words.into(),
                level: g.target_type_value,
                name: t.name.clone(),
                value,
                base_value: Some(t.value.clone()),
                state: state.into(),
                junk: junk_reason(&t.name, &t.value),
            });
        }
        if !ng.simples.is_empty() {
            out.push(ng);
        }
    }
    let added: Vec<SimpleTag> = edits
        .iter()
        .filter(|e| e.action == TagAction::Add)
        .map(|e| SimpleTag {
            name: e.name.clone(),
            value: e.value.clone().unwrap_or_default(),
            lang: None,
        })
        .collect();
    for a in &added {
        lines.push(TagLine {
            target: target.into(),
            target_words: words.into(),
            level: add_level,
            name: a.name.clone(),
            value: a.value.clone(),
            base_value: None,
            state: "added".into(),
            junk: None,
        });
    }
    if !added.is_empty() {
        out.push(TagGroup {
            target_type_value: add_level,
            simples: added,
            ..Default::default()
        });
    }
    (out, lines)
}

impl Session {
    /// The cover slot's image file (extracted from the base or grabbed
    /// from its video once, in the project cache) and its header.
    pub fn cover_file(&self, src: &CoverSrc) -> Result<(PathBuf, ImageInfo, String)> {
        let st = self.project.state();
        let base = st.base_source().ok_or_else(|| anyhow!("no base source"))?;
        let (path, words) = match src {
            CoverSrc::File { path } => (path.clone(), file_name_of(path)),
            CoverSrc::Base { attachment } => {
                let key = self.prober().probe(&base.path)?.hash.key();
                let tools = self.tools.clone();
                let bp = base.path.clone();
                let id = *attachment;
                let (p, _) = self.cache.get_or_produce(
                    "covers",
                    &format!("{key}-a{id}.img"),
                    |tmp: &Path| -> Result<()> {
                        tools
                            .command(tools::ToolId::Mkvextract)?
                            .path_arg(&bp)
                            .arg("attachments")
                            .prefixed_path_arg(format!("{id}:"), tmp)
                            .run_checked()?;
                        Ok(())
                    },
                )?;
                let m = mux::identify(&self.tools, &base.path)?;
                let n = m
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.file_name.clone())
                    .unwrap_or_else(|| format!("attachment {id}"));
                (p, format!("{n} of the base"))
            }
            CoverSrc::None => bail!("no cover in this slot"),
            CoverSrc::Frame { at } => {
                let key = self.prober().probe(&base.path)?.hash.key();
                let ms = (at * 1000.0).round() as i64;
                let tools = self.tools.clone();
                let bp = base.path.clone();
                let at = *at;
                let (p, _) = self.cache.get_or_produce(
                    "covers",
                    &format!("{key}-f{ms}.jpg"),
                    |tmp: &Path| -> Result<()> {
                        tools
                            .command(tools::ToolId::Ffmpeg)?
                            .args(["-v", "error", "-y", "-ss"])
                            .arg(format!("{at:.3}"))
                            .arg("-i")
                            .path_arg(&bp)
                            .args([
                                "-map",
                                "0:v:0",
                                "-frames:v",
                                "1",
                                "-q:v",
                                "2",
                                "-f",
                                "image2",
                            ])
                            .path_arg(tmp)
                            .run_checked()?;
                        Ok(())
                    },
                )?;
                (p, format!("a frame at {}", chapters::fmt_time(at, false)))
            }
        };
        let b = std::fs::read(&path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
        let info = image_info(&b)
            .ok_or_else(|| anyhow!("{}: not a JPEG or PNG image", file_name_of(&path)))?;
        Ok((path, info, words))
    }

    /// The covers as attachments, with their lines; a cover that can't be
    /// read is a finding.
    pub fn cover_part(
        &self,
        ex: &MuxExtras,
        base: Option<&MkvFile>,
    ) -> (Vec<CoverLine>, Vec<AttachFile>, Vec<Finding>) {
        let mut lines = Vec::new();
        let mut files = Vec::new();
        let mut findings = Vec::new();
        for (slot, stem, choice, landscape) in [
            ("portrait", "cover", &ex.cover, false),
            ("landscape", "cover_land", &ex.cover_land, true),
        ] {
            let (Some(src), auto) = slot_cover(choice, base, landscape) else {
                continue;
            };
            let src = &src;
            match self.cover_file(src) {
                Ok((file, info, words)) => {
                    let name = format!("{stem}.{}", info.ext());
                    let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
                    files.push(AttachFile {
                        path: file.clone(),
                        name: name.clone(),
                        mime: info.mime().into(),
                    });
                    lines.push(CoverLine {
                        slot: slot.into(),
                        from: match src {
                            CoverSrc::File { .. } => "file",
                            CoverSrc::Base { .. } => "base",
                            CoverSrc::Frame { .. } => "frame",
                            CoverSrc::None => "none",
                        }
                        .into(),
                        auto,
                        from_words: words,
                        src: src.clone(),
                        file,
                        name,
                        mime: info.mime().into(),
                        width: info.width,
                        height: info.height,
                        bytes,
                    });
                }
                Err(e) => findings.push(Finding {
                    severity: Severity::Warn,
                    rule: "cover".into(),
                    track: None,
                    message: format!("the {slot} cover can't be used: {e:#}"),
                }),
            }
        }
        (lines, files, findings)
    }

    /// A value read from a source file with a tool, cached as JSON per
    /// file name, size and time (`kind/<path hash>-<size>-<time>.json`).
    fn per_file<T: Serialize + serde::de::DeserializeOwned>(
        &self,
        kind: &str,
        path: &Path,
        read: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<T> {
        let key = file_key(path)?;
        if let Some(p) = self.cache.get(kind, &key)
            && let Ok(v) = serde_json::from_slice::<T>(&std::fs::read(&p)?)
        {
            return Ok(v);
        }
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = self
            .cache
            .path("tmp", &format!("{kind}-{}-{n}.xml", std::process::id()))?;
        let v = read(&tmp);
        let _ = std::fs::remove_file(&tmp);
        let v = v?;
        std::fs::write(self.cache.path(kind, &key)?, serde_json::to_vec(&v)?)?;
        Ok(v)
    }

    /// Chapters of a source file (none when it has none or isn't
    /// Matroska); cached per file.
    pub fn source_chapters(&self, path: &Path) -> Result<Vec<Chapter>> {
        self.per_file("chapters", path, |tmp| {
            Ok(chapters::extract(&self.tools, path, tmp)?)
        })
    }

    /// The chapters the output will have (for the editor's ruler).
    pub fn output_chapters(&self) -> Vec<Chapter> {
        match &self.project.state().mux_extras.chapters {
            Some(l) => l.iter().map(chapter_of).collect(),
            None => self.chosen_chapters().unwrap_or_default(),
        }
    }

    /// Tags of a source file.
    pub fn source_tags(&self, path: &Path) -> Result<Vec<TagGroup>> {
        self.per_file("source-tags", path, |tmp| {
            Ok(mux::tags::extract_tags(&self.tools, path, tmp)?)
        })
    }

    /// The chapters the chosen source gives (before any edit).
    pub fn chosen_chapters(&self) -> Result<Vec<Chapter>> {
        let st = self.project.state();
        let path = match &st.chapters {
            ChapterChoice::None => return Ok(vec![]),
            ChapterChoice::Base => st.base_source().map(|s| s.path.clone()),
            ChapterChoice::Source { source } => st.source(*source).map(|s| s.path.clone()),
        }
        .ok_or_else(|| anyhow!("the chapters' source is gone"))?;
        self.source_chapters(&path)
    }

    /// The chapter part of a plan: where they come from, the list, and
    /// the XML to write for an edited list.
    pub fn chapter_part(
        &self,
        ex: &MuxExtras,
        duration: Option<f64>,
    ) -> (ExtrasReport, Option<String>, Vec<Finding>) {
        let st = self.project.state();
        let mut r = ExtrasReport::default();
        let (from, words) = match &st.chapters {
            ChapterChoice::Base => ("base".to_string(), "from the base".to_string()),
            ChapterChoice::None => ("none".into(), "none".into()),
            ChapterChoice::Source { source } => (
                format!("source {source}"),
                format!(
                    "from {}",
                    st.source(*source)
                        .map(|s| s.file_name())
                        .unwrap_or_else(|| format!("source {source}"))
                ),
            ),
        };
        let mut findings = Vec::new();
        let (list, xml) = match &ex.chapters {
            Some(l) => {
                r.chapters_from = "edited".into();
                r.chapters_from_words = format!("edited here (first taken {words})");
                r.chapters_edited = true;
                let list: Vec<Chapter> = l.iter().map(chapter_of).collect();
                r.chapter_list = l
                    .iter()
                    .enumerate()
                    .map(|(i, e)| line_of(i + 1, &chapter_of(e), e.note.clone()))
                    .collect();
                let xml = chapters::to_xml(&list);
                (list, Some(xml))
            }
            None => {
                r.chapters_from = from;
                r.chapters_from_words = words;
                let list = self.chosen_chapters().unwrap_or_else(|e| {
                    findings.push(Finding {
                        severity: Severity::Info,
                        rule: "chapters".into(),
                        track: None,
                        message: format!("chapters not read: {e:#}"),
                    });
                    vec![]
                });
                r.chapter_list = list
                    .iter()
                    .enumerate()
                    .map(|(i, c)| line_of(i + 1, c, None))
                    .collect();
                (list, None)
            }
        };
        findings.extend(chapters::check(&list, duration));
        r.scene_threshold = self.scene_threshold();
        if !list.is_empty() && st.base_source().is_some() {
            let times: Vec<f64> = list.iter().map(|c| c.start).collect();
            match self.scene_map(&times) {
                Ok(map) => {
                    let (lines, f) = scene_check(&list, &map, r.scene_threshold, duration);
                    for (l, sc) in r.chapter_list.iter_mut().zip(lines) {
                        l.scene = sc;
                    }
                    findings.extend(f);
                }
                Err(e) => findings.push(Finding {
                    severity: Severity::Info,
                    rule: "chapter_scene".into(),
                    track: None,
                    message: format!("chapters not checked against scenes: {e:#}"),
                }),
            }
        }
        (r, xml, findings)
    }

    /// The scene threshold of the project.
    pub fn scene_threshold(&self) -> f64 {
        self.project
            .state()
            .mux_extras
            .scene_threshold
            .unwrap_or(scenes::DEFAULT_THRESHOLD)
    }

    /// The base video's time base, frame rate and start (cached per file).
    pub fn base_clock(&self) -> Result<(PathBuf, scenes::VideoClock)> {
        let base = self
            .project
            .state()
            .base_source()
            .map(|s| s.path.clone())
            .ok_or_else(|| anyhow!("no base video"))?;
        let c = self.per_file("video-clock", &base, |_| {
            Ok(scenes::video_clock(&self.tools, &base)?)
        })?;
        Ok((base, c))
    }

    /// The base video's scene scores around `times` (±2.5 s each): read
    /// from the project cache, the parts not decoded yet scanned once and
    /// added to it.
    pub fn scene_map(&self, times: &[f64]) -> Result<SceneMap> {
        let (base, clock) = self.base_clock()?;
        let key = file_key(&base)?;
        let mut map = self
            .cache
            .get("scenes", &key)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<SceneMap>(&b).ok())
            .filter(|m| m.time_base == clock.time_base)
            .unwrap_or_else(|| SceneMap::new(clock.time_base));
        let want: Vec<(f64, f64)> = times
            .iter()
            .map(|t| (t - scenes::SCAN_PAD, t + scenes::SCAN_PAD))
            .collect();
        let missing = map.missing(&want);
        if missing.is_empty() {
            return Ok(map);
        }
        for (a, b) in missing {
            // Half a second more before: the first frame decoded has no score.
            let from = if a <= 0.0 { 0.0 } else { (a - 0.5).max(0.0) };
            let frames = scenes::scan(&self.tools, &base, from, b, clock.time_base)?;
            map.add(&frames, (from, b));
        }
        let p = self.cache.path("scenes", &key)?;
        let tmp = p.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(&map)?)?;
        std::fs::rename(&tmp, &p)?;
        Ok(map)
    }

    /// Puts every chapter that is not on a scene start on its nearest
    /// start within 2 s; how many moved.
    pub fn snap_all_to_scenes(&self, list: &mut [ChapterEntry]) -> Result<usize> {
        let times: Vec<f64> = list.iter().map(|c| c.start).collect();
        let map = self.scene_map(&times)?;
        let thr = self.scene_threshold();
        let mut moved = 0;
        for c in list.iter_mut() {
            let p = map.place(c.start, scenes::SCENE_REACH, thr);
            if p.on_start {
                continue;
            }
            if let Some(to) = p.start {
                c.note = Some(chapters::scene_note(c.start, to, p.frames_off));
                c.start = to;
                moved += 1;
            }
        }
        Ok(moved)
    }

    /// Places a chapter time: on the first frame of the nearest scene
    /// within 2 s, on the nearest I-frame of the base within 5 s, either
    /// (auto: the scene start first), or exact; with the note.
    pub fn snap_chapter_time(&self, t: f64, snap: Snap) -> (f64, Option<String>) {
        let Some(base) = self.project.state().base_source().map(|s| s.path.clone()) else {
            return (t, None);
        };
        let scene = || -> Result<Option<(f64, String)>> {
            let map = self.scene_map(&[t])?;
            let Some(i) = map.nearest_start(t, scenes::SCENE_REACH, self.scene_threshold()) else {
                return Ok(None);
            };
            let off = map.frame_at(t).map_or(0, |f| i as i64 - f as i64);
            let to = map.frames[i].t;
            Ok(Some((to, chapters::scene_note(t, to, off))))
        };
        let keyframe = || match chapters::keyframes_near(&self.tools, &base, t, 5.0) {
            Ok(c) => match chapters::snap(t, &c, 5.0) {
                Some(x) if (x - t).abs() < 0.0005 => (x, Some("on an I-frame".to_string())),
                Some(x) => (
                    x,
                    Some(format!(
                        "snapped to an I-frame (was {})",
                        chapters::fmt_time(t, false)
                    )),
                ),
                None => (t, Some("no I-frame within 5 s: kept as set".into())),
            },
            Err(e) => (t, Some(format!("not snapped ({e})"))),
        };
        match snap {
            Snap::None => (t, None),
            Snap::Keyframe => keyframe(),
            Snap::Scene => match scene() {
                Ok(Some((to, note))) => (to, Some(note)),
                Ok(None) => (
                    t,
                    Some(format!(
                        "no scene start within {} s: kept as set",
                        scenes::SCENE_REACH
                    )),
                ),
                Err(e) => (t, Some(format!("not snapped ({e:#})"))),
            },
            Snap::Auto => match scene() {
                Ok(Some((to, note))) => (to, Some(note)),
                _ => keyframe(),
            },
        }
    }

    /// The tag part of a plan: base global tags and the tags of the
    /// output's kept tracks with the edits, ours added, the IDs.
    pub fn tags_part(
        &self,
        ex: &MuxExtras,
        base: &Path,
        tracks: &[TrackRef],
        ids: &[(&'static str, String)],
        series: bool,
    ) -> TagsPart {
        let mut part = TagsPart::default();
        let mut cache: BTreeMap<PathBuf, Vec<TagGroup>> = BTreeMap::new();
        let mut tags_of = |p: &Path| -> Vec<TagGroup> {
            cache
                .entry(p.to_owned())
                .or_insert_with(|| self.source_tags(p).unwrap_or_default())
                .clone()
        };
        let level = if series { 70 } else { 50 };
        // Global: the base's are left out unless kept or edited; ours and
        // the database IDs go in.
        let base_groups: Vec<TagGroup> = tags_of(base)
            .into_iter()
            .filter(TagGroup::is_global)
            .map(|mut g| {
                if !ids.is_empty() {
                    g.simples
                        .retain(|t| !matches!(t.name.as_str(), "IMDB" | "TMDB" | "TVDB" | "TVDB2"));
                }
                g
            })
            .collect();
        let (mut groups, lines) = edit_groups(ex, "global", "Global", &base_groups, Some(50));
        part.lines.extend(lines);
        if !ids.is_empty() {
            for (n, v) in ids {
                part.lines.push(TagLine {
                    target: "global".into(),
                    target_words: "Global".into(),
                    level: Some(level),
                    name: (*n).into(),
                    value: v.clone(),
                    base_value: None,
                    state: "app".into(),
                    junk: None,
                });
            }
            groups.push(TagGroup {
                target_type_value: Some(level),
                simples: ids
                    .iter()
                    .map(|(n, v)| SimpleTag {
                        name: (*n).into(),
                        value: v.clone(),
                        lang: None,
                    })
                    .collect(),
                ..Default::default()
            });
        }
        if !groups.is_empty() {
            part.global = Some(groups);
        }
        // Per track.
        for t in tracks {
            let src_groups: Vec<TagGroup> = match (&t.source, t.uid) {
                (Some(p), Some(uid)) => tags_of(p)
                    .into_iter()
                    .filter(|g| g.track_uids.contains(&uid))
                    .map(|mut g| {
                        g.track_uids.clear();
                        g
                    })
                    .collect(),
                _ => vec![],
            };
            let (groups, lines) = edit_groups(ex, &t.track, &t.words, &src_groups, None);
            part.lines.extend(lines);
            // A source track's own tags are always replaced by what we
            // write (none unless kept, edited or added).
            if t.source.is_some() || ex.tags.iter().any(|e| e.target == t.track) {
                let xml = (!groups.is_empty()).then(|| mux::tags::tags_xml(&groups));
                part.per_track.push((t.input, t.mkv_id, xml));
            }
        }
        part
    }

    /// Attachments of the base and the junk preview.
    pub fn attachment_part(
        &self,
        ex: &MuxExtras,
        base: &MkvFile,
    ) -> (Vec<AttachLine>, Vec<JunkLine>) {
        let mut lines = Vec::new();
        let mut junk = Vec::new();
        for a in &base.attachments {
            let kind = if a.is_font() {
                "font"
            } else if a.is_cover() {
                "cover"
            } else {
                "other"
            };
            let as_cover = [(&ex.cover, false), (&ex.cover_land, true)]
                .into_iter()
                .any(|(c, l)| {
                    slot_cover(c, Some(base), l).0 == Some(CoverSrc::Base { attachment: a.id })
                });
            let kept = a.is_font() || as_cover || ex.keep_attachments.contains(&a.id);
            lines.push(AttachLine {
                name: a.file_name.clone(),
                mime: a.content_type.clone(),
                from: "the base".into(),
                kind: kind.into(),
                kept,
                id: Some(a.id),
            });
            if a.is_junk() {
                junk.push(JunkLine {
                    kind: "attachment".into(),
                    target: "global".into(),
                    target_words: "Attachment".into(),
                    name: a.file_name.clone(),
                    value: a.content_type.clone(),
                    reason: "not a font or a cover".into(),
                    id: Some(a.id),
                    already: !kept,
                });
            }
        }
        (lines, junk)
    }

    /// The font files the user added: (path, MIME, family names), or why
    /// one can't be used.
    pub fn user_fonts(&self, ex: &MuxExtras) -> (Vec<UserFont>, Vec<Finding>) {
        let mut out = Vec::new();
        let mut findings = Vec::new();
        for p in &ex.fonts {
            match std::fs::read(p) {
                Ok(b) => match crate::fonts::font_kind(&b) {
                    Some(m) => out.push((p.clone(), m, crate::fonts::font_names(&b))),
                    None => findings.push(Finding {
                        severity: Severity::Warn,
                        rule: "fonts".into(),
                        track: None,
                        message: format!("{} is not a TTF, OTF or TTC font", file_name_of(p)),
                    }),
                },
                Err(e) => findings.push(Finding {
                    severity: Severity::Warn,
                    rule: "fonts".into(),
                    track: None,
                    message: format!("the font file {} can't be read: {e}", file_name_of(p)),
                }),
            }
        }
        (out, findings)
    }

    /// Changes the Mux extras as one history node.
    pub fn set_extras(&mut self, extras: MuxExtras, label: &str) -> Result<project::NodeId> {
        if self.project.state().mux_extras == extras {
            bail!("nothing changed");
        }
        self.apply_labeled(
            project::Op::SetMuxExtras { extras },
            project::Actor::User,
            label,
        )
    }
}

/// The cache key of a source file: `<path hash>-<size>-<time>.json`.
fn file_key(path: &Path) -> Result<String> {
    let m = std::fs::metadata(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    // FNV-1a of the path: one cache entry per file.
    let h = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
    Ok(format!("{h:016x}-{}-{mtime}.json", m.len()))
}

/// A font file the user added: path, MIME and family names.
pub type UserFont = (PathBuf, &'static str, Vec<String>);

/// Junk tag lines: base tags with a link or promo words that are still in
/// the output.
pub fn junk_tags(lines: &[TagLine]) -> Vec<JunkLine> {
    lines
        .iter()
        .filter(|l| l.base_value.is_some() && l.state != "stripped")
        .filter_map(|l| {
            Some(JunkLine {
                kind: "tag".into(),
                target: l.target.clone(),
                target_words: l.target_words.clone(),
                name: l.name.clone(),
                value: l.base_value.clone().unwrap_or_default(),
                reason: l.junk.clone()?,
                id: None,
                already: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mux::MkvAttachment;

    fn base(names: &[&str]) -> MkvFile {
        MkvFile {
            path: "base.mkv".into(),
            container: "Matroska".into(),
            title: None,
            duration_ns: None,
            tracks: vec![],
            attachments: names
                .iter()
                .enumerate()
                .map(|(i, n)| MkvAttachment {
                    id: i as u32 + 1,
                    content_type: if n.ends_with(".png") {
                        "image/png"
                    } else {
                        "image/jpeg"
                    }
                    .into(),
                    file_name: (*n).into(),
                    size: 100,
                })
                .collect(),
            chapters: 0,
            global_tags: 0,
        }
    }

    #[test]
    fn the_bases_cover_is_kept_by_default() {
        let b = base(&[
            "poster.jpg",
            "small_cover.jpg",
            "Cover.JPG",
            "small_cover_land.png",
        ]);
        // cover.* before small_cover.*; the landscape slot takes the small one.
        assert_eq!(
            slot_cover(&None, Some(&b), false),
            (Some(CoverSrc::Base { attachment: 3 }), true)
        );
        assert_eq!(
            slot_cover(&None, Some(&b), true),
            (Some(CoverSrc::Base { attachment: 4 }), true)
        );
        // Removed by the user, or replaced: no default.
        assert_eq!(
            slot_cover(&Some(CoverSrc::None), Some(&b), false),
            (None, false)
        );
        let f = CoverSrc::Frame { at: 1.0 };
        assert_eq!(
            slot_cover(&Some(f.clone()), Some(&b), false),
            (Some(f), false)
        );
        // Another image is no cover.
        assert_eq!(
            slot_cover(&None, Some(&base(&["poster.jpg"])), false),
            (None, false)
        );
        assert_eq!(slot_cover(&None, None, false), (None, false));
    }

    #[test]
    fn scene_check_findings() {
        // 24 fps, cuts at frames 240 (10 s) and 480 (20 s); the video's
        // start scanned too.
        let mut map = SceneMap::new((1, 1000));
        let frames: Vec<scenes::SceneFrame> = (0..600)
            .map(|i| scenes::SceneFrame {
                t: (i as f64 * 1000.0 / 24.0).round() / 1000.0,
                score: Some(match i {
                    0 => 1.0,
                    240 => 0.9,
                    480 => 0.4,
                    _ => 0.01,
                }),
            })
            .collect();
        map.add(&frames, (0.0, 25.0));
        let ch = |t: f64, n: &str| Chapter {
            start: t,
            name: n.into(),
            lang: "eng".into(),
            name_uk: None,
        };
        let list = vec![
            ch(0.0, "Prologue"),
            ch(9.8, "Opening"),
            ch(20.01, "Part A"),
            ch(15.0, ""),
            ch(30.0, "Past"),
        ];
        let (lines, f) = scene_check(&list, &map, 0.3, Some(25.0));
        assert!(lines[0].as_ref().unwrap().on_start);
        let l = lines[1].as_ref().unwrap();
        assert_eq!((l.on_start, l.frames_off, l.start), (false, 5, Some(10.0)));
        assert!(lines[2].as_ref().unwrap().on_start);
        assert_eq!(lines[3].as_ref().unwrap().words, "mid-scene");
        assert!(lines[4].is_none());
        let m: Vec<&str> = f.iter().map(|x| x.message.as_str()).collect();
        assert_eq!(
            m,
            vec![
                "chapter 2 'Opening' at 0:00:09.800 is 5 frames before the first frame of a scene (0:00:10.000)",
                "chapter 4 at 0:00:15.000 is mid-scene: no scene start within 2 s at threshold 0.30 (a fade? lower the scene threshold)",
            ]
        );
        assert!(
            f.iter()
                .all(|x| x.rule == "chapter_scene" && x.severity == Severity::Warn)
        );
        // A higher threshold: the 20 s cut no longer counts.
        let (_, f) = scene_check(&list, &map, 0.5, Some(25.0));
        assert!(f.iter().any(
            |x| x.message.starts_with("chapter 3 'Part A'") && x.message.contains("mid-scene")
        ));
    }
}
