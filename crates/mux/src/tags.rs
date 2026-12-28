//! Global tags with database IDs (TMDB / IMDB / TVDB), written only from
//! IDs the user put in the project settings. No network access. And the
//! Matroska tags XML read from a file and written back, with
//! the junk-tag check.
//!
//! The XML follows the Matroska tagging conventions (as written by
//! mkvtoolnix, Squash `globaltags`, Sonarr/Radarr):
//! `IMDB` = `tt1234567`, `TMDB` = `movie/123` or `tv/123`, `TVDB2` =
//! `series/123` (or `movies/123`). Series IDs target the collection
//! (TargetTypeValue 70); film IDs the movie (50).

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tools::{ToolId, Tools};

use crate::MuxError;

/// User-supplied database IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalIds {
    /// `tt1234567`.
    pub imdb: Option<String>,
    /// A bare number, or `movie/N` / `tv/N`.
    pub tmdb: Option<String>,
    /// A bare number, or `series/N` / `movies/N`.
    pub tvdb: Option<String>,
}

impl GlobalIds {
    pub fn is_empty(&self) -> bool {
        self.imdb.is_none() && self.tmdb.is_none() && self.tvdb.is_none()
    }

    /// The IDs a file's global tags carry (`IMDB`, `TMDB`, `TVDB2` or
    /// `TVDB`), each only when it is a valid value.
    pub fn from_tags(groups: &[TagGroup]) -> Self {
        let find = |names: &[&str]| -> Option<String> {
            groups
                .iter()
                .filter(|g| g.is_global())
                .flat_map(|g| g.simples.iter())
                .find(|t| names.contains(&t.name.as_str()) && !t.value.trim().is_empty())
                .map(|t| t.value.trim().to_string())
        };
        let ok = |ids: GlobalIds| ids.simple_tags(false).is_ok();
        let imdb = find(&["IMDB"]).filter(|v| {
            ok(GlobalIds {
                imdb: Some(v.clone()),
                ..Default::default()
            })
        });
        let tmdb = find(&["TMDB"]).filter(|v| {
            ok(GlobalIds {
                tmdb: Some(v.clone()),
                ..Default::default()
            })
        });
        let tvdb = find(&["TVDB2", "TVDB"]).filter(|v| {
            ok(GlobalIds {
                tvdb: Some(v.clone()),
                ..Default::default()
            })
        });
        GlobalIds { imdb, tmdb, tvdb }
    }

    /// The `(name, value)` pairs written, with bare numbers prefixed by the
    /// kind (`tv/` and `series/` for a series).
    pub fn simple_tags(&self, series: bool) -> Result<Vec<(&'static str, String)>, MuxError> {
        let mut v = Vec::new();
        if let Some(i) = self.imdb.as_deref().map(str::trim) {
            let ok =
                i.len() >= 9 && i.starts_with("tt") && i[2..].chars().all(|c| c.is_ascii_digit());
            if !ok {
                return Err(MuxError::Spec(format!(
                    "IMDB id must be tt<digits>, not '{i}'"
                )));
            }
            v.push(("IMDB", i.to_string()));
        }
        let pref = |val: &str, kinds: [&str; 2], default: &str, what: &str| {
            let val = val.trim();
            let (k, n) = match val.split_once('/') {
                Some((k, n)) => (k, n),
                None => (default, val),
            };
            if !kinds.contains(&k) || n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
                return Err(MuxError::Spec(format!(
                    "{what} id must be digits or {}/<digits>, not '{val}'",
                    kinds.join("|")
                )));
            }
            Ok(format!("{k}/{n}"))
        };
        if let Some(t) = &self.tmdb {
            let d = if series { "tv" } else { "movie" };
            v.push(("TMDB", pref(t, ["movie", "tv"], d, "TMDB")?));
        }
        if let Some(t) = &self.tvdb {
            let d = if series { "series" } else { "movies" };
            v.push(("TVDB2", pref(t, ["series", "movies"], d, "TVDB")?));
        }
        Ok(v)
    }

    /// The Matroska tags XML for `mkvmerge --global-tags`.
    pub fn to_xml(&self, series: bool) -> Result<String, MuxError> {
        let tags = self.simple_tags(series)?;
        let target = if series { 70 } else { 50 };
        let mut s = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE Tags SYSTEM \"matroskatags.dtd\">\n<Tags>\n  <Tag>\n",
        );
        s.push_str(&format!(
            "    <Targets>\n      <TargetTypeValue>{target}</TargetTypeValue>\n    </Targets>\n"
        ));
        for (n, val) in tags {
            s.push_str(&format!(
                "    <Simple>\n      <Name>{n}</Name>\n      <String>{}</String>\n    </Simple>\n",
                xml_escape(&val)
            ));
        }
        s.push_str("  </Tag>\n</Tags>\n");
        Ok(s)
    }
}

