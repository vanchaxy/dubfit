//! Release and file names (utp pages/33, "Стандарт формування назв").
//!
//! ```text
//! Films:  Name [AKA Original] [LOCALE] Year [Cut] [Hybrid] [Ratio] [REPACK|PROPER|RERip] [Edition] [Region] [3D] [SOURCE] [TYPE] Resolution [HDR] [VCodec] [ACodec Channels [Object]][-Tag]
//! Series: Name [AKA Original] [LOCALE] S##[E##] [special] Year … (same tail)
//! ```
//!
//! Fields are separated by spaces; only the tag is joined by a hyphen.
//! File names use the same fields with dots and with punctuation dropped.
//! [`check`] flags the common mistakes listed on pages/33 and the values
//! the page doesn't allow; [`guess`] reads a base file name in the utp
//! order or in the foreign/scene order (suggestions only).
//!
//! Every value list sits in this file, with the date of the pages/33
//! revision it follows ([`RULES_UPDATED`]), so a rule change is a
//! one-place edit.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::MuxError;

/// The pages/33 revision the lists below follow.
pub const RULES_UPDATED: &str = "2026-07-29";
/// The rule reference for findings and reasons.
pub const RULES_REF: &str = "utp pages/33 (2026-07-29)";

/// TYPE values (pages/33: no DVD types; HD DVD is the rare exception).
pub const TYPES: &[&str] = &[
    "BDRemux",
    "BDRip",
    "WEB-DL",
    "WEBRip",
    "HDDVDRemux",
    "HDDVDRip",
];
/// The release-type choices with no TYPE field (SOURCE says what it is).
pub const DISC_IMAGE: &str = "Disc image";
pub const BROADCAST: &str = "HDTV";
/// Every release-type choice, in the order of the pick list.
pub const TYPE_CHOICES: &[&str] = &[
    "BDRemux",
    "BDRip",
    "WEB-DL",
    "WEBRip",
    "HDDVDRemux",
    "HDDVDRip",
    DISC_IMAGE,
    BROADCAST,
];
/// Types older names use; parsed so a base name still reads, flagged by
/// [`check`].
pub const LEGACY_TYPES: &[&str] = &["DVDRemux", "DVDRip", "HDTVRip"];
pub const RESOLUTIONS: &[&str] = &["1080i", "1080p", "2160p", "4320p"];
/// Parsed, flagged by [`check`] (720p and below are not accepted).
pub const LEGACY_RESOLUTIONS: &[&str] = &["480i", "480p", "576i", "576p", "720p"];
/// HDR field values (pages/33 list; `DV HDR10` from its examples).
pub const HDR_VALUES: &[&str] = &[
    "HDR",
    "HDR10+",
    "DV",
    "DV HDR",
    "DV HDR10",
    "DV HDR10+",
    "HLG",
    "PQ10",
];
/// The words an HDR value is made of.
pub const HDR_TOKENS: &[&str] = &["DV", "HDR", "HDR10", "HDR10+", "HLG", "PQ10"];
/// VCodec for disc images and remuxes.
pub const VCODECS_DISC: &[&str] = &["MPEG-2", "VC-1", "AVC", "HEVC"];
/// VCodec for WEB-DL and HDTV.
pub const VCODECS_WEB: &[&str] = &["H.264", "H.265", "VP9", "MPEG-2"];
/// VCodec for BDRip, WEBRip (and HDTV rips).
pub const VCODECS_RIP: &[&str] = &["x264", "x265"];
/// Every VCodec token the parser reads (AV1 only to flag it).
pub const VCODECS: &[&str] = &[
    "x264", "x265", "H.264", "H.265", "AVC", "HEVC", "VC-1", "MPEG-2", "VP9", "AV1",
];
/// ACodec values (two-word ones read as one field).
pub const ACODECS: &[&str] = &[
    "DD",
    "DD EX",
    "DD+",
    "DD+ EX",
    "TrueHD",
    "DTS",
    "DTS-ES",
    "DTS-HD MA",
    "DTS-HD HRA",
    "DTS:X",
    "LPCM",
    "FLAC",
    "ALAC",
    "AAC",
    "Opus",
];
/// Parsed, flagged (`PCM` is written `LPCM`).
pub const LEGACY_ACODECS: &[&str] = &["PCM"];
/// Lossless ACodecs (outside disc images the audio field is written only
/// for these or object audio).
pub const LOSSLESS_ACODECS: &[&str] = &[
    "TrueHD",
    "DTS-HD MA",
    "DTS:X",
    "LPCM",
    "FLAC",
    "ALAC",
    "PCM",
];
pub const CHANNELS: &[&str] = &["1.0", "2.0", "4.0", "5.1", "6.1", "7.1", "9.1", "11.1"];
pub const OBJECTS: &[&str] = &["Atmos", "Auro3D"];
pub const REPACKS: &[&str] = &["REPACK", "REPACK2", "PROPER", "PROPER2", "RERip", "RERip2"];
/// Ratio values (OAR, the default, is never written).
pub const RATIOS: &[&str] = &["IMAX", "Open Matte", "MAR"];
/// Cut presets (an open list: any "… Cut" is read too).
pub const CUTS: &[&str] = &[
    "Theatrical Cut",
    "Director's Cut",
    "Extended Cut",
    "Special Edition",
    "Unrated",
    "Uncut",
    "Final Cut",
];
/// Edition presets (an open list: any "… Edition" is read too).
pub const EDITIONS: &[&str] = &[
    "Remastered",
    "4K Remaster",
    "Restored",
    "Anniversary Edition",
    "Collector's Edition",
    "Criterion",
    "Arrow",
    "88 Films",
];
/// Disc-release country codes (three letters).
pub const REGIONS: &[&str] = &[
    "USA", "GBR", "EUR", "CAN", "AUS", "NZL", "JPN", "KOR", "CHN", "HKG", "TWN", "GER", "FRA",
    "ITA", "ESP", "NLD", "BEL", "AUT", "CHE", "POL", "CZE", "HUN", "SWE", "NOR", "DNK", "FIN",
    "PRT", "BRA", "MEX", "IND", "THA", "UKR",
];
/// LOCALE values (country of first certification, two letters).
pub const LOCALES: &[&str] = &[
    "US", "UK", "AU", "NZ", "CA", "IE", "FR", "DE", "IT", "ES", "NL", "BE", "SE", "DK", "NO", "FI",
    "JP", "KR", "CN", "IN", "BR", "MX", "UA", "PL",
];
/// SOURCE for disc images.
pub const DISC_SOURCES: &[&str] = &["Blu-ray", "3D Blu-ray", "UHD Blu-ray"];
/// SOURCE for broadcasts.
pub const BROADCAST_SOURCES: &[&str] = &["HDTV", "UHDTV"];
/// Streaming-service abbreviations for WEB-DL / WEBRip (the utp list
/// lives on a separate page; any 2–6 character code is read too).
pub const SOURCES: &[&str] = &[
    "NF", "AMZN", "ATVP", "DSNP", "HMAX", "MAX", "HULU", "PCOK", "PMTP", "STAN", "iT", "CRAV",
    "CR", "MGG", "SWTV", "KS", "TVOT", "MA", "VUDU", "ROKU", "SHO", "STZ", "BCORE",
];
/// Episode forms of the season/episode picker.
pub const EPISODE_FORMS: &[&str] = &[
    "episode", "season", "daily", "special", "extras", "ova", "film",
];

