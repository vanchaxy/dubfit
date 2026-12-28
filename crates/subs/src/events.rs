//! Subtitle events with everything ad detection looks at: style, layer,
//! position, alignment, colour, ASS vector drawings (`\p`), the raw text
//! and the display text; and the one edit ad removal makes to a file:
//! dropping whole events or parts ("segments") of their text. Times are
//! never touched here.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::SubFormat;
use crate::text::{parse_ass_time, parse_srt_time};

/// A style of an ASS script (what positioning and colour need).
#[derive(Debug, Clone, PartialEq)]
pub struct StyleInfo {
    pub name: String,
    /// Numpad alignment 1–9.
    pub alignment: u8,
    /// Primary colour as `0xBBGGRR`.
    pub primary: u32,
}

/// Script-wide facts.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptInfo {
    pub play_res_x: f64,
    pub play_res_y: f64,
    pub styles: Vec<StyleInfo>,
}

impl Default for ScriptInfo {
    fn default() -> Self {
        Self {
            play_res_x: 384.0,
            play_res_y: 288.0,
            styles: vec![],
        }
    }
}

/// One timed event (ASS `Dialogue:` line or SRT cue).
#[derive(Debug, Clone, PartialEq)]
pub struct SubEvent {
    /// 0-based among the file's timed events, in file order (what
    /// [`Removal`] refers to).
    pub ordinal: usize,
    /// Its cue number (1-based, sorted by start; `0` for an
    /// event of zero length, which is not a cue).
    pub n: usize,
    pub start: f64,
    pub end: f64,
    pub layer: i32,
    pub style: String,
    /// The raw text field (ASS) or the cue's lines joined with `\n` (SRT).
    pub raw: String,
    /// What a viewer reads (override tags and drawings removed).
    pub text: String,
    /// `\pos(x, y)`.
    pub pos: Option<(f64, f64)>,
    /// `\an` override, else the style's alignment (2 for SRT).
    pub align: u8,
    /// Vector drawing commands while `\p` > 0, in script pixels (already
    /// divided by the `\p` scale).
    pub drawing: Option<String>,
    /// `\1c` / `\c` override or the style's primary colour (`0xBBGGRR`).
    pub colour: u32,
}

impl SubEvent {
    /// Seconds on screen.
    pub fn secs(&self) -> f64 {
        self.end - self.start
    }
}

fn ass_colour(s: &str) -> Option<u32> {
    let h = s
        .trim()
        .trim_start_matches('&')
        .trim_start_matches(['H', 'h'])
        .trim_end_matches('&');
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(v & 0x00ff_ffff)
}

/// The override tags of one `{…}` block that matter here.
#[derive(Default)]
struct Tags {
    p: Option<u32>,
    pos: Option<(f64, f64)>,
    an: Option<u8>,
    colour: Option<u32>,
}

fn block_tags(b: &str) -> Tags {
    let mut t = Tags::default();
    for part in b.split('\\').skip(1) {
        let part = part.trim();
        if let Some(v) = part.strip_prefix("pos(") {
            let v = v.trim_end_matches(')');
            let mut it = v.split(',').map(|x| x.trim().parse::<f64>());
            if let (Some(Ok(x)), Some(Ok(y))) = (it.next(), it.next()) {
                t.pos = Some((x, y));
            }
        } else if let Some(v) = part.strip_prefix("an") {
            if let Ok(a) = v.trim().parse::<u8>()
                && (1..=9).contains(&a)
            {
                t.an = Some(a);
            }
        } else if let Some(v) = part.strip_prefix("1c").or_else(|| part.strip_prefix('c')) {
            if v.starts_with('&') {
                t.colour = ass_colour(v);
            }
        } else if let Some(v) = part.strip_prefix('p')
            && let Ok(n) = v.trim().parse::<u32>()
        {
            t.p = Some(n);
        }
    }
    t
}

/// Display text, drawing and the overrides of an ASS `Text` field.
struct Parsed {
    text: String,
    drawing: Option<String>,
    pos: Option<(f64, f64)>,
    an: Option<u8>,
    colour: Option<u32>,
}

