//! The Mux step's cover, chapters, tags and fonts on the [`Api`]. Every
//! change is one history node.

use std::path::Path;

use mux::{chapters, scenes};
use project::{CoverSrc, MuxExtras, TagAction, TagEdit};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller};
use crate::mux_extras::{ExtrasReport, Snap, entry_of};
use crate::pipeline::Session;
use crate::types::*;

fn invalid(m: impl Into<String>) -> ApiError {
    ApiError::Invalid(m.into())
}

fn snap_of(s: &Option<String>) -> ApiResult<Snap> {
    Ok(match s.as_deref().unwrap_or("auto") {
        "auto" => Snap::Auto,
        "keyframe" | "iframe" | "i-frame" => Snap::Keyframe,
        "scene" => Snap::Scene,
        "none" | "exact" => Snap::None,
        x => {
            return Err(invalid(format!(
                "snap: auto, scene, keyframe or none, not '{x}'"
            )));
        }
    })
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn chapter_findings(f: &[mux::Finding]) -> Vec<mux::Finding> {
    f.iter()
        .filter(|x| x.rule == "chapters" || x.rule == "chapter_scene")
        .cloned()
        .collect()
}

/// The report, from the plan when it builds (every fit rendered), else
/// the parts that need no render (cover, chapters, global tags, the
/// base's attachments); with the chapter findings.
fn report(s: &Session) -> (ExtrasReport, Option<String>, Vec<mux::Finding>) {
    let st = s.project.state().clone();
    if !st.layout.is_empty()
        && let Ok(plan) = s.layout_mux_plan(&crate::layout_mux::LayoutMuxOptions {
            naming_gaps: true,
            ..Default::default()
        })
    {
        let f = chapter_findings(&plan.findings);
        return (plan.extras, None, f);
    }
    let ex = st.mux_extras.clone();
    let base = st
        .base_source()
        .and_then(|b| mux::identify(&s.tools, &b.path).ok());
    let duration = base
        .as_ref()
        .and_then(|b| b.duration_ns)
        .map(|n| n as f64 / 1e9);
    let (mut r, _, ch_findings) = s.chapter_part(&ex, duration);
    let (cover, _, _) = s.cover_part(&ex, base.as_ref());
    r.cover = cover;
    if let (Some(b), Some(src)) = (&base, st.base_source()) {
        r.base_images = crate::mux_extras::base_images(b);
        let (a, mut junk) = s.attachment_part(&ex, b);
        r.attachments_list = a;
        // The IDs as the plan writes them; series or film from the base's
        // file name.
        let set = &st.settings;
        let series = src
            .path
            .file_name()
            .and_then(|n| mux::ReleaseName::parse_file_name(&n.to_string_lossy()).ok())
            .is_some_and(|r| r.is_series());
        let ids = mux::GlobalIds {
            imdb: set.imdb.clone(),
            tmdb: set.tmdb.clone(),
            tvdb: set.tvdb.clone(),
        }
        .simple_tags(series)
        .unwrap_or_default();
        let tags = s.tags_part(&ex, &src.path, &[], &ids, series);
        junk.extend(crate::mux_extras::junk_tags(&tags.lines));
        r.tags = tags.lines;
        r.junk = junk;
    }
    (
        r,
        Some("fonts and per-track tags are listed once every fitted track is rendered".into()),
        chapter_findings(&ch_findings),
    )
}

/// The files the chapters can come from: every source with chapters, the
/// base first, with how many and whether it is the one chosen.
pub(crate) fn chapter_sources(st: &project::ProjectState) -> Value {
    let mut v: Vec<&project::SourceEntry> = st.sources.iter().filter(|x| x.chapters > 0).collect();
    v.sort_by_key(|x| (st.base != Some(x.id), x.id));
    json!(
        v.iter()
            .map(|x| {
                let base = st.base == Some(x.id);
                let chosen = match &st.chapters {
                    project::ChapterChoice::Base => base,
                    project::ChapterChoice::Source { source } => *source == x.id,
                    project::ChapterChoice::None => false,
                };
                json!({
                    "id": x.id,
                    "from": if base { "base".to_string() } else { x.id.to_string() },
                    "file_name": x.file_name(),
                    "chapters": x.chapters,
                    "base": base,
                    "chosen": chosen,
                })
            })
            .collect::<Vec<_>>()
    )
}

fn report_json(s: &Session) -> Value {
    let (r, partial, findings) = report(s);
    let mut v = serde_json::to_value(&r).unwrap_or(Value::Null);
    v["partial"] = json!(partial);
    v["chapter_findings"] = json!(
        findings
            .iter()
            .map(|f| json!({ "severity": f.severity, "rule": f.rule, "text": f.message }))
            .collect::<Vec<_>>()
    );
    v["extras"] = serde_json::to_value(&s.project.state().mux_extras).unwrap_or(Value::Null);
    v["chapter_sources"] = chapter_sources(s.project.state());
    v
}

impl Api {
    /// The Mux step's cover, chapters, tags, attachments, fonts and junk
    /// preview.
    pub fn mux_extras(&self, r: &EpReq) -> ApiResult<Value> {
        let s = Session::open(&self.ep_path(&r.ep)?)?;
        Ok(report_json(&s))
    }

    fn extras_change(
        &self,
        c: &Caller,
        f: impl FnOnce(&Session, &mut MuxExtras) -> ApiResult<String>,
    ) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let mut ex = s.project.state().mux_extras.clone();
        let label = f(&s, &mut ex)?;
        if ex != s.project.state().mux_extras {
            let head = s.set_extras(ex, &label)?;
            self.emit_head(head);
        }
        let mut v = report_json(&s);
        v["done"] = json!(label);
        Ok(v)
    }

    /// Sets or removes a cover slot.
    pub fn mux_cover_set(&self, c: &Caller, r: &MuxCoverReq) -> ApiResult<Value> {
        let landscape = match r.slot.as_str() {
            "portrait" | "cover" => false,
            "landscape" | "cover_land" => true,
            x => return Err(invalid(format!("slot: portrait or landscape, not '{x}'"))),
        };
        self.extras_change(c, |s, ex| {
            let src = match r.from.as_str() {
                "none" | "remove" => Some(CoverSrc::None),
                "default" | "auto" => None,
                "file" => Some(CoverSrc::File {
                    path: r
                        .path
                        .clone()
                        .ok_or_else(|| invalid("from file needs a path"))?,
                }),
                "base" => Some(CoverSrc::Base {
                    attachment: r
                        .attachment
                        .ok_or_else(|| invalid("from base needs an attachment id"))?,
                }),
                "frame" => {
                    let at =
                        r.at.ok_or_else(|| invalid("from frame needs at (seconds)"))?;
                    if at.is_nan() || at < 0.0 {
                        return Err(invalid("at must be 0 or more seconds"));
                    }
                    Some(CoverSrc::Frame { at })
                }
                x => {
                    return Err(invalid(format!(
                        "from: file, base, frame, none or default, not '{x}'"
                    )));
                }
            };
            let what = if landscape {
                "landscape cover"
            } else {
                "cover"
            };
            let label = match &src {
                Some(CoverSrc::None) => format!("Remove the {what}"),
                None => format!("Back to the base's own {what}"),
                Some(src) => {
                    // Read (extract / grab) it now so a bad choice fails here.
                    let (_, info, words) =
                        s.cover_file(src).map_err(|e| invalid(format!("{e:#}")))?;
                    format!(
                        "Set the {what} from {words} ({}×{})",
                        info.width, info.height
                    )
                }
            };
            if landscape {
                ex.cover_land = src;
            } else {
                ex.cover = src;
            }
            Ok(label)
        })
    }

    /// A cover slot's image as a `data:` URL (for the preview).
    pub fn mux_cover_image(&self, r: &MuxCoverImageReq) -> ApiResult<Value> {
        let s = Session::open(&self.ep_path(&r.ep)?)?;
        let ex = s.project.state().mux_extras.clone();
        let (choice, landscape) = match r.slot.as_str() {
            "portrait" | "cover" => (ex.cover, false),
            "landscape" | "cover_land" => (ex.cover_land, true),
            x => return Err(invalid(format!("slot: portrait or landscape, not '{x}'"))),
        };
        let base = match (&choice, s.project.state().base_source()) {
            (None, Some(b)) => mux::identify(&s.tools, &b.path).ok(),
            _ => None,
        };
        let src = crate::mux_extras::slot_cover(&choice, base.as_ref(), landscape)
            .0
            .ok_or_else(|| ApiError::NotFound(format!("no {} cover", r.slot)))?;
        let (p, info, words) = s.cover_file(&src)?;
        let b = std::fs::read(&p)?;
        Ok(json!({
            "slot": r.slot, "from_words": words, "mime": info.mime(),
            "width": info.width, "height": info.height, "bytes": b.len(),
            "data_url": format!("data:{};base64,{}", info.mime(), mux::image::base64(&b)),
        }))
    }

    /// Edits the chapter list.
    pub fn mux_chapters_edit(&self, c: &Caller, r: &MuxChaptersReq) -> ApiResult<Value> {
        if r.op == "export" {
            return self.mux_chapters_export(r);
        }
        self.extras_change(c, |s, ex| {
            let snap = snap_of(&r.snap)?;
            if r.op == "threshold" {
                let x = r
                    .threshold
                    .ok_or_else(|| invalid("threshold needs threshold (0.05–0.95)"))?;
                if !(0.05..=0.95).contains(&x) {
                    return Err(invalid("threshold: 0.05–0.95"));
                }
                ex.scene_threshold = Some((x * 1000.0).round() / 1000.0);
                return Ok(format!("Scene threshold {x:.2}"));
            }
            let mut list = match &ex.chapters {
                Some(l) => l.clone(),
                None => s
                    .chosen_chapters()
                    .map_err(|e| invalid(format!("{e:#}")))?
                    .iter()
                    .map(entry_of)
                    .collect(),
            };
            let pick = |n: Option<usize>, len: usize| -> ApiResult<usize> {
                let n = n.ok_or_else(|| invalid("which chapter: n (1-based)"))?;
                if n == 0 || n > len {
                    return Err(invalid(format!("no chapter {n} (there are {len})")));
                }
                Ok(n - 1)
            };
            let uk = |v: &Option<String>| {
                v.as_ref()
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
            };
            let label = match r.op.as_str() {
                "add" => {
                    let at = r.at.ok_or_else(|| invalid("add needs at (seconds)"))?;
                    if at.is_nan() || at < 0.0 {
                        return Err(invalid("at must be 0 or more seconds"));
                    }
                    let (t, note) = s.snap_chapter_time(at, snap);
                    let name = r.name.clone().unwrap_or_default().trim().to_string();
                    list.push(project::ChapterEntry {
                        start: t,
                        name,
                        lang: "eng".into(),
                        name_uk: uk(&r.name_uk),
                        note,
                    });
                    format!("Add a chapter at {}", chapters::fmt_time(t, false))
                }
                "remove" => {
                    let i = pick(r.n, list.len())?;
                    let e = list.remove(i);
                    format!("Remove chapter {} ({})", i + 1, e.name)
                }
                "set" => {
                    let i = pick(r.n, list.len())?;
                    let mut what = Vec::new();
                    if let Some(n) = &r.name {
                        list[i].name = n.trim().to_string();
                        what.push("name");
                    }
                    if r.name_uk.is_some() {
                        list[i].name_uk = uk(&r.name_uk);
                        what.push("Ukrainian name");
                    }
                    if let Some(at) = r.at {
                        if at.is_nan() || at < 0.0 {
                            return Err(invalid("at must be 0 or more seconds"));
                        }
                        let (t, note) = s.snap_chapter_time(at, snap);
                        list[i].start = t;
                        list[i].note = note;
                        what.push("time");
                    }
                    if what.is_empty() {
                        return Err(invalid("set needs name, name_uk or at"));
                    }
                    format!("Change chapter {}'s {}", i + 1, what.join(" and "))
                }
                "import" => {
                    let p = r
                        .path
                        .clone()
                        .ok_or_else(|| invalid("import needs a path"))?;
                    let text = std::fs::read_to_string(&p)
                        .map_err(|e| invalid(format!("{}: {e}", p.display())))?;
                    let l = chapters::parse_any(&text).map_err(|e| invalid(e.to_string()))?;
                    list = l.iter().map(entry_of).collect();
                    format!("Import {} chapters from {}", list.len(), file_name(&p))
                }
                "reset" => {
                    ex.chapters = None;
                    return Ok("Back to the source's chapters".into());
                }
                "snap_all" => {
                    let moved = s
                        .snap_all_to_scenes(&mut list)
                        .map_err(|e| ApiError::Failed(format!("{e:#}")))?;
                    if moved == 0 {
                        return Ok("No chapter to snap: each is on a scene start or has none within 2 s".into());
                    }
                    format!(
                        "Snap {moved} chapter{} to scene starts",
                        if moved == 1 { "" } else { "s" }
                    )
                }
                x => {
                    return Err(invalid(format!(
                        "op: add, remove, set, import, export, reset, snap_all or threshold, not '{x}'"
                    )));
                }
            };
            list.sort_by(|a, b| a.start.total_cmp(&b.start));
            ex.chapters = Some(list);
            Ok(label)
        })
    }

    fn mux_chapters_export(&self, r: &MuxChaptersReq) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let p = r
            .path
            .clone()
            .ok_or_else(|| invalid("export needs a path"))?;
        let st = s.project.state();
        if st.sources.iter().any(|x| x.path == p) {
            return Err(invalid(
                "that is one of the project's sources: choose another file",
            ));
        }
        if p.exists() && !r.overwrite {
            return Err(invalid(format!(
                "{} exists (overwrite: true replaces it)",
                p.display()
            )));
        }
        let list: Vec<chapters::Chapter> = match &st.mux_extras.chapters {
            Some(l) => l.iter().map(crate::mux_extras::chapter_of).collect(),
            None => s.chosen_chapters()?,
        };
        let xml = match r.format.as_deref() {
            Some("xml") => true,
            Some("ogm") | Some("txt") => false,
            Some(x) => return Err(invalid(format!("format: ogm or xml, not '{x}'"))),
            None => p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")),
        };
        let text = if xml {
            chapters::to_xml(&list)
        } else {
            chapters::to_ogm(&list)
        };
        std::fs::write(&p, text).map_err(|e| ApiError::Failed(format!("{}: {e}", p.display())))?;
        Ok(json!({
            "exported": p, "format": if xml { "xml" } else { "ogm" }, "chapters": list.len(),
        }))
    }

    /// Keeps, strips, edits or adds a tag; strips junk; keeps or strips a
    /// base attachment.
    pub fn mux_tags_edit(&self, c: &Caller, r: &MuxTagsReq) -> ApiResult<Value> {
        if r.op == "strip_junk" && r.preview {
            let s = Session::open(&self.path()?)?;
            let (rep, _, _) = report(&s);
            return Ok(json!({ "junk": rep.junk, "preview": true }));
        }
        self.extras_change(c, |s, ex| {
            let st = s.project.state();
            let target = || -> ApiResult<String> {
                let t = r.target.clone().unwrap_or_else(|| "global".into());
                if t != "global" && st.output_track(&t).is_none() {
                    return Err(invalid(format!(
                        "target: global or an output track, not '{t}'"
                    )));
                }
                Ok(t)
            };
            let name = || -> ApiResult<String> {
                r.name
                    .clone()
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .ok_or_else(|| invalid("which tag: name"))
            };
            let value = || -> ApiResult<String> {
                r.value
                    .clone()
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .ok_or_else(|| invalid("value must not be empty"))
            };
            let base_has = |t: &str, n: &str| -> bool {
                report(s)
                    .0
                    .tags
                    .iter()
                    .any(|l| l.target == t && l.name == n && l.base_value.is_some())
            };
            let words = |t: &str| {
                if t == "global" {
                    "global".to_string()
                } else {
                    crate::roles::track_name(st, t)
                }
            };
            let set = |ex: &mut MuxExtras, t: &str, n: &str, action: TagAction, v: Option<String>| {
                ex.tags
                    .retain(|e| !(e.target == t && e.name == n && (e.action != TagAction::Add) == (action != TagAction::Add)));
                ex.tags.push(TagEdit {
                    target: t.into(),
                    name: n.into(),
                    action,
                    value: v,
                });
            };
            Ok(match r.op.as_str() {
                "keep" => {
                    let (t, n) = (target()?, name()?);
                    if !base_has(&t, &n) {
                        return Err(invalid(format!("the base has no {} tag {n}", words(&t))));
                    }
                    set(ex, &t, &n, TagAction::Keep, None);
                    format!("Keep the {} tag {n}", words(&t))
                }
                "strip" => {
                    let (t, n) = (target()?, name()?);
                    if !base_has(&t, &n) {
                        return Err(invalid(format!("the base has no {} tag {n}", words(&t))));
                    }
                    set(ex, &t, &n, TagAction::Strip, None);
                    format!("Strip the {} tag {n}", words(&t))
                }
                "edit" | "add" => {
                    let (t, n, v) = (target()?, name()?, value()?);
                    if base_has(&t, &n) {
                        set(ex, &t, &n, TagAction::Edit, Some(v));
                        format!("Edit the {} tag {n}", words(&t))
                    } else {
                        if r.op == "edit"
                            && !ex
                                .tags
                                .iter()
                                .any(|e| e.target == t && e.name == n && e.action == TagAction::Add)
                        {
                            return Err(invalid(format!("no {} tag {n} to edit", words(&t))));
                        }
                        if !mux::tags::valid_tag_name(&n) {
                            return Err(invalid(format!(
                                "tag names are capitals, digits and _ (ENCODER_SETTINGS), not '{n}'"
                            )));
                        }
                        if mux::tags::is_statistics(&n) {
                            return Err(invalid(format!(
                                "{n} is a statistics tag: it is written after every mux"
                            )));
                        }
                        set(ex, &t, &n, TagAction::Add, Some(v));
                        format!("Add the {} tag {n}", words(&t))
                    }
                }
                "remove" => {
                    let (t, n) = (target()?, name()?);
                    let before = ex.tags.len();
                    ex.tags
                        .retain(|e| !(e.target == t && e.name == n && e.action == TagAction::Add));
                    if ex.tags.len() == before {
                        return Err(invalid(format!("no added {} tag {n}", words(&t))));
                    }
                    format!("Remove the {} tag {n}", words(&t))
                }
                "strip_junk" => {
                    let junk = report(s).0.junk;
                    let mut n = 0;
                    for j in &junk {
                        match j.kind.as_str() {
                            "tag" => {
                                set(ex, &j.target, &j.name, TagAction::Strip, None);
                                n += 1;
                            }
                            _ if !j.already => {
                                ex.keep_attachments.retain(|x| Some(*x) != j.id);
                                n += 1;
                            }
                            _ => {}
                        }
                    }
                    if n == 0 {
                        return Err(invalid("no junk tags or attachments to strip"));
                    }
                    format!("Strip junk tags and attachments ({n})")
                }
                "keep_attachment" | "strip_attachment" => {
                    let id = r.id.ok_or_else(|| invalid("which attachment: id"))?;
                    let base = st
                        .base_source()
                        .ok_or_else(|| invalid("no base source"))?;
                    let a = base
                        .attachments
                        .iter()
                        .find(|a| a.id == id)
                        .ok_or_else(|| invalid(format!("the base has no attachment {id}")))?;
                    if a.font {
                        return Err(invalid("the base's fonts are always kept"));
                    }
                    ex.keep_attachments.retain(|x| *x != id);
                    if r.op == "keep_attachment" {
                        ex.keep_attachments.push(id);
                        format!("Keep the attachment {}", a.file_name)
                    } else {
                        format!("Leave out the attachment {}", a.file_name)
                    }
                }
                x => {
                    return Err(invalid(format!(
                        "op: keep, strip, edit, add, remove, strip_junk, keep_attachment or strip_attachment, not '{x}'"
                    )));
                }
            })
        })
    }

    /// Adds or removes a font file.
    pub fn mux_fonts(&self, c: &Caller, r: &MuxFontsReq) -> ApiResult<Value> {
        self.extras_change(c, |_, ex| {
            let name = file_name(&r.path);
            Ok(match r.op.as_str() {
                "add" => {
                    let b = std::fs::read(&r.path)
                        .map_err(|e| invalid(format!("{}: {e}", r.path.display())))?;
                    if crate::fonts::font_kind(&b).is_none() {
                        return Err(invalid(format!("{name} is not a TTF, OTF or TTC font")));
                    }
                    if !ex.fonts.contains(&r.path) {
                        ex.fonts.push(r.path.clone());
                    }
                    format!("Attach the font {name}")
                }
                "remove" => {
                    let before = ex.fonts.len();
                    ex.fonts.retain(|p| *p != r.path);
                    if ex.fonts.len() == before {
                        return Err(invalid(format!("{name} is not attached")));
                    }
                    format!("Remove the font {name}")
                }
                x => return Err(invalid(format!("op: add or remove, not '{x}'"))),
            })
        })
    }
}