/// What kind of release a name describes: which fields apply follows
/// from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    Remux,
    Rip,
    WebDl,
    WebRip,
    DiscImage,
    Broadcast,
    Unknown,
}

impl Form {
    /// From a TYPE (or a type choice) and the SOURCE.
    pub fn of(kind: &str, source: Option<&str>) -> Form {
        match kind {
            "BDRemux" | "HDDVDRemux" | "DVDRemux" => Form::Remux,
            "BDRip" | "HDDVDRip" | "DVDRip" | "HDTVRip" => Form::Rip,
            "WEB-DL" => Form::WebDl,
            "WEBRip" => Form::WebRip,
            DISC_IMAGE => Form::DiscImage,
            BROADCAST => Form::Broadcast,
            "" => match source {
                Some(s) if DISC_SOURCES.contains(&s) => Form::DiscImage,
                Some(s) if BROADCAST_SOURCES.contains(&s) => Form::Broadcast,
                _ => Form::Unknown,
            },
            _ => Form::Unknown,
        }
    }

    /// The VCodec values pages/33 allows for this form.
    pub fn vcodecs(self) -> &'static [&'static str] {
        match self {
            Form::Remux | Form::DiscImage => VCODECS_DISC,
            Form::WebDl | Form::Broadcast => VCODECS_WEB,
            Form::Rip | Form::WebRip => VCODECS_RIP,
            Form::Unknown => VCODECS,
        }
    }

    /// The SOURCE values for this form (empty: SOURCE is not used).
    pub fn sources(self) -> &'static [&'static str] {
        match self {
            Form::DiscImage => DISC_SOURCES,
            Form::Broadcast => BROADCAST_SOURCES,
            Form::WebDl | Form::WebRip => SOURCES,
            _ => &[],
        }
    }

    /// Whether the audio field is written for every release of this form
    /// (disc images), not only for lossless or object audio.
    pub fn audio_always(self) -> bool {
        self == Form::DiscImage
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioField {
    /// One of [`ACODECS`].
    pub codec: String,
    pub channels: String,
    /// `Atmos` / `Auro3D` (object audio).
    pub object: Option<String>,
}

impl AudioField {
    pub fn is_lossless(&self) -> bool {
        LOSSLESS_ACODECS.contains(&self.codec.as_str())
    }
    pub fn is_atmos(&self) -> bool {
        self.object.is_some() || self.codec == "DTS:X"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReleaseName {
    /// International title from IMDb, with its punctuation.
    pub name: String,
    pub aka: Option<String>,
    pub locale: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Daily shows: `YYYY-MM-DD` (episode) or `YYYY-MM` (collection), in
    /// place of `S##E##`.
    #[serde(default)]
    pub daily: Option<String>,
    /// Words after the season label: a special's name (`S00E01 Name`,
    /// `S01E00 Name`, `S00 Interviews`), `Extras` or `OVA`.
    #[serde(default)]
    pub special: Option<String>,
    pub year: u32,
    pub cut: Option<String>,
    pub ratio: Option<String>,
    pub hybrid: bool,
    pub repack: Option<String>,
    pub edition: Option<String>,
    pub region: Option<String>,
    pub three_d: bool,
    /// WEB: streaming service (`NF`, `AMZN`, …); disc images: `Blu-ray`,
    /// `3D Blu-ray`, `UHD Blu-ray`; broadcasts: `HDTV`, `UHDTV`.
    pub source: Option<String>,
    /// TYPE (`BDRemux`, `BDRip`, `WEB-DL`, `WEBRip`, `HDDVDRemux`,
    /// `HDDVDRip`); empty for disc images and broadcasts.
    pub kind: String,
    pub resolution: String,
    pub hdr: Option<String>,
    pub vcodec: Option<String>,
    /// Outside disc images, only when the best Ukrainian track is lossless
    /// and/or object audio.
    pub audio: Option<AudioField>,
    pub tag: Option<String>,
}

impl ReleaseName {
    pub fn is_series(&self) -> bool {
        self.season.is_some() || self.daily.is_some()
    }

    pub fn form(&self) -> Form {
        Form::of(&self.kind, self.source.as_deref())
    }

    /// The release-type choice: TYPE, or `Disc image` / `HDTV`.
    pub fn type_choice(&self) -> String {
        match self.form() {
            Form::DiscImage => DISC_IMAGE.into(),
            Form::Broadcast => BROADCAST.into(),
            _ => self.kind.clone(),
        }
    }

    /// The season label: `S01E02`, `S01`, `2024-03-15`, `S00E01 Name`,
    /// `S02 Extras`, `S01 OVA`.
    pub fn episode_label(&self) -> Option<String> {
        if let Some(d) = &self.daily {
            return Some(d.clone());
        }
        self.season.map(|s| {
            let base = match self.episode {
                Some(e) => format!("S{s:02}E{e:02}"),
                None => format!("S{s:02}"),
            };
            match self.special.as_deref().filter(|x| !x.is_empty()) {
                Some(x) => format!("{base} {x}"),
                None => base,
            }
        })
    }

    /// The episode form: `episode`, `season`, `daily`, `special`,
    /// `extras`, `ova` or `film`.
    pub fn episode_form(&self) -> &'static str {
        if self.daily.is_some() {
            return "daily";
        }
        let Some(s) = self.season else { return "film" };
        match self.special.as_deref() {
            Some("Extras") => "extras",
            Some("OVA") => "ova",
            Some(_) => "special",
            None if s == 0 || self.episode == Some(0) => "special",
            None if self.episode.is_some() => "episode",
            None => "season",
        }
    }

    /// The fields in order, each with its field key (for labelled
    /// previews). The tag is not among them.
    pub fn labelled_fields(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![("name", self.name.clone())];
        if let Some(a) = self.aka.as_ref().filter(|a| !a.is_empty()) {
            v.push(("aka", format!("AKA {a}")));
        }
        push(&mut v, "locale", &self.locale);
        if let Some(l) = self.episode_label() {
            v.push(("episode", l));
        }
        v.push(("year", self.year.to_string()));
        push(&mut v, "cut", &self.cut);
        // Hybrid before the Ratio: the order of pages/33's example, not of
        // its template.
        if self.hybrid {
            v.push(("hybrid", "Hybrid".into()));
        }
        push(&mut v, "ratio", &self.ratio);
        push(&mut v, "repack", &self.repack);
        push(&mut v, "edition", &self.edition);
        push(&mut v, "region", &self.region);
        if self.three_d {
            v.push(("three_d", "3D".into()));
        }
        push(&mut v, "source", &self.source);
        if !self.kind.is_empty() {
            v.push(("kind", self.kind.clone()));
        }
        v.push(("resolution", self.resolution.clone()));
        push(&mut v, "hdr", &self.hdr);
        push(&mut v, "vcodec", &self.vcodec);
        if let Some(a) = &self.audio {
            v.push(("acodec", a.codec.clone()));
            v.push(("channels", a.channels.clone()));
            if let Some(o) = &a.object {
                v.push(("object", o.clone()));
            }
        }
        // An empty or blank field leaves no slot; the name and
        // the resolution stay as the anchors of a "to fill in" placeholder.
        for (_, x) in v.iter_mut() {
            *x = x.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        v.retain(|(k, x)| !x.is_empty() || matches!(*k, "name" | "resolution"));
        v
    }

    fn fields(&self) -> Vec<String> {
        self.labelled_fields()
            .into_iter()
            .map(|(_, x)| x)
            .filter(|x| !x.is_empty())
            .collect()
    }

    fn tag(&self) -> Option<&str> {
        self.tag.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    /// The release name (spaces; `-Tag` when there is a tag).
    pub fn release(&self) -> String {
        let mut s = self.fields().join(" ");
        if let Some(t) = self.tag() {
            s.push('-');
            s.push_str(t);
        }
        s
    }

    /// The file name: dots instead of spaces, punctuation dropped.
    pub fn file_name(&self, ext: &str) -> String {
        let mut s = self
            .fields()
            .iter()
            .map(|f| dotted(f))
            .collect::<Vec<_>>()
            .join(".");
        if let Some(t) = self.tag() {
            s.push('-');
            s.push_str(&dotted(t));
        }
        format!("{s}.{ext}")
    }

    /// Parses a release name (spaces).
    pub fn parse(s: &str) -> Result<Self, MuxError> {
        parse_tokens(s, &s.split(' ').map(str::to_string).collect::<Vec<_>>())
    }

    /// Parses a file name (dots; punctuation already dropped, so `name`
    /// comes back without it).
    pub fn parse_file_name(f: &str) -> Result<Self, MuxError> {
        let stem = strip_ext(f);
        parse_tokens(f, &dot_tokens(stem))
    }
}

fn push(v: &mut Vec<(&'static str, String)>, k: &'static str, x: &Option<String>) {
    if let Some(x) = x.as_ref().filter(|x| !x.is_empty()) {
        v.push((k, x.clone()));
    }
}

/// The file name without a video container extension.
pub fn strip_ext(f: &str) -> &str {
    for e in [
        ".mkv", ".mka", ".mks", ".mp4", ".m2ts", ".ts", ".avi", ".mov", ".webm",
    ] {
        if f.len() > e.len() && f[f.len() - e.len()..].eq_ignore_ascii_case(e) {
            return &f[..f.len() - e.len()];
        }
    }
    f
}

/// Splits a dotted stem, joining what dots split inside a field
/// (`H.265`, `5.1`, `11.1-Tag`).
fn dot_tokens(stem: &str) -> Vec<String> {
    let raw: Vec<&str> = stem.split('.').collect();
    let mut toks: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let t = raw[i];
        let next = raw.get(i + 1).copied();
        let joined = next.map(|n| format!("{t}.{n}"));
        let joinable = |j: &str| {
            let head = j.split('-').next().unwrap_or("");
            VCODECS.contains(&j)
                || is_channels(j)
                || is_channels(head)
                || VCODECS.contains(&head)
                || matches!(head, "H.264" | "H.265")
        };
        match joined {
            Some(j) if joinable(&j) => {
                toks.push(j);
                i += 2;
            }
            _ => {
                toks.push(t.to_string());
                i += 1;
            }
        }
    }
    toks
}

impl fmt::Display for ReleaseName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.release())
    }
}

/// A field for a file name: punctuation dropped (letters, digits, `+`,
/// `-` and `.` kept), spaces → dots.
pub fn dotted(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '+' | '-' | '.' | ' '))
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(".")
}