fn parse_text(t: &str) -> Parsed {
    let mut out = String::new();
    let mut draw = String::new();
    let mut p = 0u32;
    let mut scale = 1.0;
    let mut pos = None;
    let mut an = None;
    let mut colour = None;
    let mut rest = t;
    while !rest.is_empty() {
        if let Some(b) = rest.strip_prefix('{') {
            let end = b.find('}').unwrap_or(b.len());
            let tags = block_tags(&b[..end]);
            if let Some(n) = tags.p {
                p = n;
                if n > 0 {
                    scale = 2f64.powi(n as i32 - 1);
                }
            }
            pos = tags.pos.or(pos);
            an = tags.an.or(an);
            colour = tags.colour.or(colour);
            rest = b.get(end + 1..).unwrap_or("");
            continue;
        }
        let end = rest.find('{').unwrap_or(rest.len());
        let seg = &rest[..end];
        if p > 0 {
            for tok in seg.split_whitespace() {
                match tok.parse::<f64>() {
                    Ok(v) => draw.push_str(&format!("{} ", v / scale)),
                    Err(_) => {
                        draw.push_str(tok);
                        draw.push(' ');
                    }
                }
            }
        } else {
            out.push_str(seg);
        }
        rest = &rest[end..];
    }
    let text = out
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .trim()
        .to_string();
    Parsed {
        text,
        drawing: (!draw.trim().is_empty()).then(|| draw.trim().to_string()),
        pos,
        an,
        colour,
    }
}

/// Display text of an ASS `Text` field: `{…}` blocks and vector drawings
/// removed, `\N` / `\n` as line breaks, `\h` as a space.
pub fn ass_display_text(t: &str) -> String {
    parse_text(t).text
}

fn ass_events(text: &str) -> (ScriptInfo, Vec<SubEvent>) {
    let mut info = ScriptInfo::default();
    let mut res = (None, None);
    let mut section = String::new();
    let mut style_cols: Option<Vec<String>> = None;
    let mut cols: Option<Vec<String>> = None;
    let mut out = Vec::new();
    for l in text.lines() {
        let t = l.trim_start_matches('\u{feff}').trim();
        if t.starts_with('[') {
            section = t.to_ascii_lowercase();
            continue;
        }
        if section == "[script info]" {
            if let Some(v) = t.strip_prefix("PlayResX:") {
                res.0 = v.trim().parse::<f64>().ok();
            } else if let Some(v) = t.strip_prefix("PlayResY:") {
                res.1 = v.trim().parse::<f64>().ok();
            }
            continue;
        }
        let names =
            |f: &str| -> Vec<String> { f.split(',').map(|x| x.trim().to_lowercase()).collect() };
        if section.contains("styles") {
            if let Some(f) = t.strip_prefix("Format:") {
                style_cols = Some(names(f));
            } else if let (Some(b), Some(c)) = (t.strip_prefix("Style:"), &style_cols) {
                let v: Vec<&str> = b.splitn(c.len(), ',').collect();
                let get = |n: &str| c.iter().position(|x| x == n).and_then(|i| v.get(i));
                info.styles.push(StyleInfo {
                    name: get("name")
                        .map(|x| x.trim().to_string())
                        .unwrap_or_default(),
                    alignment: get("alignment")
                        .and_then(|x| x.trim().parse().ok())
                        .unwrap_or(2),
                    primary: get("primarycolour")
                        .and_then(|x| ass_colour(x))
                        .unwrap_or(0xff_ffff),
                });
            }
            continue;
        }
        if section != "[events]" {
            continue;
        }
        if let Some(f) = t.strip_prefix("Format:") {
            cols = Some(names(f));
            continue;
        }
        let (Some(body), Some(c)) = (t.strip_prefix("Dialogue:"), &cols) else {
            continue;
        };
        let pos = |n: &str| c.iter().position(|x| x == n);
        let (Some(si), Some(ei)) = (pos("start"), pos("end")) else {
            continue;
        };
        let f: Vec<&str> = body.splitn(c.len(), ',').collect();
        let (Some(a), Some(b)) = (
            f.get(si).and_then(|x| parse_ass_time(x)),
            f.get(ei).and_then(|x| parse_ass_time(x)),
        ) else {
            continue;
        };
        let raw = pos("text")
            .and_then(|i| f.get(i))
            .map(|x| x.to_string())
            .unwrap_or_default();
        let style = pos("style")
            .and_then(|i| f.get(i))
            .map(|x| x.trim().trim_start_matches('*').to_string())
            .unwrap_or_default();
        let st = info
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&style));
        let p = parse_text(&raw);
        out.push(SubEvent {
            ordinal: out.len(),
            n: 0,
            start: a,
            end: b,
            layer: pos("layer")
                .and_then(|i| f.get(i))
                .and_then(|x| x.trim().parse().ok())
                .unwrap_or(0),
            style,
            text: p.text,
            pos: p.pos,
            align: p.an.or(st.map(|s| s.alignment)).unwrap_or(2),
            drawing: p.drawing,
            colour: p.colour.or(st.map(|s| s.primary)).unwrap_or(0xff_ffff),
            raw,
        });
    }
    match res {
        (Some(x), Some(y)) => (info.play_res_x, info.play_res_y) = (x, y),
        // One given: the other from 4:3 (as renderers do).
        (Some(x), None) => (info.play_res_x, info.play_res_y) = (x, x * 3.0 / 4.0),
        (None, Some(y)) => (info.play_res_x, info.play_res_y) = (y * 4.0 / 3.0, y),
        _ => {}
    }
    (info, out)
}

fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// SRT text with tags (`<i>`, `{\an8}`) removed.
pub fn srt_display_text(raw: &str) -> String {
    raw.lines()
        .map(|l| ass_display_text(&strip_html(l.trim())))
        .collect::<Vec<_>>()
        .join("\n")
}

fn srt_events(text: &str) -> Vec<SubEvent> {
    let mut out: Vec<SubEvent> = Vec::new();
    let mut open = false;
    for l in text.lines() {
        let l = l.trim_start_matches('\u{feff}');
        let timing = l.split_once("-->").and_then(|(a, b)| {
            let b = b.split_whitespace().next()?;
            Some((parse_srt_time(a)?, parse_srt_time(b)?))
        });
        if let Some((start, end)) = timing {
            out.push(SubEvent {
                ordinal: out.len(),
                n: 0,
                start,
                end,
                layer: 0,
                style: String::new(),
                raw: String::new(),
                text: String::new(),
                pos: None,
                align: 2,
                drawing: None,
                colour: 0xff_ffff,
            });
            open = true;
            continue;
        }
        if l.trim().is_empty() {
            open = false;
            continue;
        }
        if open && let Some(c) = out.last_mut() {
            if !c.raw.is_empty() {
                c.raw.push('\n');
            }
            c.raw.push_str(l.trim());
        }
    }
    for e in &mut out {
        e.text = srt_display_text(&e.raw);
        let first = e.raw.split('}').next().unwrap_or("");
        if e.raw.starts_with('{')
            && let Some(a) = block_tags(first.trim_start_matches('{')).an
        {
            e.align = a;
        }
    }
    out
}

/// Every timed event of a text subtitle file, in file order, with its cue
/// number. PGS has no events here (image subtitles are not read).
pub fn parse_events(text: &str, fmt: SubFormat) -> (ScriptInfo, Vec<SubEvent>) {
    let (info, mut v) = match fmt {
        SubFormat::Ass => ass_events(text),
        SubFormat::Srt => (ScriptInfo::default(), srt_events(text)),
        SubFormat::Pgs => return (ScriptInfo::default(), vec![]),
    };
    let mut idx: Vec<usize> = (0..v.len()).filter(|&i| v[i].end > v[i].start).collect();
    idx.sort_by(|&a, &b| v[a].start.total_cmp(&v[b].start));
    for (k, i) in idx.into_iter().enumerate() {
        v[i].n = k + 1;
    }
    (info, v)
}

// ------------------------------------------------------------- segments

/// Separators between the parts of one line ("Переклад: X · Підтримати: …").
const SEPARATORS: [&str; 5] = [" · ", " | ", " • ", " — ", " – "];

