//! The release rules validator (utp pages/4 §5.1,
//! §5.4.4–5, §5.4.11, §5.5, §7; pages/33; pages/40).
//!
//! It checks the files themselves: codecs allowed per channel count,
//! compatibility tracks, track order and flags, track titles against the
//! actual streams, statistics tags, attachments, the MKV Title, and —
//! across a season — unique titles and one naming scheme in one flat
//! folder.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::lang;
use crate::mkv::{MkvFile, MkvTrack, TrackKind};
use crate::name::{self, ReleaseName};
use crate::title::{AudioTitle, SubKind, SubTitle, VoiceType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    /// Rule reference (`pages/4 §5.4.11`, …).
    pub rule: String,
    pub track: Option<u32>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Report {
    pub file: String,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count()
    }
    pub fn passes(&self) -> bool {
        self.errors() == 0
    }
    pub fn describe(&self) -> String {
        let mut s = format!(
            "{}: {}\n",
            self.file,
            if self.passes() { "PASS" } else { "FAIL" }
        );
        for f in &self.findings {
            s.push_str(&format!(
                "  [{:?}] {}{}: {}\n",
                f.severity,
                f.rule,
                f.track.map(|t| format!(" track {t}")).unwrap_or_default(),
                f.message
            ));
        }
        s
    }
}

/// What the file is supposed to be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RulesContext {
    /// Original language of the work (ISO 639-2); the audio order is
    /// Ukrainian → English (if the original is not English) → original →
    /// others.
    pub original_lang: Option<String>,
    /// The release name (film) or the episode's name (series).
    pub release: Option<ReleaseName>,
    /// Track ids of audio produced by the app (re-encoded or retimed): AAC
    /// above 2.0 there is an error, not a warning.
    pub fitted_audio: Vec<u32>,
    /// Remux releases need named chapters (pages/4 §5.8.8).
    pub is_remux: bool,
}

fn f(sev: Severity, rule: &str, track: Option<u32>, msg: impl Into<String>) -> Finding {
    Finding {
        severity: sev,
        rule: rule.into(),
        track,
        message: msg.into(),
    }
}

fn is_ukr(t: &MkvTrack) -> bool {
    lang::same(&t.lang, "ukr")
}

/// Language group rank for ordering.
fn lang_rank(t: &MkvTrack, original: Option<&str>) -> u8 {
    let orig_is_eng = original.is_some_and(|o| lang::same(o, "eng"));
    if is_ukr(t) {
        0
    } else if lang::same(&t.lang, "eng") && !orig_is_eng {
        1
    } else if original.is_some_and(|o| lang::same(&t.lang, o)) {
        2
    } else {
        3
    }
}

/// The audio codecs pages/4 §5.1 allows outright (by title format; every
/// DTS and TrueHD variant too). FLAC and AAC have channel limits, PCM and
/// MP3 conditions of their own.
const ALLOWED_AUDIO: &[&str] = &["AAC", "AC-3", "E-AC-3", "FLAC", "Opus"];

fn is_commentary_audio(t: &MkvTrack, title: Option<&AudioTitle>) -> bool {
    t.commentary || title.is_some_and(|x| x.commentary.is_some())
}