/// One `<Simple>` tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimpleTag {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub lang: Option<String>,
}

/// One `<Tag>`: its targets and simple tags.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TagGroup {
    pub target_type_value: Option<u32>,
    pub target_type: Option<String>,
    /// Empty for a global tag.
    pub track_uids: Vec<u64>,
    /// Targets a chapter, edition or attachment (kept by mkvmerge, not
    /// edited here).
    #[serde(default)]
    pub other_uids: bool,
    pub simples: Vec<SimpleTag>,
}

impl TagGroup {
    pub fn is_global(&self) -> bool {
        self.track_uids.is_empty() && !self.other_uids
    }
}

/// Statistics tags (`mkvpropedit --add-track-statistics-tags` rewrites
/// them after every mux).
pub fn is_statistics(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    matches!(
        n.as_str(),
        "BPS" | "DURATION" | "NUMBER_OF_FRAMES" | "NUMBER_OF_BYTES"
    ) || n.starts_with("_STATISTICS_")
}

/// A tag name a user may add: `[A-Z0-9_]+`.
pub fn valid_tag_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Why a tag is junk: a link or promo words in its value.
pub fn junk_reason(name: &str, value: &str) -> Option<String> {
    if is_statistics(name) {
        return None;
    }
    let v = value.to_lowercase();
    let link = v.contains("http://")
        || v.contains("https://")
        || v.contains("www.")
        || v.contains("t.me/")
        || v.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
            .any(|w| {
                let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '@' && c != '.');
                (w.starts_with('@') && w.len() > 2)
                    || w.rsplit_once('.').is_some_and(|(a, tld)| {
                        !a.is_empty()
                            && !a.chars().all(|c| c.is_ascii_digit() || c == '.')
                            && matches!(
                                tld,
                                "com"
                                    | "net"
                                    | "org"
                                    | "ru"
                                    | "ua"
                                    | "info"
                                    | "io"
                                    | "tv"
                                    | "me"
                                    | "cc"
                                    | "to"
                                    | "biz"
                                    | "club"
                                    | "online"
                                    | "site"
                                    | "xyz"
                                    | "pro"
                            )
                    })
            });
    if link {
        return Some("holds a link".into());
    }
    const PROMO: [&str; 16] = [
        "ripped by",
        "rip by",
        "visit",
        "join",
        "subscribe",
        "download",
        "torrent",
        "telegram",
        "our site",
        "наш сайт",
        "підпис",
        "подпис",
        "завантаж",
        "скачай",
        "заходь",
        "приєднуй",
    ];
    PROMO
        .iter()
        .find(|p| v.contains(*p))
        .map(|p| format!("promo words ('{p}')"))
}

fn first<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let a = s.find(&open)? + open.len();
    let e = s[a..].find(&close)? + a;
    Some(&s[a..e])
}