/// The parts of an event's raw text: split at line breaks (`\N`, `\n`, a
/// real newline) and at the [`SEPARATORS`], never inside `{…}`. Each part
/// is `(raw range, display text)`.
pub fn segments(raw: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut cuts: Vec<(usize, usize)> = Vec::new(); // separator ranges
    let mut depth = 0usize;
    let mut i = 0;
    while let Some(c) = raw[i..].chars().next() {
        let rest = &raw[i..];
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => {
                if rest.starts_with("\\N") || rest.starts_with("\\n") {
                    cuts.push((i, i + 2));
                    i += 2;
                    continue;
                }
                if c == '\n' {
                    cuts.push((i, i + 1));
                } else if let Some(s) = SEPARATORS.iter().find(|s| rest.starts_with(**s)) {
                    cuts.push((i, i + s.len()));
                    i += s.len();
                    continue;
                }
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    let mut out = Vec::new();
    let mut a = 0;
    for (s, e) in cuts.into_iter().chain([(raw.len(), raw.len())]) {
        let r = a..s;
        out.push((r.clone(), srt_display_text(&raw[r])));
        a = e;
    }
    out
}

/// `raw` without the segments `drop` (indices into [`segments`]): each
/// dropped part goes with the separator before it (the one after it for
/// the first part). `None` when nothing readable is left.
pub fn trim_segments(raw: &str, drop: &[usize]) -> Option<String> {
    let segs = segments(raw);
    let keep: Vec<usize> = (0..segs.len()).filter(|i| !drop.contains(i)).collect();
    if keep.iter().all(|&i| segs[i].1.trim().is_empty()) {
        return None;
    }
    // Leading override tags of the first part (positioning, style) stay.
    let first = &raw[segs[0].0.clone()];
    let lead_end = if first.starts_with('{') {
        let mut e = 0;
        let mut rest = first;
        while let Some(b) = rest.strip_prefix('{') {
            let k = b.find('}').map_or(b.len(), |k| k + 1);
            e += 1 + k;
            rest = &first[e.min(first.len())..];
        }
        e.min(first.len())
    } else {
        0
    };
    let mut out = String::new();
    if drop.contains(&0) {
        out.push_str(&first[..lead_end]);
    }
    for (k, &i) in keep.iter().enumerate() {
        if k > 0 {
            // The separator that followed the previous kept part's
            // original neighbour: the one right before this part.
            let sep_start = segs[i - 1].0.end;
            out.push_str(&raw[sep_start..segs[i].0.start]);
        }
        out.push_str(&raw[segs[i].0.clone()]);
    }
    Some(out)
}

// ------------------------------------------------------------- removal

/// What the app writes into one subtitle file besides times: whole
/// events dropped and parts of events' text removed by ad removal (event
/// ordinal → segment indices), and texts edited by hand (event
/// ordinal → the new raw text, written instead of the event's own; a
/// trim of the same event is not applied).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Removal {
    #[serde(default)]
    pub drop: BTreeSet<usize>,
    #[serde(default)]
    pub trim: BTreeMap<usize, Vec<usize>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub text: BTreeMap<usize, String>,
}

impl Removal {
    pub fn is_empty(&self) -> bool {
        self.drop.is_empty() && self.trim.is_empty() && self.text.is_empty()
    }
}

/// Applies `r` to a text subtitle file. Returns the new text and the
/// number of events removed (dropped, or trimmed to nothing). Everything
/// else is kept byte for byte; SRT cues are renumbered.
pub fn apply_removal(text: &str, fmt: SubFormat, r: &Removal) -> (String, usize) {
    match fmt {
        SubFormat::Ass => remove_ass(text, r),
        SubFormat::Srt => remove_srt(text, r),
        SubFormat::Pgs => (text.to_string(), 0),
    }
}

fn remove_ass(text: &str, r: &Removal) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut in_events = false;
    let mut cols: Option<(usize, usize, usize, Option<usize>)> = None;
    let mut ord = 0usize;
    let mut removed = 0;
    for l in text.split_inclusive('\n') {
        let body = l.trim_end_matches(['\r', '\n']);
        let t = body.trim_start_matches('\u{feff}').trim();
        if t.starts_with('[') {
            in_events = t.eq_ignore_ascii_case("[events]");
            out.push_str(l);
            continue;
        }
        if in_events && let Some(f) = t.strip_prefix("Format:") {
            let names: Vec<String> = f.split(',').map(|x| x.trim().to_lowercase()).collect();
            let p = |n: &str| names.iter().position(|x| x == n);
            cols = p("start")
                .zip(p("end"))
                .map(|(s, e)| (s, e, names.len(), p("text")));
            out.push_str(l);
            continue;
        }
        let (true, Some((si, ei, nc, tx))) = (in_events, cols) else {
            out.push_str(l);
            continue;
        };
        let Some(b) = t.strip_prefix("Dialogue:") else {
            out.push_str(l);
            continue;
        };
        let f: Vec<&str> = b.splitn(nc, ',').collect();
        let timed = f.get(si).and_then(|x| parse_ass_time(x)).is_some()
            && f.get(ei).and_then(|x| parse_ass_time(x)).is_some();
        if !timed {
            out.push_str(l);
            continue;
        }
        let o = ord;
        ord += 1;
        if r.drop.contains(&o) {
            removed += 1;
            continue;
        }
        let Some(raw) = tx.and_then(|ti| f.get(ti)) else {
            out.push_str(l);
            continue;
        };
        if let Some(new) = r.text.get(&o) {
            // The text field is the last one: everything before it stays.
            let cut = body.len() - raw.len();
            out.push_str(&body[..cut]);
            out.push_str(new);
            out.push_str(&l[body.len()..]);
            continue;
        }
        let Some(segs) = r.trim.get(&o) else {
            out.push_str(l);
            continue;
        };
        match trim_segments(raw, segs) {
            None => removed += 1,
            Some(new) => {
                // The text field is the last one: everything before it
                // stays as written.
                let cut = body.len() - raw.len();
                out.push_str(&body[..cut]);
                out.push_str(&new);
                out.push_str(&l[body.len()..]);
            }
        }
    }
    (out, removed)
}

