//! Editing the text of one cue: the user types the text a viewer reads; the
//! cue's override tags (`{\…}`, SRT `<i>`), its drawings and the unchanged
//! parts of its text stay where they were, the changed part is put in between.
//! Times and styles are never touched here.
//!
//! The raw text is split into *visible* units (a character, `\N` / `\n` /
//! a real line break as `\n`, `\h` as a space) and *hidden* ones (a tag
//! block, a drawing). The old and new visible texts share a prefix and a
//! suffix; everything hidden before the end of the prefix stays before
//! the new middle, everything hidden inside the replaced part is kept just
//! before the new middle, everything from the suffix on stays after it.

use crate::SubFormat;
use crate::error::SubsError;

#[derive(Debug, Clone)]
enum Unit<'a> {
    /// What the viewer reads, and how it is written.
    Vis(char, &'a str),
    Hidden(&'a str),
    /// Drawing commands (`\p` > 0): hidden too.
    Draw(&'a str),
}

impl<'a> Unit<'a> {
    fn hidden(&self) -> Option<&'a str> {
        match self {
            Unit::Hidden(h) | Unit::Draw(h) => Some(h),
            Unit::Vis(..) => None,
        }
    }
}

/// `{…}` with the `\p` level it leaves (drawing mode when > 0).
fn block_p(b: &str) -> Option<u32> {
    let mut p = None;
    for part in b.split('\\').skip(1) {
        if let Some(v) = part.trim().strip_prefix('p')
            && let Ok(n) = v.trim().parse::<u32>()
        {
            p = Some(n);
        }
    }
    p
}

fn units(raw: &str, fmt: SubFormat) -> Vec<Unit<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut drawing = false;
    while i < raw.len() {
        let rest = &raw[i..];
        let c = rest.chars().next().expect("not at the end");
        if c == '{' {
            let end = rest.find('}').map_or(rest.len(), |k| k + 1);
            if let Some(p) = block_p(rest[1..end].trim_end_matches('}')) {
                drawing = p > 0;
            }
            out.push(Unit::Hidden(&rest[..end]));
            i += end;
            continue;
        }
        if fmt == SubFormat::Srt
            && c == '<'
            && let Some(k) = rest.find('>')
            && !rest[..k].contains('\n')
        {
            out.push(Unit::Hidden(&rest[..=k]));
            i += k + 1;
            continue;
        }
        if drawing {
            // Drawing commands up to the next tag block.
            let end = rest.find('{').unwrap_or(rest.len());
            out.push(Unit::Draw(&rest[..end]));
            i += end;
            continue;
        }
        if rest.starts_with("\\N") || rest.starts_with("\\n") {
            out.push(Unit::Vis('\n', &rest[..2]));
            i += 2;
            continue;
        }
        if rest.starts_with("\\h") {
            out.push(Unit::Vis(' ', &rest[..2]));
            i += 2;
            continue;
        }
        if c == '\r' {
            out.push(Unit::Hidden(&rest[..1]));
            i += 1;
            continue;
        }
        let n = c.len_utf8();
        out.push(Unit::Vis(c, &rest[..n]));
        i += n;
    }
    out
}

/// How many tags (and drawings) a cue's raw text holds: what an edit of
/// its text keeps around the new words.
pub fn tag_count(raw: &str, fmt: SubFormat) -> usize {
    units(raw, fmt)
        .iter()
        .filter_map(Unit::hidden)
        .filter(|h| !h.trim().is_empty())
        .count()
}

/// The text as the user means it: `\r\n` as `\n`, each line trimmed, the
/// whole trimmed; SRT has no empty lines inside a cue (one would end it).
pub fn normalize_text(s: &str, fmt: SubFormat) -> String {
    let lines = s
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|l| l.trim().to_string())
        .collect::<Vec<_>>();
    let lines: Vec<String> = if fmt == SubFormat::Srt {
        lines.into_iter().filter(|l| !l.is_empty()).collect()
    } else {
        lines
    };
    lines.join("\n").trim().to_string()
}

/// The display text of a raw cue text (what the cue list shows).
pub fn display_text(raw: &str, fmt: SubFormat) -> String {
    match fmt {
        SubFormat::Srt => crate::events::srt_display_text(raw),
        _ => crate::events::ass_display_text(raw),
    }
}