fn all<'a>(s: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(a) = rest.find(&open) {
        let body = &rest[a + open.len()..];
        let Some(e) = body.find(&close) else { break };
        out.push(&body[..e]);
        rest = &body[e + close.len()..];
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parses a Matroska tags XML (`mkvextract FILE tags OUT`). Nested
/// simple tags and binary values are not read.
pub fn parse_tags_xml(text: &str) -> Vec<TagGroup> {
    all(text, "Tag")
        .into_iter()
        .map(|t| {
            let targets = first(t, "Targets").unwrap_or("");
            let num = |k: &str| first(targets, k).and_then(|x| x.trim().parse::<u64>().ok());
            let simples = all(t, "Simple")
                .into_iter()
                .filter_map(|s| {
                    let name = unescape(first(s, "Name")?.trim());
                    let value = unescape(first(s, "String")?.trim());
                    Some(SimpleTag {
                        name,
                        value,
                        lang: first(s, "TagLanguage").map(|x| x.trim().to_string()),
                    })
                })
                .collect();
            TagGroup {
                target_type_value: num("TargetTypeValue").map(|x| x as u32),
                target_type: first(targets, "TargetType").map(|x| x.trim().to_string()),
                track_uids: all(targets, "TrackUID")
                    .into_iter()
                    .filter_map(|x| x.trim().parse().ok())
                    .collect(),
                other_uids: ["EditionUID", "ChapterUID", "AttachmentUID"]
                    .iter()
                    .any(|k| first(targets, k).is_some()),
                simples,
            }
        })
        .collect()
}

/// Writes tag groups as Matroska tags XML (`--global-tags` / `--tags`;
/// mkvmerge sets the track UID of a `--tags` file itself).
pub fn tags_xml(groups: &[TagGroup]) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE Tags SYSTEM \"matroskatags.dtd\">\n<Tags>\n",
    );
    for g in groups.iter().filter(|g| !g.simples.is_empty()) {
        s.push_str("  <Tag>\n    <Targets>\n");
        if let Some(v) = g.target_type_value {
            s.push_str(&format!("      <TargetTypeValue>{v}</TargetTypeValue>\n"));
        }
        if let Some(t) = &g.target_type {
            s.push_str(&format!(
                "      <TargetType>{}</TargetType>\n",
                xml_escape(t)
            ));
        }
        s.push_str("    </Targets>\n");
        for t in &g.simples {
            s.push_str(&format!(
                "    <Simple>\n      <Name>{}</Name>\n      <String>{}</String>\n",
                xml_escape(&t.name),
                xml_escape(&t.value)
            ));
            if let Some(l) = &t.lang {
                s.push_str(&format!(
                    "      <TagLanguage>{}</TagLanguage>\n",
                    xml_escape(l)
                ));
            }
            s.push_str("    </Simple>\n");
        }
        s.push_str("  </Tag>\n");
    }
    s.push_str("</Tags>\n");
    s
}

