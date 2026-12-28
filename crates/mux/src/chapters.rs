//! Chapters edited in place: OGM and Matroska XML read and
//! written, snapping to I-frames (scene starts: `scenes`), and
//! the checks on the planned list.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::{ToolId, Tools};

use crate::MuxError;
use crate::rules::{Finding, Severity};

/// One chapter (start in seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub start: f64,
    pub name: String,
    /// ISO 639-2 language of `name` (`eng` when unknown).
    #[serde(default = "eng")]
    pub lang: String,
    /// The Ukrainian name, typed by the user (never generated).
    #[serde(default)]
    pub name_uk: Option<String>,
}

fn eng() -> String {
    "eng".into()
}

/// `H:MM:SS.mmm`, or `HH:MM:SS.mmm` with `wide`.
pub fn fmt_time(secs: f64, wide: bool) -> String {
    let ms = (secs.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, f) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if wide {
        format!("{h:02}:{m:02}:{s:02}.{f:03}")
    } else {
        format!("{h}:{m:02}:{s:02}.{f:03}")
    }
}

/// `[[H:]M:]S[.fff…]` (nanosecond digits allowed, as in Matroska XML).
pub fn parse_time(t: &str) -> Option<f64> {
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    let mut secs = 0.0;
    for p in t.split(':') {
        let v: f64 = p.trim().parse().ok()?;
        if v < 0.0 || !v.is_finite() {
            return None;
        }
        secs = secs * 60.0 + v;
    }
    Some(secs)
}

/// OGM chapters: `CHAPTER01=00:00:00.000` / `CHAPTER01NAME=Prologue`.
pub fn parse_ogm(text: &str) -> Result<Vec<Chapter>, MuxError> {
    let mut times: Vec<(String, f64)> = Vec::new();
    let mut names: Vec<(String, String)> = Vec::new();
    for l in text.lines() {
        let l = l.trim().trim_start_matches('\u{feff}');
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let k = k.trim().to_ascii_uppercase();
        let Some(n) = k.strip_prefix("CHAPTER") else {
            continue;
        };
        if let Some(num) = n.strip_suffix("NAME") {
            names.push((num.to_string(), v.trim().to_string()));
        } else {
            let t = parse_time(v)
                .ok_or_else(|| MuxError::Spec(format!("OGM chapters: bad time '{v}'")))?;
            times.push((n.to_string(), t));
        }
    }
    if times.is_empty() {
        return Err(MuxError::Spec("no chapters in the OGM text".into()));
    }
    let mut out: Vec<Chapter> = times
        .into_iter()
        .map(|(num, start)| Chapter {
            start,
            name: names
                .iter()
                .find(|(n, _)| *n == num)
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
            lang: eng(),
            name_uk: None,
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

pub fn to_ogm(list: &[Chapter]) -> String {
    let mut s = String::new();
    for (i, c) in list.iter().enumerate() {
        let n = i + 1;
        s.push_str(&format!("CHAPTER{n:02}={}\n", fmt_time(c.start, true)));
        s.push_str(&format!("CHAPTER{n:02}NAME={}\n", c.name));
    }
    s
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The text of every `<tag>…</tag>` directly or deeper inside `s`, in
/// order (no attributes on the elements read here).
fn elements<'a>(s: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(a) = rest.find(&open) {
        let body = &rest[a + open.len()..];
        // Nested elements of the same name: match the balanced close.
        let mut depth = 1;
        let mut pos = 0;
        let end = loop {
            let o = body[pos..].find(&open).map(|x| x + pos);
            let c = body[pos..].find(&close).map(|x| x + pos);
            match (o, c) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    pos = o + open.len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        break Some(c);
                    }
                    pos = c + close.len();
                }
                _ => break None,
            }
        };
        let Some(e) = end else { break };
        out.push(&body[..e]);
        rest = &body[e + close.len()..];
    }
    out
}

fn first<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    elements(s, tag).into_iter().next()
}