fn is_year(t: &str) -> bool {
    t.len() == 4
        && t.chars().all(|c| c.is_ascii_digit())
        && (1880..=2100).contains(&t.parse::<u32>().unwrap_or(0))
}

/// `2024-03-15` / `2024-03` (daily shows, ISO 8601).
pub fn is_daily(t: &str) -> bool {
    let p: Vec<&str> = t.split('-').collect();
    let num = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    match p.as_slice() {
        [y, m] => is_year(y) && num(m, 2) && (1..=12).contains(&m.parse::<u32>().unwrap_or(0)),
        [y, m, d] => {
            is_year(y)
                && num(m, 2)
                && num(d, 2)
                && (1..=12).contains(&m.parse::<u32>().unwrap_or(0))
                && (1..=31).contains(&d.parse::<u32>().unwrap_or(0))
        }
        _ => false,
    }
}

/// `S01E02` / `S01` → (season, episode).
pub fn parse_episode(t: &str) -> Option<(u32, Option<u32>)> {
    let r = t.strip_prefix('S')?;
    let (s, e) = match r.find('E') {
        Some(i) => (&r[..i], Some(&r[i + 1..])),
        None => (r, None),
    };
    if s.len() < 2 || !s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let e = match e {
        Some(e) if e.len() >= 2 && e.chars().all(|c| c.is_ascii_digit()) => Some(e.parse().ok()?),
        Some(_) => return None,
        None => None,
    };
    Some((s.parse().ok()?, e))
}

/// `N.N` / `NN.N` channel labels.
pub fn is_channels(t: &str) -> bool {
    let Some((a, b)) = t.split_once('.') else {
        return false;
    };
    (1..=2).contains(&a.len())
        && b.len() == 1
        && a.chars().all(|c| c.is_ascii_digit())
        && b.chars().all(|c| c.is_ascii_digit())
}

fn is_source(t: &str) -> bool {
    SOURCES.contains(&t)
        || (2..=6).contains(&t.len())
            && t.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && t.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && !TYPES.contains(&t)
            && !HDR_TOKENS.contains(&t)
            && !REGIONS.contains(&t)
            && !matches!(
                t,
                "HDTV" | "UHDTV" | "MAR" | "IMAX" | "DD" | "DTS" | "AAC" | "FLAC"
            )
}

fn is_resolution(t: &str) -> bool {
    RESOLUTIONS.contains(&t) || LEGACY_RESOLUTIONS.contains(&t)
}

fn is_type(t: &str) -> bool {
    TYPES.contains(&t) || LEGACY_TYPES.contains(&t)
}

/// Splits `-Tag` off the last token when what precedes it is a field.
fn split_tag(last: &str) -> Option<(String, String)> {
    let i = last.rfind('-')?;
    let (head, tag) = (&last[..i], &last[i + 1..]);
    if head.is_empty() || tag.is_empty() {
        return None;
    }
    let field = is_type(head)
        || is_resolution(head)
        || HDR_TOKENS.contains(&head)
        || VCODECS.contains(&head)
        || is_channels(head)
        || OBJECTS.contains(&head)
        || head == "3D"
        || head == "Blu-ray";
    field.then(|| (head.to_string(), tag.to_string()))
}