fn remove_srt(text: &str, r: &Removal) -> (String, usize) {
    let ls: Vec<&str> = text.split_inclusive('\n').collect();
    let nl = ls
        .first()
        .map(|l| if l.ends_with("\r\n") { "\r\n" } else { "\n" })
        .unwrap_or("\n");
    let mut blocks: Vec<Vec<&str>> = vec![];
    let mut cur: Vec<&str> = vec![];
    for l in ls {
        if l.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(l);
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    let mut out = String::new();
    if text.starts_with('\u{feff}') {
        out.push('\u{feff}');
    }
    let (mut ord, mut n, mut removed) = (0usize, 0usize, 0usize);
    for b in blocks {
        let ti = b.iter().position(|l| {
            l.split_once("-->").is_some_and(|(a, x)| {
                parse_srt_time(a.trim_start_matches('\u{feff}')).is_some()
                    && x.split_whitespace()
                        .next()
                        .and_then(parse_srt_time)
                        .is_some()
            })
        });
        let Some(ti) = ti else { continue };
        let o = ord;
        ord += 1;
        if r.drop.contains(&o) {
            removed += 1;
            continue;
        }
        let lines: Vec<String> = b[ti + 1..]
            .iter()
            .map(|l| l.trim_end_matches(['\r', '\n']).trim().to_string())
            .collect();
        let lines = match (r.text.get(&o), r.trim.get(&o)) {
            (Some(t), _) => t.split('\n').map(str::to_string).collect(),
            (None, Some(segs)) => match trim_segments(&lines.join("\n"), segs) {
                None => {
                    removed += 1;
                    continue;
                }
                Some(t) => t.split('\n').map(str::to_string).collect(),
            },
            (None, None) => lines,
        };
        n += 1;
        out.push_str(&format!("{n}{nl}"));
        out.push_str(
            b[ti]
                .trim_end_matches(['\r', '\n'])
                .trim_start_matches('\u{feff}'),
        );
        out.push_str(nl);
        for l in lines {
            out.push_str(&l);
            out.push_str(nl);
        }
        out.push_str(nl);
    }
    (out, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASS: &str = "[Script Info]\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Alignment\nStyle: Default,Arial,20,&H00FFFFFF,2\nStyle: logo,Arial,20,&H00000000,7\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,Друга\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\an8}Переклад: StudioA · Підтримати: 4111 1111 1111 1111\\Nрядок\nComment: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,note\nDialogue: 1,0:00:00.00,0:00:10.00,logo,,0,0,0,,{\\pos(1500,800)\\1c&HFFFFFF&\\p2}m 0 0 l 16 0 16 16 0 16{\\p0}\n";

    #[test]
    fn events_with_style_position_and_drawing() {
        let (info, v) = parse_events(ASS, SubFormat::Ass);
        assert_eq!((info.play_res_x, info.play_res_y), (1920.0, 1080.0));
        assert_eq!(v.len(), 3);
        // Cue numbers follow the start times; ordinals the file order.
        assert_eq!(v.iter().map(|e| e.n).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(v[1].align, 8);
        assert_eq!(
            v[1].text,
            "Переклад: StudioA · Підтримати: 4111 1111 1111 1111\nрядок"
        );
        let d = &v[2];
        assert_eq!(d.text, "");
        assert_eq!(d.pos, Some((1500.0, 800.0)));
        assert_eq!(d.align, 7);
        assert_eq!(d.colour, 0xffffff);
        // \p2 halves the coordinates.
        assert_eq!(d.drawing.as_deref(), Some("m 0 0 l 8 0 8 8 0 8"));
    }

    #[test]
    fn segments_split_lines_and_separators() {
        let s = segments("{\\an8}Переклад: X · Підтримати: 4111\\Nрядок");
        let t: Vec<&str> = s.iter().map(|x| x.1.as_str()).collect();
        assert_eq!(t, ["Переклад: X", "Підтримати: 4111", "рядок"]);
        assert_eq!(
            trim_segments("{\\an8}Переклад: X · Підтримати: 4111\\Nрядок", &[1]).as_deref(),
            Some("{\\an8}Переклад: X\\Nрядок")
        );
        assert_eq!(
            trim_segments("{\\an8}Підтримати: 4111 · Переклад: X", &[0]).as_deref(),
            Some("{\\an8}Переклад: X")
        );
        assert_eq!(trim_segments("t.me/x", &[0]), None);
    }

    #[test]
    fn removal_drops_and_trims_events() {
        let r = Removal {
            drop: [2].into(),
            trim: [(1, vec![1])].into(),
            ..Default::default()
        };
        let (out, n) = apply_removal(ASS, SubFormat::Ass, &r);
        assert_eq!(n, 1);
        assert!(out.contains(
            "Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\an8}Переклад: StudioA\\Nрядок\n"
        ));
        assert!(!out.contains("4111"));
        assert!(!out.contains("\\p2"));
        assert!(out.contains("Comment: 0,0:00:01.00"));
        assert!(out.contains(",Друга\n"));
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\nПривіт\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\nt.me/example\r\n\r\n3\r\n00:00:05,000 --> 00:00:06,000\r\nКінець | www.x.ua\r\n";
        let r = Removal {
            drop: [1].into(),
            trim: [(2, vec![1])].into(),
            ..Default::default()
        };
        let (out, n) = apply_removal(srt, SubFormat::Srt, &r);
        assert_eq!(n, 1);
        assert_eq!(
            out,
            "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\nПривіт\r\n\r\n2\r\n00:00:05,000 --> 00:00:06,000\r\nКінець\r\n\r\n"
        );
    }

    /// An edited text is written instead of the event's own (a trim of it is
    /// not applied); the rest of the file stays byte for byte; a dropped
    /// event stays dropped.
    #[test]
    fn edited_texts_are_written_in_place() {
        let (_, ev) = parse_events(ASS, SubFormat::Ass);
        let new = crate::retext(&ev[0].raw, SubFormat::Ass, "Третя\nлінія").unwrap();
        assert_eq!(new, "Третя\\Nлінія");
        let r = Removal {
            drop: [2].into(),
            trim: [(0, vec![0])].into(),
            text: [(0, new.clone())].into(),
        };
        let (out, n) = apply_removal(ASS, SubFormat::Ass, &r);
        assert_eq!(n, 1);
        assert_eq!(
            out,
            ASS.replace(",Друга\n", &format!(",{new}\n")).replace(
                "Dialogue: 1,0:00:00.00,0:00:10.00,logo,,0,0,0,,{\\pos(1500,800)\\1c&HFFFFFF&\\p2}m 0 0 l 16 0 16 16 0 16{\\p0}\n",
                ""
            )
        );
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>Привіт</i>\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\nДругий\r\n";
        let (_, ev) = parse_events(srt, SubFormat::Srt);
        let new = crate::retext(&ev[0].raw, SubFormat::Srt, "Привіт\nусім").unwrap();
        assert_eq!(new, "<i>Привіт</i>\nусім");
        let r = Removal {
            text: [(0, new)].into(),
            ..Default::default()
        };
        let (out, _) = apply_removal(srt, SubFormat::Srt, &r);
        assert_eq!(
            out,
            "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>Привіт</i>\r\nусім\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\nДругий\r\n\r\n"
        );
        let (_, ev) = parse_events(&out, SubFormat::Srt);
        assert_eq!(ev[0].text, "Привіт\nусім");
    }
}