/// Matroska chapters XML: the first edition's top-level atoms (nested
/// atoms are not read).
pub fn parse_xml(text: &str) -> Result<Vec<Chapter>, MuxError> {
    let ed = first(text, "EditionEntry")
        .ok_or_else(|| MuxError::Spec("no EditionEntry in the chapters XML".into()))?;
    let mut out = Vec::new();
    for atom in elements(ed, "ChapterAtom") {
        // Drop nested atoms before reading this one's fields.
        let own: String = {
            let mut s = atom.to_string();
            while let Some(a) = s.find("<ChapterAtom>") {
                let inner = elements(&s[a..], "ChapterAtom");
                let len = inner.first().map_or(0, |x| x.len());
                s.replace_range(
                    a..a + "<ChapterAtom>".len() + len + "</ChapterAtom>".len(),
                    "",
                );
            }
            s
        };
        let Some(start) = first(&own, "ChapterTimeStart").and_then(parse_time) else {
            continue;
        };
        let mut name = String::new();
        let mut lang = eng();
        let mut name_uk = None;
        for d in elements(&own, "ChapterDisplay") {
            let text = xml_unescape(first(d, "ChapterString").unwrap_or("").trim());
            let l = first(d, "ChapterLanguage")
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let ietf = first(d, "ChapLanguageIETF").map(str::trim).unwrap_or("");
            let uk = l == "ukr" || ietf == "uk" || ietf.starts_with("uk-");
            if uk && name_uk.is_none() && !name.is_empty() {
                name_uk = Some(text);
            } else if name.is_empty() {
                name = text;
                if !l.is_empty() {
                    lang = l;
                }
            }
        }
        out.push(Chapter {
            start,
            name,
            lang,
            name_uk,
        });
    }
    if out.is_empty() {
        return Err(MuxError::Spec("no chapters in the XML".into()));
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

/// Either format, told apart by its first non-blank character.
pub fn parse_any(text: &str) -> Result<Vec<Chapter>, MuxError> {
    if text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        parse_xml(text)
    } else {
        parse_ogm(text)
    }
}

fn ns(secs: f64) -> String {
    let n = (secs.max(0.0) * 1e9).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:09}",
        n / 3_600_000_000_000,
        n / 60_000_000_000 % 60,
        n / 1_000_000_000 % 60,
        n % 1_000_000_000
    )
}

/// Matroska chapters XML for `mkvmerge --chapters`.
pub fn to_xml(list: &[Chapter]) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE Chapters SYSTEM \"matroskachapters.dtd\">\n<Chapters>\n  <EditionEntry>\n",
    );
    for c in list {
        s.push_str("    <ChapterAtom>\n");
        s.push_str(&format!(
            "      <ChapterTimeStart>{}</ChapterTimeStart>\n",
            ns(c.start)
        ));
        let mut display = |name: &str, lang: &str, ietf: Option<&str>| {
            s.push_str("      <ChapterDisplay>\n");
            s.push_str(&format!(
                "        <ChapterString>{}</ChapterString>\n",
                xml_escape(name)
            ));
            s.push_str(&format!(
                "        <ChapterLanguage>{lang}</ChapterLanguage>\n"
            ));
            if let Some(i) = ietf {
                s.push_str(&format!(
                    "        <ChapLanguageIETF>{i}</ChapLanguageIETF>\n"
                ));
            }
            s.push_str("      </ChapterDisplay>\n");
        };
        display(
            &c.name,
            if c.lang.is_empty() { "eng" } else { &c.lang },
            None,
        );
        if let Some(u) = c.name_uk.as_deref().filter(|u| !u.trim().is_empty()) {
            display(u.trim(), "ukr", Some("uk"));
        }
        s.push_str("    </ChapterAtom>\n");
    }
    s.push_str("  </EditionEntry>\n</Chapters>\n");
    s
}

/// The candidate nearest to `t` within `reach` seconds.
pub fn snap(t: f64, candidates: &[f64], reach: f64) -> Option<f64> {
    candidates
        .iter()
        .copied()
        .filter(|c| (c - t).abs() <= reach)
        .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
}

/// A generic name: "Chapter 01", "Глава 1", "Розділ 3", a bare number or
/// a time.
pub fn is_generic(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    let rest = ["chapter", "глава", "розділ", "раздел", "часть", "частина"]
        .iter()
        .find_map(|w| n.strip_prefix(w))
        .unwrap_or(&n)
        .trim();
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
}

