//! ISO 639-2 codes ↔ English language names as MediaInfo shows them
//! (pages/40: `Ukrainian`, `English`, …).

const LANGS: &[(&str, &str)] = &[
    ("ukr", "Ukrainian"),
    ("eng", "English"),
    ("jpn", "Japanese"),
    ("rus", "Russian"),
    ("fre", "French"),
    ("fra", "French"),
    ("ger", "German"),
    ("deu", "German"),
    ("spa", "Spanish"),
    ("ita", "Italian"),
    ("por", "Portuguese"),
    ("pol", "Polish"),
    ("cze", "Czech"),
    ("ces", "Czech"),
    ("slo", "Slovak"),
    ("slk", "Slovak"),
    ("bel", "Belarusian"),
    ("kor", "Korean"),
    ("chi", "Chinese"),
    ("zho", "Chinese"),
    ("hin", "Hindi"),
    ("ara", "Arabic"),
    ("tur", "Turkish"),
    ("heb", "Hebrew"),
    ("hun", "Hungarian"),
    ("gre", "Greek"),
    ("ell", "Greek"),
    ("dut", "Dutch"),
    ("nld", "Dutch"),
    ("swe", "Swedish"),
    ("nor", "Norwegian"),
    ("dan", "Danish"),
    ("fin", "Finnish"),
    ("est", "Estonian"),
    ("lav", "Latvian"),
    ("lit", "Lithuanian"),
    ("rum", "Romanian"),
    ("ron", "Romanian"),
    ("bul", "Bulgarian"),
    ("srp", "Serbian"),
    ("hrv", "Croatian"),
    ("tha", "Thai"),
    ("vie", "Vietnamese"),
    ("ind", "Indonesian"),
    ("geo", "Georgian"),
    ("kat", "Georgian"),
    ("crh", "Crimean Tatar"),
    ("zxx", "No linguistic content"),
    ("und", "Undetermined"),
];

/// `ukr` → `Ukrainian` (also accepts 2-letter `uk`).
pub fn english_name(code: &str) -> Option<&'static str> {
    let c = code.to_ascii_lowercase();
    let c = match c.as_str() {
        "uk" => "ukr",
        "en" => "eng",
        "ja" => "jpn",
        "ru" => "rus",
        "fr" => "fra",
        "de" => "deu",
        "es" => "spa",
        "it" => "ita",
        "ko" => "kor",
        "zh" => "zho",
        "pl" => "pol",
        other => other,
    };
    LANGS.iter().find(|(k, _)| *k == c).map(|(_, v)| *v)
}

/// `Ukrainian` → `ukr` (the first, bibliographic, code).
pub fn code_of(name: &str) -> Option<&'static str> {
    LANGS
        .iter()
        .find(|(_, v)| v.eq_ignore_ascii_case(name))
        .map(|(k, _)| *k)
}

/// Same language (codes in any of the two ISO 639-2 forms).
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || matches!((english_name(a), english_name(b)), (Some(x), Some(y)) if x == y)
}
