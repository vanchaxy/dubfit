//! Whisper hotwords from the episode's Ukrainian subtitles: the rare words
//! — coined terms and names that speech recognition would otherwise write
//! as something else ("зорвін" heard as "зорі він") — fed to every
//! 30-second window as a hint.
//!
//! "Rare" is: not among the 15 000 most frequent Ukrainian word forms of
//! OpenSubtitles (FrequencyWords, CC BY-SA 4.0), or a name — capitalized
//! in the middle of a sentence.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// The common word forms (lowercase), one per line; `#` lines are notes.
const COMMON: &str = include_str!("../assets/uk_common.txt");

fn common() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        COMMON
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
}

fn is_cyr(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

/// The words of a line with whether each starts a sentence: letters
/// (Cyrillic) and the apostrophes and hyphens inside a word.
fn words(line: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut start = true;
    let mut at_start = true;
    for c in line.chars().chain(std::iter::once(' ')) {
        if is_cyr(c) || (!cur.is_empty() && matches!(c, '\'' | '’' | 'ʼ' | '-')) {
            if cur.is_empty() {
                at_start = start;
            }
            cur.push(c);
        } else {
            if !cur.is_empty() {
                let w = cur.trim_end_matches(['\'', '’', 'ʼ', '-']).to_string();
                out.push((w, at_start));
                cur.clear();
                start = false;
            }
            if matches!(
                c,
                '.' | '!' | '?' | '…' | '—' | '-' | ':' | '"' | '«' | '\n'
            ) {
                start = true;
            }
        }
    }
    out
}

/// Up to `max` rare words of `lines`, the most frequent first (ties
/// alphabetical), each in its most frequent spelling. A word counts once
/// it appears at least twice, or once as a name.
pub fn rare_words<'a>(lines: impl IntoIterator<Item = &'a str>, max: usize) -> Vec<String> {
    let common = common();
    // lowercase -> (count, spellings, seen as a name)
    let mut seen: HashMap<String, (usize, HashMap<String, usize>, bool)> = HashMap::new();
    let capital = |w: &str| {
        w.chars().next().is_some_and(char::is_uppercase)
            && w.chars().skip(1).any(char::is_lowercase)
    };
    for line in lines {
        let ws = words(line);
        // A list of names (credits, patrons): mostly capitalized words.
        let caps = ws.iter().filter(|(w, _)| capital(w)).count();
        if caps >= 3 && caps * 10 >= ws.len() * 6 {
            continue;
        }
        for (w, at_start) in ws {
            if w.chars().count() < 4 {
                continue;
            }
            let lower = w.to_lowercase();
            let name = !at_start && capital(&w);
            // The list splits words at apostrophes ("в'язниці" is "в" +
            // "язниці"): look up the part after it.
            let key = lower
                .rsplit(['\'', '’', 'ʼ'])
                .next()
                .unwrap_or(&lower)
                .to_string();
            if common.contains(key.as_str()) && !name {
                continue;
            }
            let e = seen.entry(lower).or_default();
            e.0 += 1;
            *e.1.entry(w).or_default() += 1;
            e.2 |= name;
        }
    }
    let mut v: Vec<(usize, String)> = seen
        .into_iter()
        .filter(|(_, (n, _, name))| *n >= 2 || *name)
        .map(|(_, (n, spell, _))| {
            let best = spell
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
                .map(|x| x.0)
                .unwrap_or_default();
            (n, best)
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().take(max).map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coined_terms_and_names_not_common_words() {
        let lines = [
            "Приблизно чотири роки тому доктор Тарнест зібрав прилад під назвою Зорвін.",
            "Без зорвіну ніхто не виходив надвір.",
            "Тарнест поїхав, а зорвін лишився в майстерні.",
            "Сідай до нашого столу, Маркіяне Ґалаґане.",
            "Він нарешті прокинувся!",
            "Наш човен зветься Обрій.",
            "Ім'я та в'язниці, ім'я та в'язниці.",
            "Дякуємо меценатам: Дмитро, Сергій, Олександр, Андрій",
            "Дякуємо меценатам: Дмитро, Сергій, Олександр, Андрій",
        ];
        let w = rare_words(lines, 60);
        // The coined term in its forms, the doctor's name; common words
        // ("приблизно", "чотири", "нарешті") are not hints.
        assert!(w.contains(&"Тарнест".to_string()), "{w:?}");
        assert!(w.iter().any(|x| x.to_lowercase() == "зорвін"), "{w:?}");
        assert!(w.contains(&"Маркіяне".to_string()), "{w:?}");
        assert!(w.contains(&"Ґалаґане".to_string()), "{w:?}");
        for c in [
            "приблизно",
            "чотири",
            "нарешті",
            "прокинувся",
            "в'язниці",
            "дмитро",
            "сергій",
        ] {
            assert!(!w.iter().any(|x| x.to_lowercase() == c), "{c} in {w:?}");
        }
        // The most frequent first (ties alphabetical); the limit holds.
        assert_eq!(w[..2], ["Зорвін".to_string(), "Тарнест".to_string()]);
        assert_eq!(rare_words(lines, 2).len(), 2);
    }

    #[test]
    fn the_list_is_loaded() {
        let c = common();
        assert!(c.len() >= 14_990);
        assert!(c.contains("що") && !c.contains("зорвін"));
    }
}