/// The checks on a planned list: order, inside the duration,
/// names.
pub fn check(list: &[Chapter], duration: Option<f64>) -> Vec<Finding> {
    let f = |sev, msg: String| Finding {
        severity: sev,
        rule: "chapters".into(),
        track: None,
        message: msg,
    };
    let mut v = Vec::new();
    for w in list.windows(2) {
        if w[1].start <= w[0].start {
            v.push(f(
                Severity::Warn,
                format!(
                    "chapter '{}' at {} does not come after '{}' at {}",
                    w[1].name,
                    fmt_time(w[1].start, false),
                    w[0].name,
                    fmt_time(w[0].start, false)
                ),
            ));
        }
    }
    if let Some(d) = duration {
        for c in list.iter().filter(|c| c.start >= d) {
            v.push(f(
                Severity::Warn,
                format!(
                    "chapter '{}' at {} is past the end of the video ({})",
                    c.name,
                    fmt_time(c.start, false),
                    fmt_time(d, false)
                ),
            ));
        }
    }
    let unnamed = list.iter().filter(|c| c.name.trim().is_empty()).count();
    if unnamed > 0 {
        v.push(f(
            Severity::Warn,
            format!("{unnamed} chapter(s) without a name"),
        ));
    }
    if !list.is_empty() && unnamed == 0 && list.iter().all(|c| is_generic(&c.name)) {
        v.push(f(
            Severity::Info,
            "chapter names are only numbers (\"Chapter 01\"): named chapters read better".into(),
        ));
    }
    v
}

/// The chapters of a Matroska file (`mkvextract FILE chapters OUT`),
/// written to `tmp`; an empty list when it has none.
pub fn extract(tools: &Tools, file: &Path, tmp: &Path) -> Result<Vec<Chapter>, MuxError> {
    let _ = std::fs::remove_file(tmp);
    let o = tools
        .command(ToolId::Mkvextract)?
        .path_arg(file)
        .arg("chapters")
        .path_arg(tmp)
        .timeout(Duration::from_secs(300))
        .run()?;
    if o.status.code().unwrap_or(2) > 1 {
        return Err(MuxError::Tool {
            tool: "mkvextract".into(),
            code: o.status.code(),
            tail: o.stdout_lossy(),
        });
    }
    let text = std::fs::read_to_string(tmp).unwrap_or_default();
    let _ = std::fs::remove_file(tmp);
    if !text.contains("ChapterAtom") {
        return Ok(vec![]);
    }
    parse_xml(&text)
}