/// Validates one file.
pub fn validate(file: &MkvFile, ctx: &RulesContext) -> Report {
    let mut v = Vec::new();
    let audio: Vec<&MkvTrack> = file.of_kind(TrackKind::Audio).collect();
    let subs: Vec<&MkvTrack> = file.of_kind(TrackKind::Subtitles).collect();
    let titles: Vec<Option<AudioTitle>> = audio
        .iter()
        .map(|t| t.name.as_deref().and_then(|n| AudioTitle::parse(n).ok()))
        .collect();
    let orig = ctx.original_lang.as_deref();

    // ---- audio presence, first track, flags (pages/4 §5.4.11)
    if audio.is_empty() {
        v.push(f(Severity::Error, "pages/4 §5.4", None, "no audio track"));
    }
    let any_ukr = audio.iter().any(|t| is_ukr(t));
    if !any_ukr {
        v.push(f(
            Severity::Error,
            "pages/4 §5.4.11",
            None,
            "no Ukrainian audio track",
        ));
    }
    if let Some(first) = audio.first() {
        if any_ukr && !is_ukr(first) {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(first.id),
                format!("the first audio track is '{}', not Ukrainian", first.lang),
            ));
        }
        if !first.default {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(first.id),
                "the first audio track must be Default",
            ));
        }
        let t0 = titles[0].as_ref();
        let line_dub = t0.is_some_and(|t| {
            t.voice == Some(VoiceType::Dub)
                && t.source
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("LINE"))
        });
        let express =
            first.codec.contains("Express") || t0.is_some_and(|t| t.format == "DTS Express");
        let ukr_count = audio.iter().filter(|t| is_ukr(t)).count();
        if (line_dub || express) && ukr_count > 1 {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(first.id),
                "a DUB recorded as LINE or a DTS Express track must not be first",
            ));
        }
    }
    for t in audio.iter().skip(1) {
        if t.default {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(t.id),
                "Default is allowed on the first audio track only",
            ));
        }
    }
    for t in &audio {
        if t.forced {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(t.id),
                "Forced is never set on audio",
            ));
        }
    }

    // ---- audio order: language groups, then voice type within Ukrainian
    let mut prev_rank = 0u8;
    let mut prev_voice: Option<(u8, bool)> = None;
    for (i, t) in audio.iter().enumerate() {
        let r = lang_rank(t, orig);
        if r < prev_rank {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.11",
                Some(t.id),
                format!(
                    "audio language order: Ukrainian → English (if the original is not English) → original{} → others; '{}' is out of order",
                    orig.map(|o| format!(" ({o})")).unwrap_or_default(),
                    t.lang
                ),
            ));
        }
        prev_rank = prev_rank.max(r);
        if r == 0 {
            let title = titles[i].as_ref();
            let com = is_commentary_audio(t, title);
            let vr = title.and_then(|x| x.voice).map_or(4, VoiceType::rank);
            let key = (vr, com);
            if let Some(p) = prev_voice
                && (com, vr) < (p.1, p.0)
            {
                v.push(f(
                    Severity::Error,
                    "pages/4 §5.4.11",
                    Some(t.id),
                    "Ukrainian tracks go DUB → MVO → DVO → SVO, then commentaries",
                ));
            }
            prev_voice = Some(key);
        }
    }

    // ---- codecs per channel count (pages/4 §5.1)
    let disc_image = ctx
        .release
        .as_ref()
        .is_some_and(|r| r.form() == crate::name::Form::DiscImage);
    for (i, t) in audio.iter().enumerate() {
        let ch = t.channels.unwrap_or(0);
        let fmt = t.title_format();
        let fitted = ctx.fitted_audio.contains(&t.id);
        match fmt.as_str() {
            "FLAC" if ch > 2 => v.push(f(
                Severity::Error,
                "pages/4 §5.1",
                Some(t.id),
                "multichannel FLAC is forbidden: use TrueHD or DTS-HD MA",
            )),
            "AAC" if ch > 2 => v.push(f(
                if ctx.fitted_audio.contains(&t.id) {
                    Severity::Error
                } else {
                    Severity::Warn
                },
                "pages/4 §5.1",
                Some(t.id),
                "AAC above 2.0 is allowed only untouched",
            )),
            // PCM only in untouched disc images.
            "PCM" if !disc_image || fitted => v.push(f(
                Severity::Error,
                "pages/4 §5.1",
                Some(t.id),
                "PCM only in untouched disc images: FLAC (≤ 2.0) or TrueHD/DTS-HD MA",
            )),
            "PCM" => {}
            // MP3 only for auxiliary tracks (commentary); never the main
            // audio.
            "MP3" if !is_commentary_audio(t, titles[i].as_ref()) => v.push(f(
                Severity::Error,
                "pages/4 §5.1",
                Some(t.id),
                "MP3 only for auxiliary tracks such as commentary, never the main audio",
            )),
            "MP3" => {}
            c if ALLOWED_AUDIO.contains(&c) || c.starts_with("DTS") || c.starts_with("TrueHD") => {}
            // MP2, Vorbis and every codec the list doesn't name: only
            // untouched from the source.
            c => v.push(f(
                if fitted {
                    Severity::Error
                } else {
                    Severity::Warn
                },
                "pages/4 §5.1",
                Some(t.id),
                format!("{c} is allowed only untouched from the source, never encoded"),
            )),
        }
    }

    // ---- compatibility tracks (pages/4 §5.4.4–5)
    let mix_key = |i: usize| {
        let t = audio[i];
        let x = titles[i].as_ref();
        (
            lang::english_name(&t.lang).unwrap_or(&t.lang).to_string(),
            x.and_then(|x| x.voice),
            x.and_then(|x| x.source.clone()),
            x.and_then(|x| x.studio.clone()),
        )
    };
    for i in 0..audio.len() {
        let fmt = audio[i].title_format();
        let lossless_main = fmt.starts_with("TrueHD") || fmt == "DTS-HD MA" || fmt == "DTS:X";
        if !lossless_main {
            continue;
        }
        let compat: Vec<usize> = (0..audio.len())
            .filter(|&j| {
                j != i
                    && matches!(audio[j].title_format().as_str(), "AC-3" | "E-AC-3")
                    && mix_key(j) == mix_key(i)
            })
            .collect();
        if fmt.starts_with("TrueHD") && compat.is_empty() {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.4",
                Some(audio[i].id),
                "TrueHD needs an AC3/E-AC3 compatibility track of the same mix",
            ));
        }
        if compat.len() > 1 {
            v.push(f(
                Severity::Error,
                "pages/4 §5.4.5",
                Some(audio[i].id),
                "at most one compatibility track per mix",
            ));
        }
    }

    // ---- audio titles (pages/40)
    for t in &audio {
        let Some(n) = t.name.as_deref() else {
            v.push(f(
                Severity::Error,
                "pages/40",
                Some(t.id),
                "audio track has no title",
            ));
            continue;
        };
        match AudioTitle::parse(n) {
            Err(e) => v.push(f(Severity::Error, "pages/40", Some(t.id), e.to_string())),
            Ok(x) => {
                if lang::code_of(&x.language).is_none_or(|c| !lang::same(c, &t.lang)) {
                    v.push(f(
                        Severity::Error,
                        "pages/40",
                        Some(t.id),
                        format!(
                            "title language '{}' vs track language '{}'",
                            x.language, t.lang
                        ),
                    ));
                }
                for m in x.check_facts(&t.facts()) {
                    v.push(f(Severity::Error, "pages/40", Some(t.id), m));
                }
                if x.bitrate_kbps.is_none() {
                    v.push(f(
                        Severity::Warn,
                        "pages/40",
                        Some(t.id),
                        "title has no bitrate",
                    ));
                }
                let translated = orig.is_none_or(|o| !lang::same(o, &t.lang));
                if is_ukr(t) && translated && x.voice.is_none() && x.commentary.is_none() {
                    v.push(f(
                        Severity::Warn,
                        "pages/40",
                        Some(t.id),
                        "Ukrainian translated track without a voice-over type (DUB/MVO/DVO/SVO)",
                    ));
                }
                if !translated && x.voice.is_some() {
                    v.push(f(
                        Severity::Warn,
                        "pages/40",
                        Some(t.id),
                        "original tracks carry technical fields only",
                    ));
                }
            }
        }
    }

    // ---- subtitles (pages/4 §5.5)
    let sub_kind = |t: &MkvTrack| -> (Option<SubKind>, bool) {
        let x = t.name.as_deref().and_then(|n| SubTitle::parse(n).ok());
        let com = t.commentary || x.as_ref().is_some_and(|x| x.commentary.is_some());
        let k = x.and_then(|x| x.kind).or(if t.forced {
            Some(SubKind::Forced)
        } else {
            None
        });
        (k, com)
    };
    let mut prev: (u8, u8) = (0, 0);
    for t in &subs {
        let (k, com) = sub_kind(t);
        let lr = lang_rank(t, orig);
        let kr = if com {
            3
        } else {
            match k {
                Some(SubKind::Forced) => 0,
                Some(SubKind::Full) | None => 1,
                Some(SubKind::Sdh) => 2,
            }
        };
        let key = (lr, if lr == 0 { kr } else { 0 });
        if key < prev {
            v.push(f(
                Severity::Error,
                "pages/4 §5.5.2",
                Some(t.id),
                "subtitle order: Ukrainian Forced → Full → SDH → commentary, then English, original, others",
            ));
        }
        prev = prev.max(key);
        if let Some(n) = t.name.as_deref() {
            if let Err(e) = SubTitle::parse(n) {
                v.push(f(Severity::Warn, "pages/40", Some(t.id), e.to_string()));
            }
        } else {
            v.push(f(
                Severity::Warn,
                "pages/40",
                Some(t.id),
                "subtitle track has no title",
            ));
        }
    }
    let first_ukr_forced = subs
        .iter()
        .find(|t| is_ukr(t) && sub_kind(t).0 == Some(SubKind::Forced))
        .map(|t| t.id);
    for t in &subs {
        let is_first_uf = Some(t.id) == first_ukr_forced;
        if t.default && !is_first_uf {
            v.push(f(
                Severity::Error,
                "pages/4 §5.5.2",
                Some(t.id),
                "Default is set only on the first Ukrainian Forced subtitle track",
            ));
        }
        if is_first_uf && !(t.default && t.forced) {
            v.push(f(
                Severity::Error,
                "pages/4 §5.5.2",
                Some(t.id),
                "the first Ukrainian Forced subtitle track must be Default + Forced",
            ));
        }
        if t.forced && t.default && !is_first_uf {
            v.push(f(
                Severity::Error,
                "pages/4 §5.5.2",
                Some(t.id),
                "Forced together with Default only on the first Ukrainian Forced track",
            ));
        }
    }

    // ---- statistics tags (Lvl0: the tracker reads the bitrate from them)
    for t in file
        .tracks
        .iter()
        .filter(|t| t.kind != TrackKind::Subtitles)
    {
        if !t.has_statistics {
            v.push(f(
                Severity::Error,
                "mux",
                Some(t.id),
                "no track statistics tags: run mkvpropedit --add-track-statistics-tags",
            ));
        }
    }

    // ---- attachments and chapters
    for a in &file.attachments {
        if a.is_junk() {
            v.push(f(
                Severity::Warn,
                "mux",
                None,
                format!("junk attachment '{}' ({})", a.file_name, a.content_type),
            ));
        }
    }
    if ctx.is_remux && file.chapters == 0 {
        v.push(f(
            Severity::Error,
            "pages/4 §5.8.8",
            None,
            "remuxes need named chapters",
        ));
    }

    // ---- MKV Title and file name (pages/4 §7.7, pages/33)
    if let Some(r) = &ctx.release {
        let title = file.title.as_deref().unwrap_or_default();
        if r.is_series() {
            let label = r.episode_label().unwrap_or_default();
            let ok = title.is_empty()
                || title == label
                || title
                    .strip_prefix(label.as_str())
                    .is_some_and(|x| x.starts_with(' '));
            if !ok {
                v.push(f(
                    Severity::Error,
                    "pages/4 §7.7",
                    None,
                    format!(
                        "series MKV Title must be empty or '{label}[ episode name]', not '{title}'"
                    ),
                ));
            }
        } else if title != r.release() {
            v.push(f(
                Severity::Error,
                "pages/4 §7.7",
                None,
                format!(
                    "film MKV Title must be the release name '{}', not '{title}'",
                    r.release()
                ),
            ));
        }
        for n in name::check(&r.release()) {
            v.push(f(Severity::Error, "pages/33", None, n.message));
        }
        if let Some(fname) = file.path.file_name().and_then(|x| x.to_str()) {
            let want = r.file_name(
                file.path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("mkv"),
            );
            if fname != want {
                v.push(f(
                    Severity::Error,
                    "pages/33",
                    None,
                    format!("file name '{fname}' should be '{want}'"),
                ));
            }
        }
        // ACodec: disc images always; otherwise only for a lossless /
        // object-audio best Ukrainian track.
        let best = titles
            .iter()
            .zip(&audio)
            .find(|(_, t)| is_ukr(t))
            .map(|(x, t)| {
                let format = x
                    .as_ref()
                    .map(|x| x.format.clone())
                    .unwrap_or_else(|| t.title_format());
                let channels = x
                    .as_ref()
                    .map(|x| x.channels.clone())
                    .unwrap_or_else(|| t.facts().channels);
                name::acodec_of(&format).map(|(codec, object)| name::AudioField {
                    codec: codec.into(),
                    channels,
                    object: object.map(str::to_string),
                })
            });
        let (needed, why) = name::audio_needed(r.form(), best.flatten().as_ref());
        match (&r.audio, needed) {
            (Some(_), false) => v.push(f(
                Severity::Error,
                "pages/33",
                None,
                format!("the name has an audio field but it is {why}"),
            )),
            (None, true) => v.push(f(
                Severity::Warn,
                "pages/33",
                None,
                format!("the name should carry ACodec Channels: {why}"),
            )),
            _ => {}
        }
    }

    Report {
        file: file.path.display().to_string(),
        findings: v,
    }
}

