//! Cue timings (for subtitle sync) and the fonts an ASS
//! script uses (for the font auto-include). Text is never touched.

use std::collections::BTreeSet;
use std::path::Path;

use crate::SubFormat;
use crate::error::SubsError;

/// One cue (seconds, container time of the subtitle file).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
}

/// Cues of an SRT file.
pub fn srt_cues(text: &str) -> Vec<Cue> {
    srt_text_cues(text).into_iter().map(Cue::from).collect()
}

/// `Dialogue:` events of an ASS/SSA script (comments are not shown, so
/// they carry no timing information).
pub fn ass_cues(text: &str) -> Vec<Cue> {
    ass_text_cues(text).into_iter().map(Cue::from).collect()
}

impl From<TextCue> for Cue {
    fn from(c: TextCue) -> Self {
        Cue {
            start: c.start,
            end: c.end,
        }
    }
}

/// Display intervals of a PGS stream: from a composition with objects to
/// the next composition (a clear, or the next caption).
pub fn pgs_cues(bytes: &[u8]) -> Result<Vec<Cue>, SubsError> {
    let segs = crate::pgs::parse(bytes)?;
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    for s in &segs {
        let Some(n) = s.pcs_objects() else { continue };
        let t = s.pts as f64 / 90_000.0;
        if let Some(a) = open.take()
            && t > a
        {
            out.push(Cue { start: a, end: t });
        }
        if n > 0 {
            open = Some(t);
        }
    }
    if let Some(a) = open {
        out.push(Cue {
            start: a,
            end: a + 2.0,
        });
    }
    Ok(out)
}

/// Cues of a subtitle file of any supported format, sorted by start.
pub fn file_cues(path: &Path) -> Result<(SubFormat, Vec<Cue>), SubsError> {
    let (f, v) = file_text_cues(path)?;
    Ok((f, v.into_iter().map(Cue::from).collect()))
}

/// One cue with the text a viewer sees (display only: override tags
/// removed, ASS line breaks as `\n`). Image (PGS) cues have empty text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextCue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Tags and drawings in its raw text (kept by a text edit).
    pub tags: usize,
}

pub use crate::events::ass_display_text;

/// SRT cues with their text (tags like `<i>` removed).
pub fn srt_text_cues(text: &str) -> Vec<TextCue> {
    crate::events::parse_events(text, SubFormat::Srt)
        .1
        .into_iter()
        .map(|e| TextCue::of(e, SubFormat::Srt))
        .collect()
}

/// `Dialogue:` events of an ASS/SSA script with their display text
/// (vector drawings have none).
pub fn ass_text_cues(text: &str) -> Vec<TextCue> {
    crate::events::parse_events(text, SubFormat::Ass)
        .1
        .into_iter()
        .map(TextCue::from)
        .collect()
}

impl From<crate::events::SubEvent> for TextCue {
    fn from(e: crate::events::SubEvent) -> Self {
        TextCue::of(e, SubFormat::Ass)
    }
}

impl TextCue {
    /// The cue of an event of a file in `fmt`.
    pub fn of(e: crate::events::SubEvent, fmt: SubFormat) -> Self {
        TextCue {
            start: e.start,
            end: e.end,
            tags: crate::retext::tag_count(&e.raw, fmt),
            text: e.text,
        }
    }
}

/// Cues of a subtitle file with their text, in the same order (and the
/// same count) as [`file_cues`].
pub fn file_text_cues(path: &Path) -> Result<(SubFormat, Vec<TextCue>), SubsError> {
    let bytes = std::fs::read(path).map_err(|e| SubsError::Io(path.to_owned(), e))?;
    let fmt = SubFormat::detect(&bytes, path)
        .ok_or_else(|| SubsError::Format(format!("{}: unknown subtitle format", path.display())))?;
    let mut v = match fmt {
        SubFormat::Pgs => pgs_cues(&bytes)?
            .into_iter()
            .map(|c| TextCue {
                start: c.start,
                end: c.end,
                text: String::new(),
                tags: 0,
            })
            .collect(),
        SubFormat::Srt => srt_text_cues(&String::from_utf8_lossy(&bytes)),
        SubFormat::Ass => ass_text_cues(&String::from_utf8_lossy(&bytes)),
    };
    v.retain(|c| c.end > c.start);
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok((fmt, v))
}