fn parse_tokens(orig: &str, toks: &[String]) -> Result<ReleaseName, MuxError> {
    let bad = |m: String| MuxError::Parse(format!("release name '{orig}': {m}"));
    let mut toks: Vec<String> = toks.iter().filter(|t| !t.is_empty()).cloned().collect();
    let mut tag = None;
    if let Some(last) = toks.last().cloned()
        && let Some((head, t)) = split_tag(&last)
    {
        *toks.last_mut().expect("last") = head;
        tag = Some(t);
    }
    // The year whose tail parses fully; the rightmost candidate wins, so
    // a year inside the title is kept.
    let mut last_err = None;
    for i in (1..toks.len()).rev() {
        if !is_year(&toks[i]) {
            continue;
        }
        let mut r = match parse_tail(&toks[i + 1..]) {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        let head = &toks[..i];
        // The season label, then a special's name, before the year.
        let label = head
            .iter()
            .rposition(|x| parse_episode(x).is_some() || is_daily(x));
        let name_end = match label {
            Some(k) => {
                let x = &head[k];
                if is_daily(x) {
                    if k + 1 != head.len() {
                        last_err = Some(format!("words after the date '{x}'"));
                        continue;
                    }
                    r.daily = Some(x.clone());
                } else {
                    let (s, e) = parse_episode(x).expect("label");
                    r.season = Some(s);
                    r.episode = e;
                    let words = head[k + 1..].join(" ");
                    r.special = (!words.is_empty()).then_some(words);
                }
                k
            }
            None => head.len(),
        };
        let mut nm = &head[..name_end];
        if nm.len() > 1 && LOCALES.contains(&nm[nm.len() - 1].as_str()) {
            r.locale = Some(nm[nm.len() - 1].clone());
            nm = &nm[..nm.len() - 1];
        }
        let (name, aka) = match nm.iter().position(|x| x == "AKA") {
            Some(k) if k > 0 && k + 1 < nm.len() => {
                (nm[..k].join(" "), Some(nm[k + 1..].join(" ")))
            }
            _ => (nm.join(" "), None),
        };
        if name.is_empty() {
            return Err(bad("no title".into()));
        }
        r.name = name;
        r.aka = aka;
        r.year = toks[i].parse().expect("year");
        r.tag = tag;
        return Ok(r);
    }
    Err(bad(last_err.unwrap_or_else(|| {
        "no year (after S##E## for series) found".into()
    })))
}

/// Matches a preset (multi-word) at `t[i..]`, comparing as in file names
/// (punctuation dropped), so `Directors Cut` reads as `Director's Cut`.
fn preset_at(t: &[String], i: usize, list: &[&str]) -> Option<(String, usize)> {
    for p in list {
        let words: Vec<&str> = p.split(' ').collect();
        let n = words.len();
        if i + n <= t.len()
            && t[i..i + n]
                .iter()
                .zip(&words)
                .all(|(a, b)| dotted(a) == dotted(b))
        {
            return Some((p.to_string(), n));
        }
    }
    None
}

/// `… <last>` (up to three words before it) at `t[i..]`.
fn words_up_to(t: &[String], i: usize, last: &str) -> Option<(String, usize)> {
    let k = t[i..].iter().take(4).position(|x| x == last)?;
    let span = &t[i..=i + k];
    let fieldish =
        |x: &str| is_type(x) || is_resolution(x) || REGIONS.contains(&x) || x == "Hybrid";
    (k >= 1 && !span.iter().any(|x| fieldish(x))).then(|| (span.join(" "), k + 1))
}

/// Parses `[Cut] [Hybrid] [Ratio] [REPACK] [Edition] [Region] [3D] [SOURCE] [TYPE] Resolution [HDR] [VCodec] [ACodec Channels [Object]]`.
fn parse_tail(t: &[String]) -> Result<ReleaseName, String> {
    let mut r = ReleaseName::default();
    let mut i = 0;
    let at = |i: usize| t.get(i).map(String::as_str);
    if let Some((c, n)) = preset_at(t, i, CUTS).or_else(|| words_up_to(t, i, "Cut")) {
        r.cut = Some(c);
        i += n;
    }
    if at(i) == Some("Open") && at(i + 1) == Some("Matte") {
        r.ratio = Some("Open Matte".into());
        i += 2;
    } else if let Some(x) = at(i).filter(|x| matches!(*x, "IMAX" | "MAR")) {
        r.ratio = Some(x.into());
        i += 1;
    }
    if at(i) == Some("Hybrid") {
        r.hybrid = true;
        i += 1;
        // pages/33's own example writes "Hybrid Open Matte" (the template
        // puts Ratio first): both orders read.
        if r.ratio.is_none() {
            if at(i) == Some("Open") && at(i + 1) == Some("Matte") {
                r.ratio = Some("Open Matte".into());
                i += 2;
            } else if let Some(x) = at(i).filter(|x| matches!(*x, "IMAX" | "MAR")) {
                r.ratio = Some(x.into());
                i += 1;
            }
        }
    }
    if let Some(x) = at(i).filter(|x| REPACKS.contains(x)) {
        r.repack = Some(x.into());
        i += 1;
    }
    let mut ed = Vec::new();
    while ed.len() < 3 {
        match preset_at(t, i, EDITIONS).or_else(|| words_up_to(t, i, "Edition")) {
            Some((e, n)) => {
                ed.push(e);
                i += n;
            }
            None => break,
        }
    }
    if !ed.is_empty() {
        r.edition = Some(ed.join(" "));
    }
    if let Some(x) = at(i).filter(|x| REGIONS.contains(x)) {
        r.region = Some(x.into());
        i += 1;
    }
    if at(i) == Some("3D") && at(i + 1) != Some("Blu-ray") {
        r.three_d = true;
        i += 1;
    }
    match (at(i), at(i + 1)) {
        (Some(a @ ("UHD" | "3D")), Some("Blu-ray")) => {
            r.source = Some(format!("{a} Blu-ray"));
            i += 2;
        }
        (Some(x @ ("Blu-ray" | "HDTV" | "UHDTV")), _) => {
            r.source = Some(x.into());
            i += 1;
        }
        (Some(x), _) if !is_type(x) && !is_resolution(x) && is_source(x) => {
            r.source = Some(x.into());
            i += 1;
        }
        _ => {}
    }
    let no_type = matches!(r.form(), Form::DiscImage | Form::Broadcast);
    match at(i) {
        Some(x) if is_type(x) => {
            r.kind = x.into();
            i += 1;
        }
        Some(x) if !(no_type && is_resolution(x)) => {
            return Err(format!(
                "expected TYPE (BDRemux/BDRip/WEB-DL/WEBRip/HDDVDRemux/HDDVDRip), got '{x}'"
            ));
        }
        None => return Err("missing TYPE".into()),
        _ => {}
    }
    match at(i) {
        Some(x) if is_resolution(x) => {
            r.resolution = x.into();
            i += 1;
        }
        other => return Err(format!("expected resolution after TYPE, got {other:?}")),
    }
    let mut hdr = Vec::new();
    while let Some(x) = at(i).filter(|x| HDR_TOKENS.contains(x)) {
        hdr.push(x.to_string());
        i += 1;
    }
    if !hdr.is_empty() {
        r.hdr = Some(hdr.join(" "));
    }
    if let Some(x) = at(i).filter(|x| VCODECS.contains(x)) {
        r.vcodec = Some(x.into());
        i += 1;
    }
    let codec = match (at(i), at(i + 1)) {
        (Some(a), Some(b))
            if ACODECS
                .iter()
                .any(|c| c.strip_prefix(a).and_then(|r| r.strip_prefix(' ')) == Some(b)) =>
        {
            i += 2;
            Some(format!("{a} {b}"))
        }
        (Some(x), _) if ACODECS.contains(&x) || LEGACY_ACODECS.contains(&x) => {
            i += 1;
            Some(x.to_string())
        }
        _ => None,
    };
    if let Some(codec) = codec {
        let ch = at(i)
            .filter(|x| is_channels(x))
            .ok_or("ACodec without channels")?
            .to_string();
        i += 1;
        let object = at(i).filter(|x| OBJECTS.contains(x)).map(|x| {
            i += 1;
            x.to_string()
        });
        r.audio = Some(AudioField {
            codec,
            channels: ch,
            object,
        });
    }
    if i != t.len() {
        return Err(format!("unexpected '{}'", t[i..].join(" ")));
    }
    Ok(r)
}

/// A naming finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameFinding {
    pub error: bool,
    pub message: String,
    /// The naming field it concerns (`kind`, `resolution`, …), when one.
    #[serde(default)]
    pub field: Option<String>,
}