/// Season-wide rules (utp pages/4): unique MKV Titles (§7.7), one naming
/// scheme (§7.2, §7.6), one flat folder (§1.4–1.5).
pub fn validate_season(files: &[(MkvFile, Option<ReleaseName>)]) -> Vec<Finding> {
    let mut v = Vec::new();
    let titles: Vec<String> = files
        .iter()
        .map(|(m, _)| m.title.clone().unwrap_or_default())
        .collect();
    let non_empty: Vec<&String> = titles.iter().filter(|t| !t.is_empty()).collect();
    if files.len() > 1 && non_empty.len() == files.len() {
        let set: BTreeSet<&String> = non_empty.iter().copied().collect();
        if set.len() < non_empty.len() {
            v.push(f(
                Severity::Error,
                "pages/4 §7.7",
                None,
                "the MKV Title repeats across episodes (it must never be the same on every episode)",
            ));
        }
    }
    let parents: BTreeSet<Option<&Path>> = files.iter().map(|(m, _)| m.path.parent()).collect();
    if parents.len() > 1 {
        v.push(f(
            Severity::Error,
            "pages/4 §1.4–1.5",
            None,
            "a season is one flat folder: the files are in different folders",
        ));
    }
    let schemes: BTreeSet<String> = files
        .iter()
        .filter_map(|(_, r)| r.as_ref())
        .map(|r| {
            let mut x = r.clone();
            x.episode = None;
            x.release()
        })
        .collect();
    if schemes.len() > 1 {
        v.push(f(
            Severity::Error,
            "pages/4 §7.2, §7.6",
            None,
            format!(
                "episodes use different naming schemes: {}",
                schemes.into_iter().collect::<Vec<_>>().join(" / ")
            ),
        ));
    }
    v
}
