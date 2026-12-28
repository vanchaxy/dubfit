//! The Render step's Subtitles section: one row per subtitle track of the
//! release saying what the mux will write and why: the sync and its offsets
//! or sections, the cues retimed, dropped, edited and deleted, the ad
//! findings removed or kept, the checks, whether the track is copied or
//! rewritten, its format and fonts, its final title and flags, and what
//! changed since the last mux.

use std::collections::BTreeMap;
use std::path::Path;

use project::{StreamKind, Treatment};
use serde::{Deserialize, Serialize};

use crate::pipeline::Session;
use crate::roles::track_name;

/// One check line of a track with the cues it is about (Show in Check).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubCheckLine {
    /// `overlap`, `cut`, `jump`, `dropped`, `order`, `empty`, `fonts`,
    /// `stale`.
    pub kind: String,
    pub count: usize,
    pub words: String,
    /// The first cue numbers it is about (at most 50).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<usize>,
    /// `warn` or `info`.
    pub level: String,
}

/// A cue named in the section (edited or deleted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubCueLine {
    pub cue: usize,
    pub text: String,
    /// An edited cue's original text ("Was: …").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

/// An ad finding as the section lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubAdLine {
    pub kind: String,
    /// `removed`, `trimmed`, `kept`, `not an ad` (" (suggested)" while
    /// not decided) or `open` (needs a decision).
    pub state: String,
    pub cues: Vec<usize>,
    /// Its first line (masked).
    pub text: String,
}

/// One subtitle track of the release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubRenderRow {
    pub track: String,
    pub name: String,
    /// `ASS`, `SRT`, `PGS`, … (from the codec).
    pub format: String,
    pub image: bool,
    /// Kept as is from the base (pass-through).
    pub kept: bool,
    /// How it is synced, in words.
    pub sync: String,
    /// Distinct offsets of its sync (seconds, output − source).
    pub offsets_secs: Vec<f64>,
    /// Sections with their offset (timeline seconds), when there are
    /// several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<crate::subedit::SubSection>,
    pub cues: usize,
    /// Cues the sync and the hand edits moved (output ≠ source by > 1 ms).
    pub retimed: usize,
    /// Hand timing edits (labels).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hand_edits: Vec<String>,
    /// Cues inside removed audio (left out).
    pub dropped: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edited: Vec<SubCueLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<SubCueLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ads: Vec<SubAdLine>,
    /// Scanned for ads (text tracks).
    pub ads_scanned: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<SubCheckLine>,
    /// `copied` (as is), `shifted` (copied with a constant `--sync`) or
    /// `rewritten` (written by the app).
    pub write: String,
    pub write_words: String,
    /// Fonts its styles use: name → `attached` / `system` / `missing`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<crate::subedit::SubFont>,
    pub title: String,
    pub lang: String,
    pub default: bool,
    pub forced: bool,
    /// What changed since the last mux (history labels), if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_since: Option<String>,
}