/// Font family names an ASS script uses: the `Fontname` of every style in
/// `[V4+ Styles]` / `[V4 Styles]`, plus inline `\fn<name>` overrides in
/// dialogue lines. Names are returned as written (an `@` vertical prefix
/// is stripped).
pub fn ass_fonts(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut section = String::new();
    let mut font_col: Option<usize> = None;
    let mut text_col: Option<(usize, usize)> = None;
    let clean = |n: &str| n.trim().trim_start_matches('@').trim().to_string();
    for l in text.lines() {
        let t = l.trim_start_matches('\u{feff}').trim();
        if t.starts_with('[') {
            section = t.to_ascii_lowercase();
            continue;
        }
        let styles = section.contains("styles");
        let events = section == "[events]";
        if let Some(f) = t.strip_prefix("Format:") {
            let names: Vec<String> = f.split(',').map(|x| x.trim().to_lowercase()).collect();
            if styles {
                font_col = names.iter().position(|n| n == "fontname");
            } else if events {
                text_col = names
                    .iter()
                    .position(|n| n == "text")
                    .map(|i| (i, names.len()));
            }
            continue;
        }
        if styles && let (Some(body), Some(fc)) = (t.strip_prefix("Style:"), font_col) {
            if let Some(n) = body.split(',').nth(fc) {
                let n = clean(n);
                if !n.is_empty() {
                    out.insert(n);
                }
            }
            continue;
        }
        if events
            && let (Some(body), Some((tc, nc))) = (
                t.strip_prefix("Dialogue:")
                    .or_else(|| t.strip_prefix("Comment:")),
                text_col,
            )
            && let Some(txt) = body.splitn(nc, ',').nth(tc)
        {
            let mut rest = txt;
            while let Some(i) = rest.find("\\fn") {
                let after = &rest[i + 3..];
                let end = after.find(['\\', '}']).unwrap_or(after.len());
                let n = clean(&after[..end]);
                if !n.is_empty() {
                    out.insert(n);
                }
                rest = &after[end..];
            }
        }
    }
    out
}