fn err(field: &str, message: String) -> NameFinding {
    NameFinding {
        error: true,
        message,
        field: (!field.is_empty()).then(|| field.to_string()),
    }
}

/// Checks a release name string against pages/33 (including the "Часті
/// помилки" list and the allowed values).
pub fn check(s: &str) -> Vec<NameFinding> {
    let mut v: Vec<NameFinding> = Vec::new();
    let toks: Vec<&str> = s.split(' ').collect();
    if toks.iter().any(|t| t.starts_with('-') && t.len() > 1) {
        v.push(err(
            "tag",
            "a space before the tag: the tag is joined with a hyphen and no space".into(),
        ));
    }
    if s.ends_with('-') {
        v.push(err("tag", "a hyphen with no tag after it".into()));
    }
    for w in toks.windows(2) {
        if is_year(w[0]) && parse_episode(w[1]).is_some() {
            v.push(err(
                "year",
                format!(
                    "year before the season number ('{} {}'): the year goes after S##E##",
                    w[0], w[1]
                ),
            ));
        }
        if is_resolution(w[0]) && (is_type(w[1]) || w[1] == "BluRay") {
            v.push(err(
                "kind",
                format!("'{} {}': TYPE comes before the resolution", w[0], w[1]),
            ));
        }
    }
    if toks
        .iter()
        .any(|t| matches!(*t, "BluRay" | "REMUX" | "Remux"))
    {
        v.push(err(
            "kind",
            "'BluRay'/'REMUX' are not TYPE values: use BDRemux / BDRip".into(),
        ));
    }
    if s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
        v.push(err(
            "title",
            "a localized (Cyrillic) title: use the international title from IMDb".into(),
        ));
    }
    match ReleaseName::parse(s) {
        Ok(r) => {
            v.extend(check_fields(&r));
            if !same_order(&r, s) && !s.ends_with('-') {
                v.push(err(
                    "",
                    format!("not in canonical form: expected '{}'", r.release()),
                ));
            }
        }
        Err(e) => {
            if v.is_empty() {
                v.push(err("", e.to_string()));
            }
        }
    }
    v
}

/// `s` is `r` in the canonical order (Hybrid before the Ratio), or with
/// only the Ratio before Hybrid (as pages/33's template writes it).
fn same_order(r: &ReleaseName, s: &str) -> bool {
    let c = r.release();
    if c == s {
        return true;
    }
    match &r.ratio {
        Some(ratio) if r.hybrid => {
            c.replacen(&format!(" Hybrid {ratio}"), &format!(" {ratio} Hybrid"), 1) == s
        }
        _ => false,
    }
}

/// The value rules of pages/33 on parsed fields: allowed values per
/// field and per release type, and the fields a type needs or forbids.
pub fn check_fields(r: &ReleaseName) -> Vec<NameFinding> {
    let mut v = Vec::new();
    let form = r.form();
    if LEGACY_TYPES.contains(&r.kind.as_str()) {
        v.push(err(
            "kind",
            format!(
                "'{}' is not a TYPE: the tracker has no DVD types (HD DVD: HDDVDRemux / HDDVDRip)",
                r.kind
            ),
        ));
    }
    if r.kind.is_empty() && !matches!(form, Form::DiscImage | Form::Broadcast) {
        v.push(err(
            "kind",
            "TYPE is missing: only disc images and HDTV go without one".into(),
        ));
    }
    if LEGACY_RESOLUTIONS.contains(&r.resolution.as_str()) {
        v.push(err(
            "resolution",
            format!(
                "{} is not accepted: the resolution is 1080i, 1080p, 2160p or 4320p",
                r.resolution
            ),
        ));
    }
    if let Some(h) = &r.hdr
        && !HDR_VALUES.contains(&h.as_str())
    {
        v.push(err(
            "hdr",
            format!(
                "HDR '{h}' is not on the list: HDR, HDR10+, DV, DV HDR, DV HDR10+, HLG or PQ10"
            ),
        ));
    }
    if let Some(c) = &r.vcodec
        && form != Form::Unknown
        && !form.vcodecs().contains(&c.as_str())
    {
        v.push(err(
            "vcodec",
            format!(
                "VCodec '{c}' is not used for {}: {}",
                type_words(r),
                form.vcodecs().join(", ")
            ),
        ));
    }
    match (form, r.source.as_deref()) {
        (Form::Remux | Form::Rip, Some(x)) => v.push(err(
            "source",
            format!("SOURCE '{x}' is for WEB releases only: remuxes and rips have none"),
        )),
        (Form::WebDl | Form::WebRip, Some(x))
            if DISC_SOURCES.contains(&x) || BROADCAST_SOURCES.contains(&x) =>
        {
            v.push(err(
                "source",
                format!("SOURCE '{x}' is for disc images or broadcasts, not WEB releases"),
            ))
        }
        _ => {}
    }
    match (form, &r.region) {
        (Form::WebDl | Form::WebRip | Form::Broadcast, Some(x)) => v.push(err(
            "region",
            format!("Region '{x}' is not used for WEB-DL, WEBRip or HDTV"),
        )),
        (Form::DiscImage, None) => v.push(err(
            "region",
            "Region is required for disc images (three-letter country code)".into(),
        )),
        _ => {}
    }
    if let Some(a) = &r.audio {
        if LEGACY_ACODECS.contains(&a.codec.as_str()) {
            v.push(err(
                "acodec",
                format!("ACodec '{}' is written LPCM", a.codec),
            ));
        }
        if !CHANNELS.contains(&a.channels.as_str()) {
            v.push(err(
                "channels",
                format!(
                    "Channels '{}' is not on the list: {}",
                    a.channels,
                    CHANNELS.join(", ")
                ),
            ));
        }
        if !form.audio_always() && !a.is_lossless() && !a.is_atmos() {
            v.push(err(
                "acodec",
                format!(
                    "audio field '{} {}' without lossless or Atmos: plain lossy dubs get no audio field",
                    a.codec, a.channels
                ),
            ));
        }
    }
    if let Some(sp) = &r.special {
        let form_ok = r.season == Some(0)
            || r.episode == Some(0)
            || (r.episode.is_none() && matches!(sp.as_str(), "Extras" | "OVA"));
        if !form_ok {
            v.push(err(
                "episode",
                format!(
                    "'{sp}' after the season: only specials (S00E##, S##E00), S## Extras, S## OVA and S00 <name> carry words there"
                ),
            ));
        }
    }
    if r.three_d && r.source.as_deref() == Some("3D Blu-ray") {
        v.push(err(
            "three_d",
            "3D twice: the source '3D Blu-ray' already says it".into(),
        ));
    }
    v
}