/// "ASS" for `ass` / `ssa` / `S_TEXT/ASS`, "SRT", "PGS", else the codec.
pub fn format_of(codec: &str) -> String {
    let c = codec.to_lowercase();
    if c.contains("ass") || c.contains("ssa") {
        "ASS".into()
    } else if c.contains("srt") || c.contains("subrip") || c.contains("utf8") {
        "SRT".into()
    } else if c.contains("pgs") || c.contains("hdmv") || c.contains("sup") {
        "PGS".into()
    } else if c.contains("vobsub") || c.contains("dvd") {
        "VobSub".into()
    } else {
        codec.to_uppercase()
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// How a track is written, in words.
pub fn write_words(
    kept: bool,
    constant_ms: Option<i64>,
    mapped: bool,
    removed: usize,
    texts: usize,
    deleted: usize,
) -> (String, String) {
    let mut why = Vec::new();
    if mapped && constant_ms.is_none() {
        why.push("its cues move by sections or hand edits".to_string());
    }
    if removed > 0 {
        why.push(format!(
            "{} removed or trimmed as ads",
            plural(removed, "event", "events")
        ));
    }
    if texts > 0 {
        why.push(format!("{} edited", plural(texts, "cue text", "cue texts")));
    }
    if deleted > 0 {
        why.push(format!("{} deleted", plural(deleted, "cue", "cues")));
    }
    if !why.is_empty() {
        return (
            "rewritten".into(),
            format!("Rewritten by the app: {}", why.join(", ")),
        );
    }
    match constant_ms {
        Some(ms) if ms != 0 => (
            "shifted".into(),
            format!(
                "Copied, shifted {}{} ms (lossless)",
                if ms > 0 { "+" } else { "−" },
                ms.abs()
            ),
        ),
        _ if kept => ("copied".into(), "Copied as is from the base".into()),
        _ => ("copied".into(), "Copied as is (already in sync)".into()),
    }
}

impl Session {
    /// The Render step's Subtitles section: every subtitle track of the
    /// release in layout order. A track that can't be read says so in its
    /// sync words and has no cue counts.
    pub fn sub_render_rows(&self) -> Vec<SubRenderRow> {
        let st = self.project.state();
        let delay = self.sub_view_delay();
        let kinds: BTreeMap<String, (bool, String)> = self
            .release_subtitle_tracks()
            .into_iter()
            .map(|k| (k.track, (k.image, k.codec)))
            .collect();
        let muxed_at = self.last_mux_secs();
        let history = if muxed_at.is_some() {
            self.project.history().unwrap_or_default()
        } else {
            Vec::new()
        };
        let all: Vec<project::OutputTrack> = st.layout.iter().cloned().collect();
        let mut out = Vec::new();
        for t in st.layout.iter().filter(|t| t.kind == StreamKind::Subtitles) {
            let Some((image, codec)) = kinds.get(&t.track).cloned() else {
                continue;
            };
            let kept = t.treatment == Treatment::PassThrough;
            let name = track_name(st, &t.track);
            let title = t
                .title
                .clone()
                .filter(|x| !x.trim().is_empty())
                .unwrap_or_else(|| crate::layout_mux::sub_title_in(t, &all));
            let mut row = SubRenderRow {
                track: t.track.clone(),
                name,
                format: format_of(&codec),
                image,
                kept,
                sync: if kept {
                    "kept as is from the base".into()
                } else {
                    String::new()
                },
                offsets_secs: vec![],
                sections: vec![],
                cues: 0,
                retimed: 0,
                hand_edits: vec![],
                dropped: 0,
                edited: vec![],
                deleted: vec![],
                ads: vec![],
                ads_scanned: false,
                checks: vec![],
                write: String::new(),
                write_words: String::new(),
                fonts: vec![],
                title,
                lang: t.lang.clone(),
                default: t.default,
                forced: t.forced,
                changed_since: None,
            };
            self.fill_sub_row(&mut row, delay);
            if let Some(at) = muxed_at {
                let tag = t.track.as_str();
                let mut words: Vec<String> = Vec::new();
                for n in &history {
                    if n.ts <= at || !n.on_head_path || !n.summary.contains(tag) {
                        continue;
                    }
                    if let Some(l) = n.label.clone().filter(|l| !l.trim().is_empty())
                        && !words.contains(&l)
                    {
                        words.push(l);
                    }
                }
                row.changed_since = match words.len() {
                    0 => None,
                    1 | 2 => Some(words.join(", ")),
                    n => Some(format!(
                        "{}, {} and {} more",
                        words[n - 1],
                        words[n - 2],
                        n - 2
                    )),
                };
            }
            out.push(row);
        }
        out
    }

    /// When the last mux was written (seconds since the epoch, as history
    /// nodes are stamped), from its report.
    fn last_mux_secs(&self) -> Option<i64> {
        let m = self.project.meta("mux_output").ok().flatten()?;
        let p = crate::pipeline::sidecar(Path::new(&m), "mux.json");
        let t = std::fs::metadata(p).ok()?.modified().ok()?;
        Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
    }

    fn fill_sub_row(&self, row: &mut SubRenderRow, delay: f64) {
        let track = row.track.clone();
        let st = self.project.state();
        // Ads (text tracks).
        if let Some(sa) = st.sub_ads.get(&track) {
            row.ads_scanned = !sa.scan.image;
            for f in &sa.scan.findings {
                let d = sa.decisions.get(&f.key);
                let state = if d.is_none() && f.review {
                    "open".to_string()
                } else {
                    let w = match sa.action(f) {
                        "delete" => "removed",
                        "trim" => "trimmed",
                        _ if d.is_some_and(|d| d.not_ad) => "not an ad",
                        _ => "kept",
                    };
                    if d.is_none() {
                        format!("{w} (suggested)")
                    } else {
                        w.to_string()
                    }
                };
                row.ads.push(SubAdLine {
                    kind: f.kind.replace('_', " "),
                    state,
                    cues: f.cues.clone(),
                    text: f
                        .text
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(80)
                        .collect(),
                });
            }
        }
        if row.image {
            row.sync = if row.kept {
                row.sync.clone()
            } else {
                "image subtitles: synced as a whole".into()
            };
            let map = self.sub_time_map(&track).ok().flatten();
            let c = map.as_ref().and_then(|m| m.constant_shift());
            let (w, ww) = write_words(
                row.kept,
                c.map(|x| (x * 1000.0).round() as i64),
                map.is_some(),
                0,
                0,
                0,
            );
            row.write = w;
            row.write_words = ww;
            row.checks.push(SubCheckLine {
                kind: "image".into(),
                count: 0,
                words:
                    "Image subtitles: ads and text can't be checked — look through them in Check"
                        .into(),
                cues: vec![],
                level: "info".into(),
            });
            return;
        }
        let checks = match self.sub_checks(&track) {
            Ok(c) => c,
            Err(e) => {
                row.sync = format!("can't be read: {e:#}");
                return;
            }
        };
        let (rows, map) = self.sub_rows(&track).unwrap_or_default();
        row.cues = checks.cues;
        if !row.kept {
            row.sync = crate::subrender::method_words(
                &checks.method,
                checks.follows.as_deref().map(|f| track_name(st, f)),
            );
        }
        let mut offs: Vec<f64> = Vec::new();
        for r in &rows {
            if let Some(s) = r.start {
                let d = ((s - r.src_start) * 1000.0).round() / 1000.0;
                if (d).abs() > 0.001 {
                    row.retimed += 1;
                }
                if !offs.iter().any(|x| (x - d).abs() < 0.0005) && offs.len() < 12 {
                    offs.push(d);
                }
            }
        }
        row.offsets_secs = offs;
        if checks.sections.len() > 1 {
            row.sections = checks
                .sections
                .iter()
                .cloned()
                .map(|mut x| {
                    x.start -= delay;
                    x.end -= delay;
                    x
                })
                .collect();
        }
        row.hand_edits = checks.edits.iter().map(|e| e.label.clone()).collect();
        row.dropped = checks.dropped;
        row.edited = checks
            .texts
            .iter()
            .filter(|x| !x.stale)
            .map(|x| SubCueLine {
                cue: x.cue,
                text: x.text.clone(),
                was: Some(x.original.clone()),
            })
            .collect();
        row.deleted = checks
            .deleted
            .iter()
            .filter(|x| !x.stale)
            .map(|x| SubCueLine {
                cue: x.cue,
                text: x.text.clone(),
                was: None,
            })
            .collect();
        // Checks with the cues they are about.
        let of = |k: &str| -> Vec<usize> {
            rows.iter()
                .filter(|r| r.flags.iter().any(|f| f.kind == k))
                .map(|r| r.n)
                .collect()
        };
        for (k, words) in [
            ("overlap", "overlapping"),
            ("cut", "cut by removed audio"),
            ("jump", "across a jump between sections"),
            ("order", "out of order"),
        ] {
            let ns = of(k);
            if !ns.is_empty() {
                row.checks.push(SubCheckLine {
                    kind: k.into(),
                    count: ns.len(),
                    words: format!("{} {words}", plural(ns.len(), "cue", "cues")),
                    cues: ns.into_iter().take(50).collect(),
                    level: "warn".into(),
                });
            }
        }
        if checks.dropped > 0 {
            let ns = of("dropped");
            row.checks.push(SubCheckLine {
                kind: "dropped".into(),
                count: checks.dropped,
                words: format!(
                    "{} inside removed audio: left out",
                    plural(checks.dropped, "cue", "cues")
                ),
                cues: ns.into_iter().take(50).collect(),
                level: "info".into(),
            });
        }
        if let Ok((_, _, ev, _)) = self.sub_events(&track) {
            let empty: Vec<usize> = ev
                .iter()
                .filter(|e| e.text.trim().is_empty() && !e.raw.contains("\\p"))
                .map(|e| e.n)
                .collect();
            if !empty.is_empty() {
                row.checks.push(SubCheckLine {
                    kind: "empty".into(),
                    count: empty.len(),
                    words: format!("{} with no text", plural(empty.len(), "cue", "cues")),
                    cues: empty.into_iter().take(50).collect(),
                    level: "warn".into(),
                });
            }
        }
        let missing: Vec<&str> = checks
            .fonts
            .iter()
            .filter(|f| f.status == "missing")
            .map(|f| f.name.as_str())
            .collect();
        if !missing.is_empty() {
            row.checks.push(SubCheckLine {
                kind: "fonts".into(),
                count: missing.len(),
                words: format!(
                    "{} not attached: {}",
                    plural(missing.len(), "font", "fonts"),
                    missing.join(", ")
                ),
                cues: vec![],
                level: "warn".into(),
            });
        }
        let stale = checks.texts.iter().filter(|x| x.stale).count()
            + checks.deleted.iter().filter(|x| x.stale).count();
        if stale > 0 {
            row.checks.push(SubCheckLine {
                kind: "stale".into(),
                count: stale,
                words: format!(
                    "{} made on another file: not applied",
                    plural(stale, "hand change", "hand changes")
                ),
                cues: vec![],
                level: "warn".into(),
            });
        }
        row.fonts = checks.fonts;
        // How it is written (as the mux decides, layout_mux).
        let removal = self.sub_rewrite(&track).unwrap_or_default();
        let synced = st
            .output_track(&track)
            .is_some_and(|t| t.treatment == Treatment::SubSync);
        let map = if synced { map } else { None };
        let constant = map.as_ref().and_then(|m| m.constant_shift());
        let removed_ads =
            removal.drop.len() + removal.trim.len() - row.deleted.len().min(removal.drop.len());
        let (w, ww) = write_words(
            row.kept,
            constant.map(|c| (c * 1000.0).round() as i64),
            map.is_some(),
            removed_ads,
            removal.text.len(),
            row.deleted.len(),
        );
        row.write = w;
        row.write_words = ww;
    }
}

/// The sync method in words for the section.
pub fn method_words(method: &str, follows: Option<String>) -> String {
    match (method, follows) {
        (_, Some(f)) if method == "follow" || method == "auto" => format!("follows {f}"),
        ("follow_speech", Some(f)) => format!("aligned to {f}'s speech, then follows it"),
        ("base_subs", _) => "aligned to the base's subtitles".into(),
        ("speech", _) => "aligned to the base's speech".into(),
        ("manual", _) => "manual offset".into(),
        ("pass_through", _) => "kept as is".into(),
        (m, _) => format!("synced ({m})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_write_words() {
        assert_eq!(format_of("S_TEXT/ASS"), "ASS");
        assert_eq!(format_of("subrip"), "SRT");
        assert_eq!(format_of("hdmv_pgs_subtitle"), "PGS");
        assert_eq!(
            write_words(true, None, false, 0, 0, 0),
            ("copied".into(), "Copied as is from the base".into())
        );
        assert_eq!(
            write_words(false, Some(-1000), true, 0, 0, 0),
            (
                "shifted".into(),
                "Copied, shifted −1000 ms (lossless)".into()
            )
        );
        assert_eq!(
            write_words(false, None, true, 2, 1, 3).1,
            "Rewritten by the app: its cues move by sections or hand edits, 2 events removed or trimmed as ads, 1 cue text edited, 3 cues deleted"
        );
        assert_eq!(
            write_words(true, None, false, 0, 0, 1).1,
            "Rewritten by the app: 1 cue deleted"
        );
        assert_eq!(
            method_words("follow", Some("Ukrainian DUB (StudioA)".into())),
            "follows Ukrainian DUB (StudioA)"
        );
        assert_eq!(
            method_words("base_subs", None),
            "aligned to the base's subtitles"
        );
    }
}