impl Api {
    /// The base video's frames around video second `t`: real timestamps,
    /// numbers, scene marks and thumbnails.
    pub fn video_frames(&self, r: &VideoFramesReq) -> ApiResult<Value> {
        if !r.t.is_finite() || r.t < 0.0 {
            return Err(invalid("t must be 0 or more seconds"));
        }
        let s = Session::open(&self.path()?)?;
        let failed = |e: anyhow::Error| ApiError::Failed(format!("{e:#}"));
        let (base, clock) = s
            .base_clock()
            .map_err(|e| match s.project.state().base_source() {
                None => ApiError::NotFound("no base video".into()),
                Some(_) => failed(e),
            })?;
        let before = r.before.unwrap_or(2).min(48);
        let after = r.after.unwrap_or(3).min(48);
        let span =
            ((before.max(after) as f64 + 2.0) / clock.fps.max(1.0)).max(scenes::SCENE_REACH + 0.5);
        let times = scenes::frame_times(&s.tools, &base, r.t, span, clock.time_base)
            .map_err(|e| ApiError::Failed(e.to_string()))?;
        if times.is_empty() {
            return Err(ApiError::NotFound(format!(
                "no video frame near {}",
                chapters::fmt_time(r.t, false)
            )));
        }
        let at = times
            .partition_point(|x| *x <= r.t + 0.0005)
            .saturating_sub(1);
        let thr = s.scene_threshold();
        let (map, placement) = if r.around_scene || r.thumbs {
            let m = s.scene_map(&[r.t]).map_err(failed)?;
            let p = m.place(r.t, scenes::SCENE_REACH, thr);
            (Some(m), Some(p))
        } else {
            (None, None)
        };
        let mut lo = at.saturating_sub(before);
        let mut hi = (at + after).min(times.len() - 1);
        if r.around_scene
            && let Some(st) = placement.as_ref().and_then(|p| p.start)
        {
            let i = times.partition_point(|x| *x < st - 0.0005);
            lo = lo.min(i.saturating_sub(2));
            hi = hi.max((i + 2).min(times.len() - 1));
        }
        if r.thumbs && hi - lo + 1 > 16 {
            // Keep the frame at `t` and the scene start in view.
            let keep = placement
                .as_ref()
                .and_then(|p| p.start)
                .map_or(at, |st| times.partition_point(|x| *x < st - 0.0005));
            let (a, b) = (at.min(keep), at.max(keep));
            lo = lo.max(a.saturating_sub(2)).max(b.saturating_sub(15));
            hi = (lo + 15).min(hi);
        }
        let sel = &times[lo..=hi];
        let shots = if r.thumbs {
            let dir = s
                .cache
                .scratch_dir("frames")
                .map_err(|e| ApiError::Failed(e.to_string()))?;
            let w = r.width.unwrap_or(160);
            let got = scenes::thumbs(&s.tools, &base, sel, w, &dir);
            let out = got.map(|v| {
                v.into_iter()
                    .map(|p| {
                        p.and_then(|p| std::fs::read(p).ok())
                            .map(|b| format!("data:image/jpeg;base64,{}", mux::image::base64(&b)))
                    })
                    .collect::<Vec<_>>()
            });
            let _ = std::fs::remove_dir_all(&dir);
            out.map_err(|e| ApiError::Failed(e.to_string()))?
        } else {
            vec![]
        };
        let frames: Vec<Value> = sel
            .iter()
            .enumerate()
            .map(|(k, &t)| {
                let sc = map.as_ref().and_then(|m| {
                    let i = m.frame_at(t)?;
                    ((m.frames[i].t - t).abs() < 0.0005).then_some(i)
                });
                let score = sc.and_then(|i| map.as_ref()?.frames[i].score);
                json!({
                    "t": t,
                    "n": clock.number(t),
                    "offset": (lo + k) as i64 - at as i64,
                    "time": chapters::fmt_time(t, false),
                    "score": score,
                    "scene_start": sc.is_some_and(|i| map.as_ref().is_some_and(|m| m.is_start(i, thr))),
                    "src": shots.get(k).cloned().flatten(),
                })
            })
            .collect();
        let delay = {
            let st = s.project.state();
            st.fit_ids()
                .first()
                .and_then(|f| st.fits[f].analysis.as_ref())
                .map_or(0.0, |a| a.ref_container_delay_secs)
        };
        Ok(json!({
            "t": r.t,
            "at": at - lo,
            "fps": clock.fps,
            "delay_secs": delay,
            "threshold": thr,
            "frames": frames,
            "placement": placement.as_ref().map(|p| json!({
                "on_start": p.on_start, "frames_off": p.frames_off, "start": p.start,
                "words": scenes::placement_words(p),
            })),
        }))
    }
}