fn type_words(r: &ReleaseName) -> String {
    match r.form() {
        Form::DiscImage => "disc images".into(),
        Form::Broadcast => "HDTV".into(),
        _ => r.kind.clone(),
    }
}

// ---------------------------------------------------------------- guesses

/// Which order a base file name was read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameOrder {
    /// The pages/33 order (parsed strictly).
    #[default]
    Utp,
    /// A foreign or scene order (`1080p.BluRay.REMUX`), read leniently.
    Scene,
}

/// What a base file name says, field by field (suggestions; nothing is
/// required).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NameGuess {
    pub order: NameOrder,
    pub name: Option<String>,
    pub aka: Option<String>,
    pub locale: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub daily: Option<String>,
    pub special: Option<String>,
    /// Scene names: the episode's title after `S01E01`.
    pub episode_name: Option<String>,
    pub year: Option<u32>,
    pub cut: Option<String>,
    pub ratio: Option<String>,
    pub hybrid: bool,
    pub repack: Option<String>,
    pub edition: Option<String>,
    pub region: Option<String>,
    pub three_d: bool,
    pub source: Option<String>,
    /// A type choice ([`TYPE_CHOICES`]).
    pub kind: Option<String>,
    pub resolution: Option<String>,
    pub hdr: Option<String>,
    pub vcodec: Option<String>,
    /// The base's tag (another releaser's: never used as ours).
    pub tag: Option<String>,
    /// How the type was read (`"1080p BluRay REMUX" → BDRemux`).
    pub kind_reason: Option<String>,
}

impl NameGuess {
    fn from_release(r: ReleaseName) -> Self {
        NameGuess {
            order: NameOrder::Utp,
            kind: Some(r.type_choice()).filter(|k| !k.is_empty()),
            name: Some(r.name),
            aka: r.aka,
            locale: r.locale,
            season: r.season,
            episode: r.episode,
            daily: r.daily,
            special: r.special,
            episode_name: None,
            year: Some(r.year),
            cut: r.cut,
            ratio: r.ratio,
            hybrid: r.hybrid,
            repack: r.repack,
            edition: r.edition,
            region: r.region,
            three_d: r.three_d,
            source: r.source,
            resolution: Some(r.resolution),
            hdr: r.hdr,
            vcodec: r.vcodec,
            tag: r.tag,
            kind_reason: None,
        }
    }
}

/// Reads a base file name: the pages/33 order first, else the foreign /
/// scene order (`Show.S05E03.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GRP`).
pub fn guess(file_name: &str) -> NameGuess {
    if let Ok(r) = ReleaseName::parse_file_name(file_name) {
        return NameGuess::from_release(r);
    }
    let stem = strip_ext(file_name);
    if let Ok(r) = ReleaseName::parse(stem) {
        return NameGuess::from_release(r);
    }
    guess_scene(stem)
}

fn is_tech(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    is_resolution(u)
        || matches!(
            l.as_str(),
            "4k" | "uhd"
                | "bluray"
                | "blu-ray"
                | "bdrip"
                | "brrip"
                | "bdremux"
                | "remux"
                | "web"
                | "web-dl"
                | "webdl"
                | "webrip"
                | "web-rip"
                | "hdtv"
                | "uhdtv"
                | "hddvd"
                | "hd-dvd"
                | "hddvdrip"
                | "hddvdremux"
                | "x264"
                | "x265"
                | "h264"
                | "h265"
                | "h.264"
                | "h.265"
                | "avc"
                | "hevc"
                | "vc-1"
                | "vc1"
                | "mpeg2"
                | "mpeg-2"
                | "vp9"
                | "av1"
                | "dv"
                | "dovi"
                | "hdr"
                | "hdr10"
                | "hdr10+"
                | "hdr10plus"
                | "hlg"
                | "pq10"
                | "sdr"
                | "repack"
                | "repack2"
                | "proper"
                | "proper2"
                | "rerip"
                | "rerip2"
                | "hybrid"
                | "imax"
                | "complete"
                | "bd25"
                | "bd50"
                | "bd66"
                | "bd100"
        )
        || is_type(u)
}

fn scene_tokens(stem: &str) -> Vec<String> {
    let norm: String = stem
        .chars()
        .map(|c| if c == '_' || c == ' ' { '.' } else { c })
        .collect();
    let mut out = Vec::new();
    for t in dot_tokens(&norm) {
        if t.is_empty() {
            continue;
        }
        // `DDP5.1` / `AAC2.0`: split a codec glued to its channels.
        let split = t
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|(i, _)| i)
            .filter(|&i| i > 0 && is_channels(&t[i..]));
        match split {
            Some(i) => {
                out.push(t[..i].to_string());
                out.push(t[i..].to_string());
            }
            None => out.push(t),
        }
    }
    out
}