/// `raw` with its visible text replaced by `new` (lines separated by
/// `\n`), keeping its tags and drawings. Refused: an image format, an
/// empty text, a drawing with no text, and a text that would not read
/// back as typed (braces start ASS tags; `<…>` is a tag in SRT).
pub fn retext(raw: &str, fmt: SubFormat, new: &str) -> Result<String, SubsError> {
    let err = |m: &str| Err(SubsError::Format(m.to_string()));
    if fmt == SubFormat::Pgs {
        return err("image (PGS) subtitles have no text to edit");
    }
    let want = normalize_text(new, fmt);
    if want.is_empty() {
        return err("an empty cue: drop the cue instead of removing its text");
    }
    if want.contains(['{', '}']) {
        return err("braces start override tags: type the text without { }");
    }
    let us = units(raw, fmt);
    let old: Vec<char> = us
        .iter()
        .filter_map(|u| match u {
            Unit::Vis(c, _) => Some(*c),
            _ => None,
        })
        .collect();
    if old.iter().all(|c| c.is_whitespace()) && us.iter().any(|u| matches!(u, Unit::Draw(_))) {
        return err("a drawing has no text to edit");
    }
    let new: Vec<char> = want.chars().collect();
    let mut p = 0;
    while p < old.len() && p < new.len() && old[p] == new[p] {
        p += 1;
    }
    let mut s = 0;
    while s < old.len() - p && s < new.len() - p && old[old.len() - 1 - s] == new[new.len() - 1 - s]
    {
        s += 1;
    }
    // A change inside a word changes the whole word, so a tag at the
    // word's edge stays at its edge ("{\i1}Третя{\i0}" → "{\i1}Третій{\i0}").
    let word = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '’' | 'ʼ');
    let at = |v: &[char], i: usize| v.get(i).copied().is_some_and(word);
    while p > 0 && at(&old, p - 1) && (at(&old, p) || at(&new, p)) {
        p -= 1;
    }
    while s > 0 && {
        let (ot, nt) = (old.len() - s, new.len() - s);
        at(&old, ot) && ((ot > p && at(&old, ot - 1)) || (nt > p && at(&new, nt - 1)))
    } {
        s -= 1;
    }
    let tail = old.len() - s; // first old visible index of the suffix
    let new_mid: Vec<char> = new[p..new.len() - s].to_vec();
    let old_mid: Vec<char> = old[p..tail].to_vec();
    // Where a tag inside the replaced words goes: after as many words of
    // the new text as it followed in the old one (at a word's end), or
    // before the same next word (at a word's start).
    let starts = |v: &[char]| -> Vec<usize> {
        (0..v.len())
            .filter(|&i| word(v[i]) && (i == 0 || !word(v[i - 1])))
            .collect()
    };
    let ends = |v: &[char]| -> Vec<usize> {
        (1..=v.len())
            .filter(|&i| word(v[i - 1]) && (i == v.len() || !word(v[i])))
            .collect()
    };
    let (new_starts, new_ends) = (starts(&new_mid), ends(&new_mid));
    let place = |o: usize| -> usize {
        let w = starts(&old_mid[..o]).len();
        if o > 0 && word(old_mid[o - 1]) {
            new_ends
                .get(w.wrapping_sub(1))
                .copied()
                .unwrap_or(new_mid.len())
        } else {
            new_starts.get(w).copied().unwrap_or(new_mid.len())
        }
    };
    let (mut pre, mut inside, mut post) = (String::new(), Vec::new(), String::new());
    let mut k = 0; // visible units seen
    for u in &us {
        match u {
            Unit::Hidden(h) | Unit::Draw(h) => {
                if k <= p {
                    pre.push_str(h);
                } else if k < tail {
                    inside.push((place(k - p), *h));
                } else {
                    post.push_str(h);
                }
            }
            Unit::Vis(_, w) => {
                if k < p {
                    pre.push_str(w);
                } else if k >= tail {
                    post.push_str(w);
                }
                k += 1;
            }
        }
    }
    let break_token = if fmt == SubFormat::Srt {
        "\n"
    } else if us.iter().any(|u| matches!(u, Unit::Vis('\n', "\\n")))
        && !us.iter().any(|u| matches!(u, Unit::Vis('\n', "\\N")))
    {
        "\\n"
    } else {
        "\\N"
    };
    let mut middle = String::new();
    for (i, &c) in new_mid.iter().chain([' '].iter()).enumerate() {
        for (_, h) in inside.iter().filter(|(at, _)| *at == i) {
            middle.push_str(h);
        }
        if i == new_mid.len() {
            break;
        }
        if c == '\n' {
            middle.push_str(break_token);
        } else {
            middle.push(c);
        }
    }
    let out = format!("{pre}{middle}{post}");
    if normalize_text(&display_text(&out, fmt), fmt) != want {
        return err(if fmt == SubFormat::Srt {
            "the text would not read back as typed (<…> is a tag in SRT)"
        } else {
            "the text would not read back as typed"
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_stay_where_they_were() {
        let a = SubFormat::Ass;
        // Positioning before, italics around a word, a line break.
        let raw = "{\\an8\\pos(960,80)}Привіт, {\\i1}світе{\\i0}!\\Nдругий рядок";
        assert_eq!(display_text(raw, a), "Привіт, світе!\nдругий рядок");
        assert_eq!(tag_count(raw, a), 3);
        // A word outside the tags.
        assert_eq!(
            retext(raw, a, "Вітаю, світе!\nдругий рядок").unwrap(),
            "{\\an8\\pos(960,80)}Вітаю, {\\i1}світе{\\i0}!\\Nдругий рядок"
        );
        // The word inside the italics.
        assert_eq!(
            retext(raw, a, "Привіт, друже!\nдругий рядок").unwrap(),
            "{\\an8\\pos(960,80)}Привіт, {\\i1}друже{\\i0}!\\Nдругий рядок"
        );
        // A third line; one line instead of two.
        assert_eq!(
            retext(raw, a, "Привіт, світе!\nдругий рядок\nтретій").unwrap(),
            "{\\an8\\pos(960,80)}Привіт, {\\i1}світе{\\i0}!\\Nдругий рядок\\Nтретій"
        );
        assert_eq!(
            retext(raw, a, "Привіт, світе! другий рядок").unwrap(),
            "{\\an8\\pos(960,80)}Привіт, {\\i1}світе{\\i0}! другий рядок"
        );
        // All replaced: every tag kept, the leading ones first.
        let all = retext(raw, a, "Інше").unwrap();
        assert!(all.starts_with("{\\an8\\pos(960,80)}"));
        assert!(all.contains("{\\i1}") && all.contains("{\\i0}"));
        assert_eq!(display_text(&all, a), "Інше");
        // \h and \n are kept as written in the unchanged part.
        assert_eq!(retext("a\\hb\\nc", a, "a b\nC").unwrap(), "a\\hb\\nC");
        assert_eq!(retext("одна", a, "одна\nдві").unwrap(), "одна\\Nдві");
        // A changed word keeps the tags at its edges.
        assert_eq!(
            retext("{\\i1}Третя{\\i0} репліка", a, "Третій рядок").unwrap(),
            "{\\i1}Третій{\\i0} рядок"
        );
        assert_eq!(
            retext("{\\i1}одна{\\i0}", a, "однаково").unwrap(),
            "{\\i1}однаково{\\i0}"
        );
        assert_eq!(
            retext("П'ята {\\b1}сцена{\\b0}.", a, "П'ятий акт.").unwrap(),
            "П'ятий {\\b1}акт{\\b0}."
        );
    }

    #[test]
    fn srt_keeps_html_tags_and_lines() {
        let s = SubFormat::Srt;
        let raw = "<i>Що це</i>\n{\\an8}було?";
        assert_eq!(display_text(raw, s), "Що це\nбуло?");
        assert_eq!(
            retext(raw, s, "Що це\nстало?").unwrap(),
            "<i>Що це</i>\n{\\an8}стало?"
        );
        // Empty lines would end the cue: they are left out.
        assert_eq!(retext("a", s, "a\n\n\nb").unwrap(), "a\nb");
    }

    #[test]
    fn refusals() {
        assert!(retext("x", SubFormat::Ass, "  \n ").is_err());
        assert!(retext("x", SubFormat::Ass, "a {b}").is_err());
        assert!(retext("x", SubFormat::Pgs, "a").is_err());
        assert!(retext("x", SubFormat::Srt, "<b>a</b>").is_err());
        assert!(retext("{\\p1}m 0 0 l 10 0 10 10{\\p0}", SubFormat::Ass, "a").is_err());
        assert_eq!(
            tag_count("{\\p1}m 0 0 l 10 0 10 10{\\p0}", SubFormat::Ass),
            3
        );
    }
}