/// The tags of a Matroska file (`mkvextract FILE tags OUT`), written to
/// `tmp`; empty when it has none.
pub fn extract_tags(tools: &Tools, file: &Path, tmp: &Path) -> Result<Vec<TagGroup>, MuxError> {
    let _ = std::fs::remove_file(tmp);
    let o = tools
        .command(ToolId::Mkvextract)?
        .path_arg(file)
        .arg("tags")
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
    Ok(parse_tags_xml(&text))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_and_film_tags() {
        let ids = GlobalIds {
            imdb: Some("tt1234567".into()),
            tmdb: Some("12345".into()),
            tvdb: Some("series/67890".into()),
        };
        let x = ids.to_xml(true).unwrap();
        assert!(x.contains("<TargetTypeValue>70</TargetTypeValue>"));
        assert!(x.contains("<Name>IMDB</Name>\n      <String>tt1234567</String>"));
        assert!(x.contains("<String>tv/12345</String>"));
        assert!(x.contains("<Name>TVDB2</Name>\n      <String>series/67890</String>"));
        let f = GlobalIds {
            tmdb: Some("603".into()),
            ..Default::default()
        };
        let x = f.to_xml(false).unwrap();
        assert!(x.contains("<TargetTypeValue>50</TargetTypeValue>") && x.contains("movie/603"));
        assert!(!x.contains("IMDB"));
        for bad in [
            GlobalIds {
                imdb: Some("1234567".into()),
                ..Default::default()
            },
            GlobalIds {
                tmdb: Some("film/1".into()),
                ..Default::default()
            },
        ] {
            assert!(bad.to_xml(true).is_err());
        }
        assert!(GlobalIds::default().is_empty());
    }

    #[test]
    fn parses_and_writes_tags_xml() {
        let x = "<?xml version=\"1.0\"?>\n<Tags>\n<Tag><Targets><TargetTypeValue>50</TargetTypeValue></Targets>\
            <Simple><Name>TITLE</Name><String>S01E01 Rock &amp; Roll</String></Simple>\
            <Simple><Name>COMMENT</Name><String>Ripped by X, visit www.example.com</String><TagLanguage>eng</TagLanguage></Simple></Tag>\
            <Tag><Targets><TrackUID>123456</TrackUID></Targets><Simple><Name>BPS</Name><String>640000</String></Simple>\
            <Simple><Name>ENCODER</Name><String>x265</String></Simple></Tag>\
            <Tag><Targets><ChapterUID>9</ChapterUID></Targets><Simple><Name>TITLE</Name><String>Ch</String></Simple></Tag></Tags>";
        let g = parse_tags_xml(x);
        assert_eq!(g.len(), 3);
        assert!(g[0].is_global() && !g[1].is_global() && !g[2].is_global());
        assert_eq!(g[0].target_type_value, Some(50));
        assert_eq!(g[0].simples[0].value, "S01E01 Rock & Roll");
        assert_eq!(g[0].simples[1].lang.as_deref(), Some("eng"));
        assert_eq!(g[1].track_uids, vec![123456]);
        let back = parse_tags_xml(&tags_xml(&g[..2]));
        assert_eq!(back[0], g[0]);
        assert_eq!(back[1].simples, g[1].simples);
        assert!(back[1].track_uids.is_empty(), "mkvmerge sets the track UID");
        assert!(
            valid_tag_name("ENCODER_SETTINGS") && !valid_tag_name("encoder") && !valid_tag_name("")
        );
    }

    #[test]
    fn ids_from_a_files_tags() {
        let x = "<?xml version=\"1.0\"?><Tags>\
            <Tag><Targets><TargetTypeValue>70</TargetTypeValue></Targets>\
            <Simple><Name>IMDB</Name><String>tt1234567</String></Simple>\
            <Simple><Name>TMDB</Name><String>tv/12345</String></Simple>\
            <Simple><Name>TVDB</Name><String>not an id</String></Simple></Tag>\
            <Tag><Targets><TrackUID>1</TrackUID></Targets><Simple><Name>TVDB2</Name><String>series/1</String></Simple></Tag></Tags>";
        let ids = GlobalIds::from_tags(&parse_tags_xml(x));
        assert_eq!(ids.imdb.as_deref(), Some("tt1234567"));
        assert_eq!(ids.tmdb.as_deref(), Some("tv/12345"));
        // An invalid value and a track's tag are not taken.
        assert_eq!(ids.tvdb, None);
        assert!(GlobalIds::from_tags(&[]).is_empty());
    }

    #[test]
    fn statistics_tags_are_not_listed() {
        for n in [
            "BPS",
            "DURATION",
            "NUMBER_OF_FRAMES",
            "NUMBER_OF_BYTES",
            "_STATISTICS_TAGS",
            "_STATISTICS_WRITING_APP",
        ] {
            assert!(is_statistics(n), "{n}");
        }
        assert!(!is_statistics("TITLE") && !is_statistics("ENCODER"));
        assert!(junk_reason("BPS", "www.x.com").is_none());
    }

    #[test]
    fn junk_tags() {
        for (n, v) in [
            ("COMMENT", "Ripped by Someone"),
            ("COMMENT", "visit https://example.org"),
            ("URL", "www.site.net"),
            ("COMMENT", "Наш телеграм: t.me/channel"),
            ("DESCRIPTION", "Підписуйтесь на @dubstudio"),
            ("COMMENT", "best releases at torrents-site.ru"),
            ("COMMENT", "Скачай більше на нашому сайті"),
        ] {
            assert!(junk_reason(n, v).is_some(), "{n}={v}");
        }
        for (n, v) in [
            ("TITLE", "S01E01 The First Harvest"),
            ("ENCODER", "Lavf61.7.100"),
            ("ENCODER_SETTINGS", "crf=18.0 / preset=slow"),
            ("DATE_RELEASED", "2015.03.14"),
            ("COMMENT", "Remastered 2.0 audio"),
        ] {
            assert!(junk_reason(n, v).is_none(), "{n}={v}");
        }
    }
}