fn guess_scene(stem: &str) -> NameGuess {
    let mut g = NameGuess {
        order: NameOrder::Scene,
        ..Default::default()
    };
    let mut toks = scene_tokens(stem);
    // The tag: `x264-GROUP` at the end.
    if let Some(last) = toks.last().cloned()
        && let Some(i) = last.rfind('-')
    {
        let (head, tag) = (&last[..i], &last[i + 1..]);
        let low = last.to_ascii_lowercase();
        if !head.is_empty()
            && !tag.is_empty()
            && !matches!(low.as_str(), "web-dl" | "web-rip" | "blu-ray" | "hd-dvd")
            && tag.chars().all(|c| c.is_alphanumeric())
        {
            g.tag = Some(tag.to_string());
            *toks.last_mut().expect("last") = head.to_string();
        }
    }
    let n = toks.len();
    let ep_at = toks
        .iter()
        .position(|t| parse_episode(&t.to_ascii_uppercase()).is_some() || is_daily(t));
    let tech_at = toks
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, t)| is_tech(t))
        .map(|(i, _)| i)
        .unwrap_or(n);
    let stop = ep_at.unwrap_or(n).min(tech_at);
    let year_at = (1..stop).rev().find(|&i| is_year(&toks[i]));
    let name_end = year_at.unwrap_or(stop).min(stop);
    // Nothing that looks like a release name: no title guess either.
    let bare = year_at.is_none() && ep_at.is_none() && tech_at == n;
    if name_end > 0 && !bare {
        let words = &toks[..name_end];
        let (name, aka) = match words.iter().position(|x| x == "AKA") {
            Some(k) if k > 0 && k + 1 < words.len() => {
                (words[..k].join(" "), Some(words[k + 1..].join(" ")))
            }
            _ => (words.join(" "), None),
        };
        g.name = Some(name);
        g.aka = aka;
    }
    if let Some(y) = year_at {
        g.year = toks[y].parse().ok();
    }
    if let Some(k) = ep_at {
        let t = toks[k].to_ascii_uppercase();
        if is_daily(&toks[k]) {
            g.daily = Some(toks[k].clone());
        } else if let Some((s, e)) = parse_episode(&t) {
            g.season = Some(s);
            g.episode = e;
        }
        // A year after the label (the pages/33 place).
        let mut j = k + 1;
        if g.year.is_none() && toks.get(j).is_some_and(|y| is_year(y)) {
            g.year = toks[j].parse().ok();
            j += 1;
        }
        if j < tech_at {
            let words = toks[j..tech_at].join(" ");
            let special = g.season == Some(0)
                || g.episode == Some(0)
                || matches!(words.as_str(), "Extras" | "OVA");
            if special {
                g.special = Some(words);
            } else {
                g.episode_name = Some(words);
            }
        }
    }
    // The technical part, in any order.
    let (mut bluray, mut remux, mut web, mut webrip, mut hdtv, mut hddvd, mut disc) =
        (false, false, false, false, false, false, false);
    let mut uhd = false;
    let mut encoder = None::<&str>;
    let mut hdr_parts: Vec<&str> = Vec::new();
    let mut i = tech_at.min(n);
    let start = i;
    while i < n {
        let t = toks[i].as_str();
        let l = t.to_ascii_lowercase();
        match l.as_str() {
            "2160p" | "4k" => g.resolution = Some("2160p".into()),
            "uhd" => uhd = true,
            "bluray" | "blu-ray" | "bd" => bluray = true,
            "bdrip" | "brrip" => {
                bluray = true;
                encoder = encoder.or(Some("rip"));
            }
            "bdremux" => {
                bluray = true;
                remux = true;
            }
            "remux" => remux = true,
            "web-dl" | "webdl" | "web" => web = true,
            "webrip" | "web-rip" => webrip = true,
            "hdtv" => hdtv = true,
            "uhdtv" => {
                hdtv = true;
                uhd = true;
            }
            "hddvd" | "hd-dvd" => hddvd = true,
            "hddvdrip" => {
                hddvd = true;
                encoder = encoder.or(Some("rip"));
            }
            "hddvdremux" => {
                hddvd = true;
                remux = true;
            }
            "complete" | "bd25" | "bd50" | "bd66" | "bd100" => disc = true,
            "x264" => {
                encoder = Some("x264");
                g.vcodec = Some("x264".into());
            }
            "x265" => {
                encoder = Some("x265");
                g.vcodec = Some("x265".into());
            }
            "h264" | "h.264" => g.vcodec = Some("H.264".into()),
            "h265" | "h.265" => g.vcodec = Some("H.265".into()),
            "avc" => g.vcodec = Some("AVC".into()),
            "hevc" => g.vcodec = Some("HEVC".into()),
            "vc-1" | "vc1" => g.vcodec = Some("VC-1".into()),
            "mpeg2" | "mpeg-2" => g.vcodec = Some("MPEG-2".into()),
            "vp9" => g.vcodec = Some("VP9".into()),
            "dv" | "dovi" => hdr_parts.push("DV"),
            "hdr" | "hdr10" => hdr_parts.push("HDR"),
            "hdr10+" | "hdr10plus" => hdr_parts.push("HDR10+"),
            "hlg" => hdr_parts.push("HLG"),
            "pq10" => hdr_parts.push("PQ10"),
            "repack" | "repack2" | "proper" | "proper2" | "rerip" | "rerip2" => {
                g.repack = REPACKS
                    .iter()
                    .find(|x| x.eq_ignore_ascii_case(t))
                    .map(|x| x.to_string());
            }
            "hybrid" => g.hybrid = true,
            "imax" => g.ratio = Some("IMAX".into()),
            "3d" => g.three_d = true,
            _ if is_resolution(&l) => g.resolution = Some(l.clone()),
            _ if is_type(t) => {
                g.kind = Some(t.to_string());
            }
            _ if SOURCES.contains(&t) => g.source = Some(t.to_string()),
            _ => {}
        }
        i += 1;
    }
    // Words around the technical part that name a version.
    let all: Vec<String> = toks.iter().map(|t| t.to_ascii_lowercase()).collect();
    let has = |w: &str| all.iter().any(|x| x == w);
    let pair = |a: &str, b: &str| all.windows(2).any(|w| w[0] == a && w[1] == b);
    if pair("open", "matte") {
        g.ratio = Some("Open Matte".into());
    }
    g.cut = if pair("directors", "cut") || pair("director's", "cut") || has("dc") {
        Some("Director's Cut".into())
    } else if pair("extended", "cut") || has("extended") {
        Some("Extended Cut".into())
    } else if pair("final", "cut") {
        Some("Final Cut".into())
    } else if pair("theatrical", "cut") || has("theatrical") {
        Some("Theatrical Cut".into())
    } else if pair("special", "edition") {
        Some("Special Edition".into())
    } else if has("unrated") {
        Some("Unrated".into())
    } else if has("uncut") {
        Some("Uncut".into())
    } else {
        None
    };
    g.edition = if has("remastered") {
        Some("Remastered".into())
    } else if has("restored") {
        Some("Restored".into())
    } else if has("criterion") {
        Some("Criterion".into())
    } else {
        None
    };
    if g.resolution.is_none() && uhd {
        g.resolution = Some("2160p".into());
    }
    hdr_parts.dedup();
    g.hdr = match (
        hdr_parts.contains(&"DV"),
        hdr_parts.contains(&"HDR10+"),
        hdr_parts.contains(&"HDR"),
    ) {
        (true, true, _) => Some("DV HDR10+".into()),
        (true, false, true) => Some("DV HDR".into()),
        (true, false, false) => Some("DV".into()),
        (false, true, _) => Some("HDR10+".into()),
        (false, false, true) => Some("HDR".into()),
        _ => hdr_parts.first().map(|x| x.to_string()),
    };
    let words = toks[start.min(n)..]
        .iter()
        .filter(|t| {
            let l = t.to_ascii_lowercase();
            matches!(
                l.as_str(),
                "bluray"
                    | "blu-ray"
                    | "remux"
                    | "web"
                    | "web-dl"
                    | "webdl"
                    | "webrip"
                    | "hdtv"
                    | "uhd"
                    | "x264"
                    | "x265"
                    | "bdrip"
                    | "complete"
            ) || is_resolution(&l)
        })
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let rip = matches!(encoder, Some("x264" | "x265" | "rip"));
    let (kind, why) = if g.kind.is_some() {
        (g.kind.clone(), format!("'{}' in the base file name", words))
    } else if disc {
        (
            Some(DISC_IMAGE.to_string()),
            format!("'{words}': a full disc"),
        )
    } else if hddvd && remux {
        (Some("HDDVDRemux".into()), format!("'{words}' → HDDVDRemux"))
    } else if hddvd {
        (Some("HDDVDRip".into()), format!("'{words}' → HDDVDRip"))
    } else if bluray && remux || remux {
        (Some("BDRemux".into()), format!("'{words}' → BDRemux"))
    } else if bluray && rip {
        (
            Some("BDRip".into()),
            format!("'{words}' → BDRip (re-encoded)"),
        )
    } else if webrip || web && matches!(encoder, Some("x264" | "x265")) {
        (Some("WEBRip".into()), format!("'{words}' → WEBRip"))
    } else if web {
        (Some("WEB-DL".into()), format!("'{words}' → WEB-DL"))
    } else if hdtv {
        (Some(BROADCAST.to_string()), format!("'{words}' → HDTV"))
    } else {
        (None, String::new())
    };
    g.kind = kind;
    if g.kind.is_some() {
        g.kind_reason = Some(why);
    }
    match g.kind.as_deref() {
        Some(DISC_IMAGE) => {
            g.source = Some(
                if g.three_d {
                    "3D Blu-ray"
                } else if uhd || g.resolution.as_deref() == Some("2160p") {
                    "UHD Blu-ray"
                } else {
                    "Blu-ray"
                }
                .into(),
            );
            g.three_d = false;
        }
        Some(BROADCAST) => {
            g.source = Some(if uhd { "UHDTV" } else { "HDTV" }.into());
        }
        Some("WEB-DL" | "WEBRip") => {}
        _ => g.source = None,
    }
    g
}