/// I-frame times of the first video stream within `reach` seconds of `t`
/// (only the packets there are read).
pub fn keyframes_near(
    tools: &Tools,
    file: &Path,
    t: f64,
    reach: f64,
) -> Result<Vec<f64>, MuxError> {
    let from = (t - reach).max(0.0);
    let o = tools
        .command(ToolId::Ffprobe)?
        .args(["-v", "error", "-select_streams", "v:0", "-read_intervals"])
        .arg(format!("{from:.3}%{:.3}", t + reach))
        .args(["-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
        .path_arg(file)
        .timeout(Duration::from_secs(120))
        .run()?;
    if !o.success() {
        return Err(MuxError::Tool {
            tool: "ffprobe".into(),
            code: o.status.code(),
            tail: o.stdout_lossy(),
        });
    }
    Ok(o.stdout_lossy()
        .lines()
        .filter_map(|l| {
            let (t, flags) = l.split_once(',')?;
            flags.starts_with('K').then(|| t.parse::<f64>().ok())?
        })
        .collect())
}

/// The note of a chapter put on a scene start: "snapped to the
/// first frame of a scene (was 0:00:29.029, moved +0.250 s / 6 frames)",
/// or "on the first frame of a scene" when it was there already.
pub fn scene_note(was: f64, to: f64, frames: i64) -> String {
    if (to - was).abs() < 0.0005 && frames == 0 {
        return "on the first frame of a scene".into();
    }
    let n = frames.unsigned_abs();
    format!(
        "snapped to the first frame of a scene (was {}, moved {:+.3} s / {n} {})",
        fmt_time(was, false),
        to - was,
        if n == 1 { "frame" } else { "frames" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(start: f64, name: &str) -> Chapter {
        Chapter {
            start,
            name: name.into(),
            lang: eng(),
            name_uk: None,
        }
    }

    #[test]
    fn ogm_round_trip() {
        let text = "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Prologue\nCHAPTER02=00:01:29.464\nCHAPTER02NAME=Opening\n";
        let l = parse_ogm(text).unwrap();
        assert_eq!(l, vec![ch(0.0, "Prologue"), ch(89.464, "Opening")]);
        assert_eq!(to_ogm(&l), text);
        assert_eq!(parse_any(text).unwrap(), l);
        assert!(parse_ogm("nothing here").is_err());
        assert!(parse_ogm("CHAPTER01=xx").is_err());
        assert_eq!(fmt_time(3599.9995, false), "1:00:00.000");
        assert_eq!(parse_time("1:02:03.5"), Some(3723.5));
        assert_eq!(parse_time("-1"), None);
    }

    #[test]
    fn xml_round_trip_with_ukrainian_names() {
        let mut l = vec![ch(0.0, "Prologue"), ch(179.012, "Part A & B")];
        l[1].name_uk = Some("Частина А".into());
        let x = to_xml(&l);
        assert!(x.contains("<ChapterTimeStart>00:02:59.012000000</ChapterTimeStart>"));
        assert!(x.contains("<ChapterString>Part A &amp; B</ChapterString>"));
        assert!(x.contains("<ChapterLanguage>ukr</ChapterLanguage>"));
        assert!(x.contains("<ChapLanguageIETF>uk</ChapLanguageIETF>"));
        assert_eq!(parse_xml(&x).unwrap(), l);
        assert_eq!(parse_any(&x).unwrap(), l);
        // mkvextract's form: attributes-free elements, UIDs, a nested atom.
        let m = "<?xml version=\"1.0\"?>\n<Chapters><EditionEntry><EditionUID>1</EditionUID>\
            <ChapterAtom><ChapterUID>2</ChapterUID><ChapterTimeStart>00:00:10.500000000</ChapterTimeStart>\
            <ChapterAtom><ChapterTimeStart>00:00:11.000000000</ChapterTimeStart><ChapterDisplay><ChapterString>Inner</ChapterString></ChapterDisplay></ChapterAtom>\
            <ChapterDisplay><ChapterString>Outer</ChapterString><ChapterLanguage>jpn</ChapterLanguage></ChapterDisplay></ChapterAtom>\
            </EditionEntry></Chapters>";
        let p = parse_xml(m).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(
            (p[0].start, p[0].name.as_str(), p[0].lang.as_str()),
            (10.5, "Outer", "jpn")
        );
    }

    #[test]
    fn snaps_to_the_nearest_time_in_reach() {
        let k = [170.0, 178.9, 181.0, 190.0];
        assert_eq!(snap(179.012, &k, 5.0), Some(178.9));
        assert_eq!(snap(100.0, &k, 5.0), None);
        assert_eq!(snap(185.5, &k, 5.0), Some(181.0));
    }

    #[test]
    fn scene_note() {
        assert_eq!(
            super::scene_note(29.029, 29.279, 6),
            "snapped to the first frame of a scene (was 0:00:29.029, moved +0.250 s / 6 frames)"
        );
        assert_eq!(
            super::scene_note(10.03, 10.01, 0),
            "snapped to the first frame of a scene (was 0:00:10.030, moved -0.020 s / 0 frames)"
        );
        assert_eq!(
            super::scene_note(10.0, 10.0, 0),
            "on the first frame of a scene"
        );
    }

    #[test]
    fn checks_order_names_and_duration() {
        let ok = vec![ch(0.0, "Prologue"), ch(60.0, "Opening")];
        assert!(check(&ok, Some(1400.0)).is_empty());
        let bad = vec![ch(0.0, "A"), ch(0.0, ""), ch(1500.0, "C")];
        let f = check(&bad, Some(1400.0));
        assert!(f.iter().any(|x| x.message.contains("does not come after")));
        assert!(f.iter().any(|x| x.message.contains("past the end")));
        assert!(f.iter().any(|x| x.message.contains("without a name")));
        assert!(f.iter().all(|x| x.rule == "chapters"));
        let generic = vec![ch(0.0, "Chapter 01"), ch(60.0, "Глава 2")];
        let f = check(&generic, None);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Info);
        assert!(!is_generic("Opening") && is_generic("00:01:00.000"));
    }
}