/// How many dialogue lines use each font: a line counts for its style's font
/// and for every `\fn` override in its text, once per font (names as the
/// styles / overrides write them; matched without case). `Comment:` lines are
/// not counted. Fonts only named by a style no line uses are listed with 0.
pub fn ass_font_cues(text: &str) -> Vec<(String, usize)> {
    let mut section = String::new();
    let mut style_cols: Option<(usize, usize)> = None;
    let mut ev_cols: Option<(usize, usize, usize)> = None;
    let mut styles: Vec<(String, String)> = Vec::new();
    let mut counts: Vec<(String, usize)> = Vec::new();
    let clean = |n: &str| n.trim().trim_start_matches('@').trim().to_string();
    fn bump(counts: &mut Vec<(String, usize)>, name: &str, by: usize) {
        match counts
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some(c) => c.1 += by,
            None => counts.push((name.to_string(), by)),
        }
    }
    for l in text.lines() {
        let t = l.trim_start_matches('\u{feff}').trim();
        if t.starts_with('[') {
            section = t.to_ascii_lowercase();
            continue;
        }
        let in_styles = section.contains("styles");
        let events = section == "[events]";
        if let Some(f) = t.strip_prefix("Format:") {
            let names: Vec<String> = f.split(',').map(|x| x.trim().to_lowercase()).collect();
            let pos = |w: &str| names.iter().position(|n| n == w);
            if in_styles {
                style_cols = pos("name").zip(pos("fontname"));
            } else if events {
                ev_cols = match (pos("style"), pos("text")) {
                    (Some(s), Some(x)) => Some((s, x, names.len())),
                    _ => None,
                };
            }
            continue;
        }
        if in_styles && let (Some(body), Some((nc, fc))) = (t.strip_prefix("Style:"), style_cols) {
            let cols: Vec<&str> = body.split(',').collect();
            if let (Some(n), Some(f)) = (cols.get(nc), cols.get(fc)) {
                let f = clean(f);
                if !f.is_empty() {
                    styles.push((n.trim().to_string(), f.clone()));
                    bump(&mut counts, &f, 0);
                }
            }
            continue;
        }
        if events && let (Some(body), Some((sc, tc, nc))) = (t.strip_prefix("Dialogue:"), ev_cols) {
            let cols: Vec<&str> = body.splitn(nc, ',').collect();
            let mut used: Vec<String> = Vec::new();
            if let Some(st) = cols.get(sc).map(|x| x.trim().trim_start_matches('*'))
                && let Some((_, f)) = styles.iter().find(|(n, _)| n.eq_ignore_ascii_case(st))
            {
                used.push(f.clone());
            }
            let mut rest = cols.get(tc).copied().unwrap_or("");
            while let Some(i) = rest.find("\\fn") {
                let after = &rest[i + 3..];
                let end = after.find(['\\', '}']).unwrap_or(after.len());
                let n = clean(&after[..end]);
                if !n.is_empty() && !used.iter().any(|u| u.eq_ignore_ascii_case(&n)) {
                    used.push(n);
                }
                rest = &after[end..];
            }
            for u in used {
                bump(&mut counts, &u, 1);
            }
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASS: &str = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\nStyle: Sign,@Comic Sans MS,30\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.50,0:00:03.00,Default,,0,0,0,,Hello, world\nComment: 0,0:00:04.00,0:00:05.00,Default,,0,0,0,,{\\fnHidden}note\nDialogue: 0,0:00:06.00,0:00:07.25,Sign,,0,0,0,,{\\fnTimes New Roman\\b1}Sign\n";

    #[test]
    fn font_use_per_cue() {
        let c = ass_font_cues(ASS);
        // Default (Arial) once; Sign (Comic Sans MS) once with a \fn
        // Times New Roman; the commented \fnHidden is not counted.
        assert_eq!(
            c,
            [
                ("Arial".to_string(), 1),
                ("Comic Sans MS".to_string(), 1),
                ("Times New Roman".to_string(), 1)
            ]
        );
    }

    #[test]
    fn ass_cues_and_fonts() {
        let c = ass_cues(ASS);
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0],
            Cue {
                start: 1.5,
                end: 3.0
            }
        );
        assert_eq!(
            c[1],
            Cue {
                start: 6.0,
                end: 7.25
            }
        );
        let f: Vec<String> = ass_fonts(ASS).into_iter().collect();
        assert_eq!(f, ["Arial", "Comic Sans MS", "Hidden", "Times New Roman"]);
    }

    #[test]
    fn srt() {
        let c = srt_cues(
            "1\r\n00:00:01,000 --> 00:00:02,500\r\nHi\r\n\r\n2\r\n00:01:00,000 --> 00:01:01,000 X1:0\r\nYo\r\n",
        );
        assert_eq!(
            c,
            [
                Cue {
                    start: 1.0,
                    end: 2.5
                },
                Cue {
                    start: 60.0,
                    end: 61.0
                }
            ]
        );
    }

    #[test]
    fn text_cues_keep_display_text() {
        let a = ass_text_cues(ASS);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].text, "Hello, world");
        assert_eq!(a[1].text, "Sign");
        assert_eq!(ass_display_text("{\\an8}Top\\Nline\\hx"), "Top\nline x");
        let s = srt_text_cues(
            "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hi</i>\r\nthere\r\n\r\n2\r\n00:01:00,000 --> 00:01:01,000\r\nYo\r\n",
        );
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text, "Hi\nthere");
        assert_eq!(s[1].text, "Yo");
        assert_eq!((s[1].start, s[1].end), (60.0, 61.0));
    }
}