/// Which naming fields apply to a release type, with the reason when a
/// field is hidden or required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRule {
    pub field: &'static str,
    /// Shown on the form.
    pub shown: bool,
    pub required: bool,
    /// Why it is hidden, optional or required.
    pub reason: String,
    /// The allowed values (closed lists) or presets (open lists).
    pub values: Vec<String>,
    /// Free text allowed besides the values (combo box).
    pub open: bool,
}

fn rule(
    field: &'static str,
    shown: bool,
    required: bool,
    reason: &str,
    values: &[&str],
    open: bool,
) -> FieldRule {
    FieldRule {
        field,
        shown,
        required,
        reason: reason.into(),
        values: values.iter().map(|x| x.to_string()).collect(),
        open,
    }
}

/// The naming form for a release type (a [`TYPE_CHOICES`] value; empty:
/// not chosen yet). The audio field's need depends on the track, so it is
/// decided by the caller ([`audio_needed`]).
pub fn field_rules(type_choice: &str) -> Vec<FieldRule> {
    let form = Form::of(type_choice, None);
    let web = matches!(form, Form::WebDl | Form::WebRip);
    let tname = if type_choice.is_empty() {
        "this type".to_string()
    } else {
        type_choice.to_string()
    };
    let mut v = vec![
        rule(
            "title",
            true,
            true,
            "IMDb international title, punctuation kept (dots only in the file name)",
            &[],
            true,
        ),
        rule(
            "aka",
            true,
            false,
            "only if the original title differs; written after AKA",
            &[],
            true,
        ),
        rule(
            "locale",
            true,
            false,
            "only to tell apart a release with the same name and year (country of first certification)",
            LOCALES,
            true,
        ),
        rule(
            "episode",
            true,
            false,
            "series: S##E##, S##, a daily date, a special, Extras or OVA; the year goes after it",
            EPISODE_FORMS,
            false,
        ),
        rule("year", true, true, "IMDb year", &[], false),
        rule(
            "cut",
            true,
            false,
            "empty = theatrical; write Theatrical Cut only when another version is on the tracker",
            CUTS,
            true,
        ),
        rule(
            "ratio",
            true,
            false,
            "empty = original aspect ratio (OAR)",
            RATIOS,
            false,
        ),
        rule(
            "hybrid",
            true,
            false,
            "when a main stream is built from two or more sources",
            &[],
            false,
        ),
        rule(
            "repack",
            true,
            false,
            "REPACK: a re-release of the same release; PROPER: fixes someone else's; RERip: a new encode from the same source",
            REPACKS,
            false,
        ),
        rule(
            "edition",
            true,
            false,
            "when the edition changes picture or sound; for discs also the publisher",
            EDITIONS,
            true,
        ),
    ];
    v.push(match form {
        Form::DiscImage => rule(
            "region",
            true,
            true,
            "always for disc images (three-letter country code)",
            REGIONS,
            false,
        ),
        Form::WebDl | Form::WebRip | Form::Broadcast => rule(
            "region",
            false,
            false,
            &format!("Region is not used for {tname}"),
            REGIONS,
            false,
        ),
        _ => rule(
            "region",
            true,
            false,
            "optional for remuxes and rips: only to show which edition, usually with the publisher",
            REGIONS,
            false,
        ),
    });
    v.push(rule(
        "three_d",
        true,
        false,
        "stereoscopic releases",
        &[],
        false,
    ));
    v.push(match form {
        Form::DiscImage => rule(
            "source",
            true,
            true,
            "disc images: which Blu-ray",
            DISC_SOURCES,
            false,
        ),
        Form::Broadcast => rule(
            "source",
            true,
            true,
            "broadcasts: HDTV or UHDTV",
            BROADCAST_SOURCES,
            false,
        ),
        _ if web => rule(
            "source",
            true,
            false,
            "the streaming service's abbreviation (optional)",
            SOURCES,
            true,
        ),
        Form::Unknown => rule(
            "source",
            false,
            false,
            "choose the release type first",
            &[],
            false,
        ),
        _ => rule(
            "source",
            false,
            false,
            &format!("Source is not used for {tname}: remuxes and rips have none"),
            &[],
            false,
        ),
    });
    v.push(rule(
        "kind",
        true,
        true,
        "no DVD types; disc images and HDTV have no TYPE (their SOURCE says it)",
        TYPE_CHOICES,
        false,
    ));
    v.push(rule(
        "resolution",
        true,
        true,
        "1080i, 1080p, 2160p or 4320p (720p and below are not accepted)",
        RESOLUTIONS,
        false,
    ));
    v.push(rule("hdr", true, false, "empty = SDR", HDR_VALUES, false));
    v.push(rule(
        "vcodec",
        true,
        false,
        &match form {
            Form::Unknown => "choose the release type first".to_string(),
            _ => format!("for {tname}: {}", form.vcodecs().join(", ")),
        },
        form.vcodecs(),
        false,
    ));
    v
}

/// Whether the name carries the audio field for this best Ukrainian track
/// and release type, and why.
pub fn audio_needed(form: Form, a: Option<&AudioField>) -> (bool, String) {
    match a {
        None => (false, "no Ukrainian audio track to describe".into()),
        Some(a) if form.audio_always() => (
            true,
            format!(
                "disc images always carry the audio field ({} {})",
                a.codec, a.channels
            ),
        ),
        Some(a) if a.is_lossless() || a.is_atmos() => (
            true,
            format!(
                "the best Ukrainian track is {}{}",
                if a.is_lossless() {
                    "lossless"
                } else {
                    "object audio"
                },
                if a.is_lossless() && a.is_atmos() {
                    " with Atmos"
                } else {
                    ""
                }
            ),
        ),
        Some(a) => (
            false,
            format!(
                "not needed: the best Ukrainian track is {} {} (neither lossless nor Atmos)",
                a.codec, a.channels
            ),
        ),
    }
}

/// The ACodec value for a title format (pages/40 → pages/33): `AC-3` →
/// `DD`, `E-AC-3 JOC` → `DD+` + Atmos, `PCM` → `LPCM` …
pub fn acodec_of(title_format: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match title_format {
        "AC-3" => ("DD", None),
        "E-AC-3" => ("DD+", None),
        "E-AC-3 JOC" => ("DD+", Some("Atmos")),
        "TrueHD" => ("TrueHD", None),
        "TrueHD Atmos" => ("TrueHD", Some("Atmos")),
        "DTS" => ("DTS", None),
        "DTS-ES" => ("DTS-ES", None),
        "DTS-HD HRA" => ("DTS-HD HRA", None),
        "DTS-HD MA" => ("DTS-HD MA", None),
        "DTS:X" => ("DTS:X", None),
        "PCM" | "LPCM" => ("LPCM", None),
        "FLAC" => ("FLAC", None),
        "ALAC" => ("ALAC", None),
        "AAC" | "HE-AAC" => ("AAC", None),
        "Opus" => ("Opus", None),
        _ => return None,
    })
}
