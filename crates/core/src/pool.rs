//! Track pool on the session: sources → track pool, default treatments, the
//! output layout and its auto-arrange, the legacy import and
//! the probe-on-open migration of schema ≤ 2 projects.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use mux::{AudioTitle, SubKind, SubTitle, VoiceType};
use project::{
    Actor, NodeId, Op, OutputTrack, PoolAttachment, PoolStream, ProjectState, SourceEntry,
    SourceKind, StreamKind, StreamRef, Suggestion, TrackId, Treatment, split_track_id, suggest,
    track_id,
};
use sync::StreamSel;

use crate::pipeline::Session;

/// ISO 639-2 `und` for missing languages.
fn lang_or_und(l: Option<&str>) -> String {
    match l {
        Some(l) if !l.is_empty() => l.to_string(),
        _ => "und".into(),
    }
}

/// Language tokens in file names → ISO 639-2 (`jap.aac`, `ukr.aac`,
/// `Show.S01E01.UKR.ac3`, `укр.mka`). Only whole tokens count.
const NAME_LANGS: &[(&str, &str)] = &[
    ("ukr", "ukr"),
    ("uk", "ukr"),
    ("ua", "ukr"),
    ("укр", "ukr"),
    ("українська", "ukr"),
    ("jpn", "jpn"),
    ("jap", "jpn"),
    ("ja", "jpn"),
    ("japanese", "jpn"),
    ("eng", "eng"),
    ("en", "eng"),
    ("english", "eng"),
    ("rus", "rus"),
    ("ru", "rus"),
    ("ger", "ger"),
    ("deu", "ger"),
    ("de", "ger"),
    ("fre", "fre"),
    ("fra", "fre"),
    ("fr", "fre"),
    ("spa", "spa"),
    ("es", "spa"),
    ("ita", "ita"),
    ("it", "ita"),
    ("pol", "pol"),
    ("pl", "pol"),
    ("kor", "kor"),
    ("ko", "kor"),
    ("chi", "chi"),
    ("zho", "chi"),
    ("zh", "chi"),
];

/// The language named by a token of the file name (stem split on
/// non-alphanumerics), the last such token winning (`Show.eng.ukr.ac3` →
/// `ukr`). `None` when no token names one, or two tokens disagree in a
/// way the order cannot settle (never: the last wins).
pub fn lang_from_file_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_lowercase();
    stem.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .filter_map(|t| NAME_LANGS.iter().find(|(k, _)| *k == t).map(|x| x.1))
        .next_back()
        .map(str::to_string)
}

/// Voice-over type from a track title: a pages/40 title, or the usual
/// Ukrainian words (`Багатоголосе` → MVO, `Двоголосе` → DVO,
/// `Одноголосе` → SVO, `Дубляж` → DUB).
pub fn voice_of_title(title: &str) -> Option<VoiceType> {
    if let Ok(t) = AudioTitle::parse(title)
        && let Some(v) = t.voice
    {
        return Some(v);
    }
    let l = title.to_lowercase();
    if l.contains("багатоголос") || l.contains("mvo") {
        Some(VoiceType::Mvo)
    } else if l.contains("двоголос") || l.contains("dvo") {
        Some(VoiceType::Dvo)
    } else if l.contains("одноголос") || l.contains("svo") {
        Some(VoiceType::Svo)
    } else if l.contains("дубляж") || l.contains("дубльован") || l.contains("dub") {
        Some(VoiceType::Dub)
    } else {
        None
    }
}

/// Whether a subtitle title names a forced (signs/songs) track.
pub fn looks_forced(name: Option<&str>) -> bool {
    name.is_some_and(|n| {
        let l = n.to_lowercase();
        ["forced", "форс", "напис", "signs"]
            .iter()
            .any(|k| l.contains(k))
    })
}

/// Subtitle kind of a pool stream / output track: the title's kind, the
/// forced flag or a forced-looking title, else Full; SDH from the title.
pub fn sub_kind_of(title: Option<&str>, forced: bool) -> SubKind {
    if let Some(k) = title
        .and_then(|t| SubTitle::parse(t).ok())
        .and_then(|t| t.kind)
    {
        return k;
    }
    if forced || looks_forced(title) {
        SubKind::Forced
    } else if title.is_some_and(|t| t.to_lowercase().contains("sdh")) {
        SubKind::Sdh
    } else {
        SubKind::Full
    }
}

/// The default output entry for a pool track of `src` (`is_base`).
pub fn default_entry(src: &SourceEntry, s: &PoolStream, is_base: bool) -> OutputTrack {
    let id = track_id(src.id, s.index);
    let treatment = match (s.kind, is_base) {
        (_, true) | (StreamKind::Video, _) => Treatment::PassThrough,
        (StreamKind::Audio, false) => Treatment::Fit,
        (StreamKind::Subtitles, false) => Treatment::SubSync,
    };
    let mut lang = lang_or_und(Some(&s.lang));
    let mut suggested = false;
    if lang == "und" && s.kind != StreamKind::Video {
        if let Some(g) = &s.lang_guess {
            // Untagged, but the file name says it (`jap.aac`).
            lang = g.clone();
            suggested = true;
        } else if !is_base {
            // An untagged added audio / subtitle file with no hint in its
            // name is assumed to be Ukrainian (the dub being added).
            lang = "ukr".into();
            suggested = true;
        }
    }
    let mut t = OutputTrack::new(id, treatment, s.kind, &lang);
    t.lang_suggested = suggested;
    t.default = s.default;
    t.forced = s.forced;
    t.commentary = s.commentary;
    match s.kind {
        StreamKind::Audio => {
            if let Some(title) = s.title.as_deref() {
                if let Ok(at) = AudioTitle::parse(title) {
                    t.vo_type = at.voice.map(|v| v.as_str().to_string());
                    t.source_label = at.source;
                    t.studio = at.studio;
                } else if mux::lang::same(&lang, "ukr") {
                    t.vo_type = voice_of_title(title).map(|v| v.as_str().to_string());
                }
            }
        }
        StreamKind::Subtitles => {
            t.sub_kind = Some(
                sub_kind_of(s.title.as_deref(), s.forced)
                    .as_str()
                    .to_string(),
            );
            if let Some(st) = s.title.as_deref().and_then(|x| SubTitle::parse(x).ok()) {
                t.source_label = st.source;
                t.translator = st.translator;
            }
        }
        StreamKind::Video => {}
    }
    t
}

/// Which pool tracks a newly added source ticks by default: the base's
/// first video, its original-language and Ukrainian audio and its
/// subtitles (all pass-through); another
/// source's audio (fitted) and subtitles (synced). Other videos and the
/// base's other audio stay unticked (the single-dub mux defaults).
pub fn default_includes(
    st: &ProjectState,
    src: &SourceEntry,
    is_base: bool,
    original: Option<&str>,
) -> Vec<OutputTrack> {
    let streams = src.streams.as_deref().unwrap_or(&[]);
    let mut out = Vec::new();
    let has_video = st.layout.iter().any(|t| t.kind == StreamKind::Video);
    let mut video_taken = has_video;
    for s in streams {
        let take = match s.kind {
            StreamKind::Video => is_base && !std::mem::replace(&mut video_taken, true),
            StreamKind::Audio if is_base => {
                // The base's original-language audio and its Ukrainian
                // audio (kept as is: already in sync with the video).
                let orig = original
                    .map(str::to_string)
                    .or_else(|| guess_original(streams));
                (orig.is_some_and(|o| mux::lang::same(&o, &s.lang))
                    || mux::lang::same(&s.lang, "ukr"))
                    && !s.commentary
            }
            StreamKind::Audio | StreamKind::Subtitles => true,
        };
        if take {
            out.push(default_entry(src, s, is_base));
        }
    }
    out
}

/// The base's original language when none is set: the first audio that is
/// neither Ukrainian nor English, else English.
fn guess_original(streams: &[PoolStream]) -> Option<String> {
    let audio: Vec<&PoolStream> = streams
        .iter()
        .filter(|s| s.kind == StreamKind::Audio)
        .collect();
    audio
        .iter()
        .find(|s| s.lang != "ukr" && s.lang != "eng" && s.lang != "und")
        .or_else(|| audio.iter().find(|s| s.lang == "eng"))
        .or_else(|| audio.first())
        .map(|s| s.lang.clone())
}

fn lang_rank(lang: &str, original: Option<&str>) -> u8 {
    let orig_eng = original.is_some_and(|o| mux::lang::same(o, "eng"));
    if mux::lang::same(lang, "ukr") {
        0
    } else if mux::lang::same(lang, "eng") && !orig_eng {
        1
    } else if original.is_some_and(|o| mux::lang::same(lang, o)) {
        2
    } else {
        3
    }
}

/// Auto-arrange per utp pages/4 §5.4.11 and §5.5.2: video
/// first; audio Ukrainian (DUB → MVO → DVO → SVO, commentaries last) →
/// English (if the original is not English) → original → others, Default
/// on the first audio only, never Forced; a derived compatibility track
/// right after its main track; subtitles Ukrainian Forced → Full → SDH →
/// commentary (the first dub's source first), then English, original,
/// others; Default + Forced only on the first Ukrainian Forced track,
/// Forced kept on other languages' forced tracks. Fills missing voice
/// types and subtitle kinds from the pool titles. Inclusion is unchanged.
pub fn arrange(st: &ProjectState, original: Option<&str>) -> Vec<OutputTrack> {
    let pool = |t: &OutputTrack| st.pool_stream(&t.track).and_then(|(_, p)| p.cloned());
    let mut video = Vec::new();
    let mut audio: Vec<OutputTrack> = Vec::new();
    let mut derived: Vec<OutputTrack> = Vec::new();
    let mut subs: Vec<OutputTrack> = Vec::new();
    for t in &st.layout {
        let mut t = t.clone();
        let p = pool(&t);
        match t.kind {
            StreamKind::Video => video.push(t),
            StreamKind::Audio => {
                if t.vo_type.is_none()
                    && mux::lang::same(&t.lang, "ukr")
                    && let Some(title) = p.as_ref().and_then(|p| p.title.as_deref())
                {
                    t.vo_type = voice_of_title(title).map(|v| v.as_str().to_string());
                }
                if matches!(t.treatment, Treatment::Derived { .. }) {
                    derived.push(t);
                } else {
                    audio.push(t);
                }
            }
            StreamKind::Subtitles => {
                if t.sub_kind.is_none() {
                    let title = t
                        .title
                        .clone()
                        .or_else(|| p.as_ref().and_then(|p| p.title.clone()));
                    t.sub_kind = Some(
                        sub_kind_of(
                            title.as_deref(),
                            t.forced || p.as_ref().is_some_and(|p| p.forced),
                        )
                        .as_str()
                        .to_string(),
                    );
                }
                subs.push(t);
            }
        }
    }
    let voice_rank = |t: &OutputTrack| -> u8 {
        if t.commentary {
            return 9;
        }
        match t.vo_type.as_deref().and_then(VoiceType::parse) {
            Some(v) => v.rank(),
            None => 5,
        }
    };
    // Among equals the base's own track (in sync, kept as is) comes first.
    let not_base = |t: &OutputTrack| split_track_id(&t.track).map(|x| x.0) != st.base;
    audio.sort_by_key(|t| (lang_rank(&t.lang, original), voice_rank(t), not_base(t)));
    // DTS Express must never be the first track (pages/40): the next track
    // of the same language moves ahead of it.
    let express = |t: &OutputTrack| {
        pool(t).is_some_and(|p| p.profile.as_deref().is_some_and(|x| x.contains("Express")))
    };
    if audio.first().is_some_and(express)
        && let Some(k) = audio
            .iter()
            .position(|t| !express(t) && mux::lang::same(&t.lang, &audio[0].lang))
    {
        let t = audio.remove(k);
        audio.insert(0, t);
    }
    // Among equals, subtitles follow their source's audio order: the first
    // dub's subtitles come first.
    let src_rank = |t: &OutputTrack| -> usize {
        let sid = split_track_id(&t.track).map(|(s, _)| s);
        audio
            .iter()
            .position(|a| split_track_id(&a.track).map(|(s, _)| s) == sid)
            .unwrap_or(usize::MAX)
    };
    let kind_rank = |t: &OutputTrack| -> u8 {
        if t.commentary {
            return 3;
        }
        match t.sub_kind.as_deref().and_then(SubKind::parse) {
            Some(SubKind::Forced) => 0,
            Some(SubKind::Full) | None => 1,
            Some(SubKind::Sdh) => 2,
        }
    };
    subs.sort_by_key(|t| (lang_rank(&t.lang, original), kind_rank(t), src_rank(t)));
    let mut out: Vec<OutputTrack> = video
        .into_iter()
        .enumerate()
        .map(|(i, mut t)| {
            t.default = i == 0;
            t.forced = false;
            t
        })
        .collect();
    for (i, mut t) in audio.into_iter().enumerate() {
        t.default = i == 0;
        t.forced = false;
        let main = t.track.clone();
        out.push(t);
        for mut d in derived
            .iter()
            .filter(|d| matches!(&d.treatment, Treatment::Derived { from, .. } if *from == main))
            .cloned()
        {
            d.default = false;
            d.forced = false;
            out.push(d);
        }
    }
    // Orphan derived tracks (their main track was stripped) are dropped.
    let mut seen_ukr_forced = false;
    for mut t in subs {
        let forced_kind = t.sub_kind.as_deref() == Some("Forced");
        let first_uf =
            mux::lang::same(&t.lang, "ukr") && forced_kind && !t.commentary && !seen_ukr_forced;
        if first_uf {
            seen_ukr_forced = true;
        }
        t.default = first_uf;
        t.forced = first_uf || (forced_kind && !mux::lang::same(&t.lang, "ukr"));
        out.push(t);
    }
    out
}

/// Why `new` is not the moved `old` source, or `None` when its streams
/// (kind and codec, in order) and duration (±0.5 s) match.
pub fn relink_mismatch(old: &project::SourceEntry, new: &project::SourceEntry) -> Option<String> {
    let sig = |s: &project::SourceEntry| -> Vec<(StreamKind, String)> {
        s.streams
            .iter()
            .flatten()
            .map(|p| (p.kind, p.codec.clone()))
            .collect()
    };
    let (a, b) = (sig(old), sig(new));
    if old.streams.is_some() && a != b {
        return Some(format!(
            "it has {} streams ({}), the project's file had {} ({})",
            b.len(),
            b.iter()
                .map(|x| x.1.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            a.len(),
            a.iter()
                .map(|x| x.1.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let (Some(x), Some(y)) = (old.duration_secs, new.duration_secs)
        && (x - y).abs() > 0.5
    {
        return Some(format!("it runs {y:.1} s, the project's file {x:.1} s"));
    }
    None
}

/// The utp flag rules (pages/4 §5.4.11, §5.5.2) broken by `layout`, an
/// arranged layout (subtitle kinds filled): the first audio Default and no
/// other, Forced never on audio, Default + Forced on the first Ukrainian
/// Forced subtitle track and Default on no other subtitle track. One line
/// per break, naming the track id.
pub fn flag_findings(layout: &[OutputTrack]) -> Vec<String> {
    let mut v = Vec::new();
    let audio: Vec<&OutputTrack> = layout
        .iter()
        .filter(|t| t.kind == StreamKind::Audio)
        .collect();
    for (i, t) in audio.iter().enumerate() {
        if i == 0 && !t.default {
            v.push(format!(
                "{}: the first audio track must be Default (pages/4 §5.4.11)",
                t.track
            ));
        }
        if i > 0 && t.default {
            v.push(format!(
                "{}: Default is allowed on the first audio track only (pages/4 §5.4.11)",
                t.track
            ));
        }
        if t.forced {
            v.push(format!(
                "{}: Forced is never set on audio (pages/4 §5.4.11)",
                t.track
            ));
        }
    }
    let first_uf = layout
        .iter()
        .find(|t| {
            t.kind == StreamKind::Subtitles
                && mux::lang::same(&t.lang, "ukr")
                && t.sub_kind.as_deref() == Some("Forced")
                && !t.commentary
        })
        .map(|t| t.track.clone());
    for t in layout.iter().filter(|t| t.kind == StreamKind::Subtitles) {
        let is_first = first_uf.as_deref() == Some(t.track.as_str());
        if is_first && !(t.default && t.forced) {
            v.push(format!(
                "{}: the first Ukrainian Forced subtitle track must be Default + Forced (pages/4 §5.5.2)",
                t.track
            ));
        }
        if !is_first && t.default {
            v.push(format!(
                "{}: Default is set only on the first Ukrainian Forced subtitle track (pages/4 §5.5.2)",
                t.track
            ));
        }
    }
    v
}

/// The language's English name (`jpn` → `Japanese`), or the code.
pub fn lang_name(code: &str) -> String {
    match code {
        "" | "und" => "Unknown language".into(),
        c => mux::lang::english_name(c).unwrap_or(c).to_string(),
    }
}

/// The suggestions (guessed values with their reasons) of pool track
/// `track` as the defaults left it in `st`.
pub fn suggestions_for(st: &ProjectState, track: &str) -> Vec<Suggestion> {
    let Some((src, Some(p))) = st.pool_stream(track) else {
        return Vec::new();
    };
    let is_base = st.base == Some(src.id);
    let original = original_lang(st);
    let entry = st.output_track(track);
    let mut v = Vec::new();
    let mut add = |field: &str, reason: String| {
        v.push(Suggestion {
            track: track.to_string(),
            field: field.to_string(),
            reason,
        });
    };
    let is_orig = |l: &str| original.as_deref().is_some_and(|o| mux::lang::same(o, l));
    let lang = entry.map_or(p.lang.as_str(), |e| e.lang.as_str());
    match (p.kind, is_base, entry.map(|e| &e.treatment)) {
        (StreamKind::Video, ..) => {}
        (StreamKind::Audio, true, Some(Treatment::PassThrough)) => {
            if is_orig(lang) {
                add(
                    suggest::ROLE,
                    format!(
                        "{} is the original language of this release",
                        lang_name(lang)
                    ),
                );
            } else if mux::lang::same(lang, "ukr") {
                add(
                    suggest::ROLE,
                    "Kept: already in sync with the base video".into(),
                );
            }
        }
        (StreamKind::Audio, true, None) => {
            let r = if p.commentary {
                "A commentary track: releases usually leave it out.".to_string()
            } else if mux::lang::same(lang, "eng") && !is_orig("eng") {
                "Not the original language. Change to Keep to include it after the Ukrainian tracks."
                    .to_string()
            } else {
                "Neither the original language nor Ukrainian: releases usually leave it out."
                    .to_string()
            };
            add(suggest::ROLE, r);
        }
        (StreamKind::Audio, false, Some(Treatment::Fit)) => {
            add(
                suggest::ROLE,
                if mux::lang::same(lang, "ukr") {
                    "Added Ukrainian audio is fitted to the base timeline".into()
                } else {
                    "Added audio is fitted to the base timeline".into()
                },
            );
            if let Some(f) = st.fits.get(track)
                && st.default_reference(original.as_deref()).as_deref()
                    == Some(f.reference.as_str())
            {
                add(suggest::REFERENCE, REF_DEFAULT_REASON.into());
            }
        }
        (StreamKind::Subtitles, false, Some(Treatment::SubSync)) => {
            add(
                suggest::ROLE,
                "Added subtitles are re-timed to the base video".into(),
            );
        }
        _ => {}
    }
    let Some(e) = entry else {
        return v;
    };
    if e.lang_suggested {
        add(
            suggest::LANG,
            match &p.lang_guess {
                Some(_) => format!("Language from the file name “{}”", src.file_name()),
                None => {
                    "No language in the file or its name: assumed to be the Ukrainian dub".into()
                }
            },
        );
    }
    let title = p.title.as_deref().unwrap_or("");
    let utp_audio = AudioTitle::parse(title).is_ok();
    if p.kind == StreamKind::Audio && !title.is_empty() {
        let from = if utp_audio {
            "From the track title".to_string()
        } else {
            format!("From the track title “{title}”")
        };
        if e.vo_type.is_some() {
            add(suggest::VO_TYPE, from.clone());
        }
        if e.source_label.is_some() {
            add(suggest::SOURCE_LABEL, from.clone());
        }
        if e.studio.is_some() {
            add(suggest::STUDIO, from);
        }
    }
    if p.kind == StreamKind::Subtitles
        && !title.is_empty()
        && SubTitle::parse(title).is_err()
        && !p.forced
        && e.sub_kind.as_deref().is_some_and(|k| k != "Full")
    {
        add(suggest::SUB_KIND, format!("Title says “{title}”"));
    }
    v
}

/// `SetSuggestions` for `tracks` in state `st` (none when nothing was
/// guessed).
fn suggest_op(st: &ProjectState, tracks: &[TrackId]) -> Option<Op> {
    let suggestions: Vec<Suggestion> = tracks.iter().flat_map(|t| suggestions_for(st, t)).collect();
    (!suggestions.is_empty()).then_some(Op::SetSuggestions { suggestions })
}

/// Pool track ids of a source.
fn source_tracks(src: &SourceEntry) -> Vec<TrackId> {
    src.streams
        .iter()
        .flatten()
        .map(|p| track_id(src.id, p.index))
        .collect()
}

/// The tracks a rebase re-derived (included again, or given a new
/// reference).
fn rederived(ops: &[Op]) -> Vec<TrackId> {
    ops.iter()
        .filter_map(|o| match o {
            Op::IncludeTrack { entry, .. } => Some(entry.track.clone()),
            Op::SetReference { track, .. } => Some(track.clone()),
            _ => None,
        })
        .collect()
}

/// Audio tracks in the output whose bitrate is unknown (the title needs it;
/// `measure_bitrates` fills it).
pub fn bitrate_missing(st: &ProjectState) -> Vec<TrackId> {
    st.layout
        .iter()
        .filter(|e| e.kind == StreamKind::Audio)
        .filter(
            |e| matches!(st.pool_stream(&e.track), Some((_, Some(p))) if p.bitrate_kbps.is_none()),
        )
        .map(|e| e.track.clone())
        .collect()
}

/// The reason of an unchecked automatic reference (the reference check
/// replaces it).
pub const REF_DEFAULT_REASON: &str = "The base's original-language audio";

/// The original language: the setting, else the language of the default
/// fit's reference, else a guess from the base's audio.
pub fn original_lang(st: &ProjectState) -> Option<String> {
    if let Some(o) = st.settings.original_lang.clone() {
        return Some(o);
    }
    if let Some((_, f)) = st.fit(None).ok()
        && let Some((_, Some(p))) = st.pool_stream(&f.reference)
        && p.kind == StreamKind::Audio
        && p.lang != "und"
    {
        return Some(p.lang.clone());
    }
    st.base_source()
        .and_then(|b| b.streams.as_deref().and_then(guess_original))
}

/// Whether a source has a video stream.
fn has_video(src: &SourceEntry) -> bool {
    src.streams
        .iter()
        .flatten()
        .any(|s| s.kind == StreamKind::Video)
}

/// Whether adding `new` should make it the base: there is no base yet, or
/// the base has no video (a raw audio file added first) while `new` has.
pub fn becomes_base(st: &ProjectState, new: &SourceEntry) -> bool {
    match st.base_source() {
        None => true,
        Some(b) => !has_video(b) && has_video(new),
    }
}

/// The ops that make source `new` the base and re-derive the defaults
/// that depend on it: the old base's pass-through tracks become ordinary
/// added tracks (audio fitted, subtitles synced); the new base's fitted /
/// synced tracks become pass-through (they are in sync with its video);
/// fits not analysed yet whose reference was on the old base get the new
/// base's original-language audio. Tracks the user changed are kept.
pub fn rebase_ops(st: &ProjectState, new: u32) -> Result<Vec<Op>> {
    let old = st.base.filter(|&b| b != new);
    let mut s = Op::SetBase { id: new }.apply(st)?;
    let mut ops = vec![Op::SetBase { id: new }];
    let Some(old) = old else {
        return Ok(ops);
    };
    let original = original_lang(&s);
    let entries: Vec<OutputTrack> = s.layout.iter().cloned().collect();
    for t in entries {
        let Some((sid, _)) = split_track_id(&t.track) else {
            continue;
        };
        if t.kind == StreamKind::Video || (sid != old && sid != new) {
            continue;
        }
        let Some((src, Some(p))) = s
            .pool_stream(&t.track)
            .map(|(a, b)| (a.clone(), b.cloned()))
        else {
            continue;
        };
        let was_default = matches!(
            (sid == old, &t.treatment),
            (true, Treatment::PassThrough) | (false, Treatment::Fit | Treatment::SubSync)
        );
        if !was_default {
            continue;
        }
        let mut e = default_entry(&src, &p, sid == new);
        // Keep what the user set on the entry (title, flags, names).
        e.title = t.title.clone();
        e.vo_type = t.vo_type.clone().or(e.vo_type);
        e.source_label = t.source_label.clone().or(e.source_label);
        e.studio = t.studio.clone().or(e.studio);
        if !t.lang_suggested && t.lang != "und" {
            e.lang = t.lang.clone();
            e.lang_suggested = false;
        }
        let at = s.layout_index(&t.track);
        let reference = (e.treatment == Treatment::Fit)
            .then(|| s.default_reference(original.as_deref()))
            .flatten();
        for op in [
            Op::ExcludeTrack {
                track: t.track.clone(),
            },
            Op::IncludeTrack {
                entry: e,
                at,
                reference,
            },
        ] {
            s = op.apply(&s)?;
            ops.push(op);
        }
    }
    if let Some(r) = s.default_reference(original.as_deref()) {
        let stale: Vec<TrackId> = s
            .fits
            .iter()
            .filter(|(k, f)| {
                f.analysis.is_none()
                    && **k != r
                    && f.reference != r
                    && split_track_id(&f.reference).map(|x| x.0) == Some(old)
                    && s.layout_index(k).is_some()
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in stale {
            let op = Op::SetReference {
                track: k,
                reference: r.clone(),
            };
            s = op.apply(&s)?;
            ops.push(op);
        }
    }
    Ok(ops)
}

impl Session {
    /// The project's database IDs from the base's own global tags, when
    /// the project has none yet. Never from the network.
    fn ids_from_base_op(&self, st: &ProjectState, base: &Path) -> Option<Op> {
        let set = &st.settings;
        if set.imdb.is_some() || set.tmdb.is_some() || set.tvdb.is_some() {
            return None;
        }
        let ids = mux::GlobalIds::from_tags(&self.source_tags(base).ok()?);
        if ids.is_empty() {
            return None;
        }
        let mut settings = set.clone();
        settings.imdb = ids.imdb;
        settings.tmdb = ids.tmdb;
        settings.tvdb = ids.tvdb;
        Some(Op::SetSettings { settings })
    }

    /// Makes `id` the base (one history node, with [`rebase_ops`] and an
    /// auto-arrange).
    pub fn set_base(&mut self, id: u32) -> Result<NodeId> {
        let st = self.project.state().clone();
        st.source(id).ok_or_else(|| anyhow!("no source {id}"))?;
        let mut ops = rebase_ops(&st, id)?;
        let mut s2 = st;
        for op in &ops {
            s2 = op.apply(&s2)?;
        }
        // The new base's video, when the output has none.
        if !s2.layout.iter().any(|t| t.kind == StreamKind::Video)
            && let Some(src) = s2.source(id).cloned()
            && let Some(v) = src
                .streams
                .iter()
                .flatten()
                .find(|p| p.kind == StreamKind::Video)
        {
            let op = Op::IncludeTrack {
                entry: default_entry(&src, v, true),
                at: Some(0),
                reference: None,
            };
            s2 = op.apply(&s2)?;
            ops.push(op);
        }
        let original = original_lang(&s2);
        let layout = Op::SetLayout {
            layout: arrange(&s2, original.as_deref()),
        };
        s2 = layout.apply(&s2)?;
        ops.push(layout);
        if let Some(op) = suggest_op(&s2, &rederived(&ops)) {
            ops.push(op);
        }
        if let Some(path) = s2.source(id).map(|s| s.path.clone())
            && let Some(op) = self.ids_from_base_op(&s2, &path)
        {
            ops.push(op);
        }
        let label = format!(
            "Make {} the base",
            s2.source(id).map(|s| s.file_name()).unwrap_or_default()
        );
        self.apply_labeled(Op::Batch { ops }, Actor::User, &label)
    }

    /// Probes a file into a pool source (ffprobe + mkvmerge -J: streams,
    /// flags, delays, attachments, chapters).
    pub fn probe_source(&self, id: u32, path: &Path) -> Result<SourceEntry> {
        let prober = self.prober();
        let src = prober
            .probe(path)
            .with_context(|| format!("probing {}", path.display()))?;
        let mkv = mux::identify(&self.tools, path).ok();
        let name_lang = lang_from_file_name(path);
        let mut streams = Vec::new();
        for s in &src.info.streams {
            let kind = match s.kind {
                probe::StreamKind::Video => StreamKind::Video,
                probe::StreamKind::Audio => StreamKind::Audio,
                probe::StreamKind::Subtitle => StreamKind::Subtitles,
                _ => continue,
            };
            // Cover art and similar attached pictures are not tracks.
            if kind == StreamKind::Video && matches!(s.codec.as_str(), "mjpeg" | "png" | "bmp") {
                continue;
            }
            let mt = mkv
                .as_ref()
                .and_then(|m| m.track(s.mkv_track_id.unwrap_or(s.index)));
            let audio = s.audio.as_ref();
            streams.push(PoolStream {
                index: s.index,
                kind,
                codec: s.codec.clone(),
                lang: lang_or_und(s.lang.as_deref().or(mt.map(|m| m.lang.as_str()))),
                title: s.title.clone().or_else(|| mt.and_then(|m| m.name.clone())),
                default: s.default,
                forced: s.forced,
                commentary: mt.is_some_and(|m| m.commentary),
                channels: audio.map(|a| a.channels),
                sample_rate: audio.map(|a| a.sample_rate),
                bitrate_kbps: mt
                    .and_then(|m| m.bps)
                    .or_else(|| audio.and_then(|a| a.bitrate))
                    .map(|b| (b as f64 / 1000.0).round() as u32),
                delay_ms: audio
                    .map(|a| a.container_delay_ns as f64 / 1e6)
                    .or_else(|| mt.map(|m| m.delay_ns as f64 / 1e6))
                    .unwrap_or(0.0),
                width_height: mt.and_then(|m| m.pixel_dimensions.clone()),
                fps: s.fps.map(|f| f.as_f64()),
                mkv_id: mt.map(|m| m.id),
                profile: s.profile.clone(),
                lang_guess: None,
            });
            let last = streams.last_mut().expect("pushed");
            if last.lang == "und" && last.kind != StreamKind::Video {
                last.lang_guess = name_lang.clone();
            }
        }
        if streams.is_empty() {
            bail!("{}: no video, audio or subtitle streams", path.display());
        }
        // No bitrate tag (Matroska without statistics tags): measure it from
        // the demuxed stream, which fitting reuses.
        for p in streams
            .iter_mut()
            .filter(|p| p.kind == StreamKind::Audio && p.bitrate_kbps.is_none())
        {
            p.bitrate_kbps = prober.measure_bitrate(&src, p.index);
        }
        Ok(SourceEntry {
            id,
            path: path.to_owned(),
            kind: SourceKind::of_path(path),
            streams: Some(streams),
            attachments: mkv
                .as_ref()
                .map(|m| {
                    m.attachments
                        .iter()
                        .map(|a| PoolAttachment {
                            id: a.id,
                            file_name: a.file_name.clone(),
                            content_type: a.content_type.clone(),
                            font: a.is_font(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            chapters: mkv.as_ref().map_or(0, |m| m.chapters),
            duration_secs: src.info.duration_secs,
        })
    }

    /// Measures the bitrate of the given pool audio streams (default: every
    /// one in the output that has none) and records it (one Auto node).
    /// Returns (track, kbps) for each one measured.
    pub fn measure_bitrates(
        &mut self,
        tracks: Option<Vec<TrackId>>,
    ) -> Result<Vec<(TrackId, u32)>> {
        let st = self.project.state().clone();
        let todo = tracks.unwrap_or_else(|| bitrate_missing(&st));
        let prober = self.prober();
        let mut out = Vec::new();
        for (k, t) in todo.iter().enumerate() {
            self.stage(
                k as f32 / todo.len().max(1) as f32,
                &format!("measuring {}", crate::roles::track_name(&st, t)),
            )?;
            let Some((src, Some(p))) = st.pool_stream(t) else {
                continue;
            };
            let probed = prober.probe(&src.path)?;
            if let Some(kbps) = prober.measure_bitrate(&probed, p.index) {
                out.push((t.clone(), kbps));
            }
        }
        if !out.is_empty() {
            let ops = out
                .iter()
                .map(|(t, k)| Op::SetStreamBitrate {
                    track: t.clone(),
                    bitrate_kbps: *k,
                })
                .collect();
            let label = if out.len() == 1 {
                "Measured 1 bitrate".to_string()
            } else {
                format!("Measured {} bitrates", out.len())
            };
            self.apply_labeled(Op::Batch { ops }, Actor::Auto, &label)?;
        }
        Ok(out)
    }

    /// Adds a file to the pool (one history node). With `auto_include` its
    /// default tracks are ticked too (and the layout auto-arranged).
    pub fn add_source(&mut self, path: &Path, auto_include: bool) -> Result<(u32, NodeId)> {
        let path = crate::pipeline::absolute(path)?;
        let st = self.project.state().clone();
        if let Some(e) = st.sources.iter().find(|s| s.path == path) {
            bail!("{} is already source #{}", path.display(), e.id);
        }
        let id = st.next_source_id();
        let src = self.probe_source(id, &path)?;
        // A source with video replaces a video-less base (raw audio added
        // first): the base is what the output's video and sync come from.
        let promote = st.base.is_some() && becomes_base(&st, &src);
        let is_base = st.base.is_none() || promote;
        let mut ops = vec![Op::AddSource {
            source: src.clone(),
        }];
        let mut after = Op::AddSource {
            source: src.clone(),
        }
        .apply(&st)?;
        let mut touched: Vec<TrackId> = Vec::new();
        if promote {
            let rb = rebase_ops(&after, id)?;
            touched.extend(rederived(&rb));
            for op in rb {
                after = op.apply(&after)?;
                ops.push(op);
            }
        }
        if auto_include {
            touched.extend(source_tracks(&src));
            let original = original_lang(&after);
            let mut s2 = after;
            for e in default_includes(&s2, &src, is_base, original.as_deref()) {
                let reference = (e.treatment == Treatment::Fit)
                    .then(|| s2.default_reference(original.as_deref()))
                    .flatten();
                let op = Op::IncludeTrack {
                    entry: e,
                    at: None,
                    reference,
                };
                s2 = op.apply(&s2)?;
                ops.push(op);
            }
            let layout = Op::SetLayout {
                layout: arrange(&s2, original.as_deref()),
            };
            s2 = layout.apply(&s2)?;
            ops.push(layout);
            if is_base {
                // A new base changes which base tracks are references.
                for t in source_tracks(&src) {
                    if !touched.contains(&t) {
                        touched.push(t);
                    }
                }
            }
            if let Some(op) = suggest_op(&s2, &touched) {
                ops.push(op);
            }
        }
        if is_base && let Some(op) = self.ids_from_base_op(&st, &path) {
            ops.push(op);
        }
        let label = format!("Add {}", src.file_name());
        let node = self.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        Ok((id, node))
    }

    /// Auto-arrange (one `SetLayout` node).
    pub fn auto_arrange(&mut self) -> Result<NodeId> {
        let st = self.project.state();
        let original = original_lang(st);
        let layout = arrange(st, original.as_deref());
        self.apply_labeled(
            Op::SetLayout { layout },
            Actor::User,
            "Arrange by utp rules",
        )
    }

    /// Resolves a legacy selector (`jpn`, ``) of `src` to a stream index.
    fn resolve_selector(&self, path: &Path, sel: &str) -> Result<u32> {
        let src = self.prober().probe(path)?;
        StreamSel::parse(sel)
            .pick(&src)
            .map(|s| s.index)
            .ok_or_else(|| anyhow!("{}: no audio stream '{sel}'", path.display()))
    }

    /// The single-dub import: base + reference stream + dub stream, as pool
    /// sources and a layout (base video, reference audio and base subtitles
    /// pass-through, the dub fitted against the reference). Replaces the
    /// previous sources.
    pub fn import(&mut self, base: &Path, reference: StreamRef, dub: StreamRef) -> Result<String> {
        let mut st = self.project.state().clone();
        let mut ops: Vec<Op> = st
            .sources
            .iter()
            .map(|s| Op::RemoveSource { id: s.id })
            .collect();
        for op in &ops {
            st = op.apply(&st)?;
        }
        let mut lines = Vec::new();
        let mut ids: Vec<(std::path::PathBuf, u32)> = Vec::new();
        let mut next = st.next_source_id();
        for (what, p) in [
            ("base", base),
            ("reference", &reference.path),
            ("dub", &dub.path),
        ] {
            if ids.iter().any(|(q, _)| q == p) {
                continue;
            }
            let src = self
                .probe_source(next, p)
                .with_context(|| format!("probing {what} {}", p.display()))?;
            let probed = self.prober().probe(p)?;
            self.project.put_source(
                p,
                Some(&probed.hash.key()),
                Some(&serde_json::to_string(&probed.info)?),
            )?;
            lines.push(format!(
                "{what}: {} ({} streams, {:.3} s) = source #{next}",
                p.display(),
                src.streams.as_ref().map_or(0, |s| s.len()),
                src.duration_secs.unwrap_or(0.0)
            ));
            let op = Op::AddSource { source: src };
            st = op.apply(&st)?;
            ops.push(op);
            ids.push((p.to_owned(), next));
            next += 1;
        }
        let id_of = |p: &Path| {
            ids.iter()
                .find(|(q, _)| q == p)
                .map(|x| x.1)
                .expect("added")
        };
        let rid = track_id(
            id_of(&reference.path),
            self.resolve_selector(&reference.path, &reference.stream)?,
        );
        let did = track_id(
            id_of(&dub.path),
            self.resolve_selector(&dub.path, &dub.stream)?,
        );
        if rid == did {
            bail!("the dub and the reference are the same stream ({rid})");
        }
        let base_src = st.source(id_of(base)).cloned().expect("added");
        let mut entries: Vec<(OutputTrack, Option<TrackId>)> = Vec::new();
        for s in base_src.streams.iter().flatten() {
            let tid = track_id(base_src.id, s.index);
            let take = match s.kind {
                StreamKind::Video => !entries.iter().any(|e| e.0.kind == StreamKind::Video),
                StreamKind::Audio => tid == rid,
                StreamKind::Subtitles => true,
            };
            if take && tid != did {
                entries.push((default_entry(&base_src, s, true), None));
            }
        }
        if !entries.iter().any(|e| e.0.track == rid)
            && let Some((src, Some(p))) = st.pool_stream(&rid)
        {
            // A reference outside the base: kept as pass-through too.
            let is_base = src.id == base_src.id;
            entries.push((default_entry(src, p, is_base), None));
        }
        let (dsrc, dp) = st
            .pool_stream(&did)
            .and_then(|(s, p)| p.map(|p| (s.clone(), p.clone())))
            .ok_or_else(|| anyhow!("dub stream {did} not found"))?;
        let mut de = default_entry(&dsrc, &dp, false);
        de.treatment = Treatment::Fit;
        if de.lang == "und" {
            de.lang = "ukr".into();
        }
        entries.push((de, Some(rid.clone())));
        for (e, r) in entries {
            let op = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: r,
            };
            st = op.apply(&st)?;
            ops.push(op);
        }
        let original = original_lang(&st);
        ops.push(Op::SetLayout {
            layout: arrange(&st, original.as_deref()),
        });
        self.apply(Op::Batch { ops }, Actor::User)?;
        lines.push(format!("fitted track {did} against reference {rid}"));
        Ok(lines.join("\n"))
    }

    /// Opens a legacy project's pool: probes its sources, resolves the old
    /// stream selectors to indices and adds the base tracks as
    /// pass-through (one `Auto` node labelled "schema migration"). Returns
    /// what was done, or `None` when nothing was pending.
    pub fn migrate_legacy(&mut self) -> Result<Option<String>> {
        let st = self.project.state().clone();
        if !st.legacy_pending {
            return Ok(None);
        }
        let mut sources = Vec::new();
        for s in &st.sources {
            if !s.path.exists() {
                bail!(
                    "legacy project: source {} is missing; relink it before opening",
                    s.path.display()
                );
            }
            sources.push(self.probe_source(s.id, &s.path)?);
        }
        let mut renames: Vec<(TrackId, TrackId)> = Vec::new();
        let mut rn = |t: &str| -> Result<TrackId> {
            let (sid, sel) = split_track_id(t).ok_or_else(|| anyhow!("bad track id {t}"))?;
            if sel.parse::<u32>().is_ok() {
                return Ok(t.to_string());
            }
            let path = &st
                .source(sid)
                .ok_or_else(|| anyhow!("no source {sid}"))?
                .path;
            let new = track_id(sid, self.resolve_selector(path, sel)?);
            if !renames.iter().any(|(a, _)| a == t) {
                renames.push((t.to_string(), new.clone()));
            }
            Ok(new)
        };
        let mut refs = Vec::new();
        for (k, f) in &st.fits {
            rn(k)?;
            refs.push(rn(&f.reference)?);
        }
        let base = st
            .base
            .ok_or_else(|| anyhow!("legacy project without a base"))?;
        let base_src = sources
            .iter()
            .find(|s| s.id == base)
            .cloned()
            .ok_or_else(|| anyhow!("base source missing"))?;
        let mut add = Vec::new();
        let fitted: Vec<TrackId> = st
            .fits
            .keys()
            .map(|k| {
                renames
                    .iter()
                    .find(|(a, _)| a == k)
                    .map_or_else(|| k.clone(), |(_, b)| b.clone())
            })
            .collect();
        for s in base_src.streams.iter().flatten() {
            let tid = track_id(base, s.index);
            if fitted.contains(&tid) {
                continue;
            }
            let take = match s.kind {
                StreamKind::Video => !add
                    .iter()
                    .any(|e: &OutputTrack| e.kind == StreamKind::Video),
                StreamKind::Audio => refs.contains(&tid),
                StreamKind::Subtitles => true,
            };
            if take {
                add.push(default_entry(&base_src, s, true));
            }
        }
        let n_sources = sources.len();
        let n_add = add.len();
        let mig = Op::MigrateLegacy {
            sources,
            renames: renames.clone(),
            add,
        };
        let mut after = mig.apply(&st)?;
        // The fitted dub keeps the single-dub mux defaults: Ukrainian, voice from title.
        let fit_props: Vec<(TrackId, OutputTrack)> = after
            .layout
            .iter()
            .filter(|t| t.treatment == Treatment::Fit)
            .map(|t| {
                let mut t2 = t.clone();
                if let Some((src, Some(p))) = after.pool_stream(&t.track) {
                    let d = default_entry(src, p, false);
                    t2.vo_type = t2.vo_type.or(d.vo_type);
                    t2.source_label = t2.source_label.or(d.source_label);
                }
                (t.track.clone(), t2)
            })
            .collect();
        for (k, t) in fit_props {
            if let Some(i) = after.layout_index(&k) {
                after.layout.set(i, t);
            }
        }
        let original = original_lang(&after);
        let layout = arrange(&after, original.as_deref());
        self.project.apply_in(
            Op::Batch {
                ops: vec![mig, Op::SetLayout { layout }],
            },
            Actor::Auto,
            Some("schema migration"),
            self.batch.as_deref(),
        )?;
        Ok(Some(format!(
            "migrated a single-dub project: {n_sources} source(s) probed, track ids {}, {n_add} base track(s) added as pass-through",
            renames
                .iter()
                .map(|(a, b)| format!("{a}→{b}"))
                .collect::<Vec<_>>()
                .join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use project::{Op, ProjectState};

    fn ps(
        index: u32,
        kind: StreamKind,
        lang: &str,
        title: Option<&str>,
        forced: bool,
    ) -> PoolStream {
        PoolStream {
            index,
            kind,
            codec: "x".into(),
            lang: lang.into(),
            title: title.map(str::to_string),
            default: false,
            forced,
            commentary: false,
            channels: None,
            sample_rate: None,
            bitrate_kbps: None,
            delay_ms: 0.0,
            width_height: None,
            fps: None,
            mkv_id: Some(index),
            profile: None,
            lang_guess: None,
        }
    }

    fn src(id: u32, streams: Vec<PoolStream>) -> SourceEntry {
        SourceEntry {
            id,
            path: format!("/m/{id}.mkv").into(),
            kind: SourceKind::Container,
            streams: Some(streams),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        }
    }

    /// A moved file is accepted when its streams and duration match; the
    /// relink keeps the source's id and tracks.
    #[test]
    fn relink_checks_streams_and_duration() {
        let mut old = src(
            3,
            vec![
                ps(0, StreamKind::Video, "und", None, false),
                ps(1, StreamKind::Audio, "ukr", None, false),
            ],
        );
        old.duration_secs = Some(1435.9);
        let mut moved = old.clone();
        moved.path = "/new/3.mkv".into();
        moved.duration_secs = Some(1436.0);
        assert_eq!(relink_mismatch(&old, &moved), None);
        let mut other = moved.clone();
        other.streams.as_mut().unwrap().pop();
        assert!(relink_mismatch(&old, &other).unwrap().contains("1 streams"));
        let mut longer = moved.clone();
        longer.duration_secs = Some(1500.0);
        assert!(relink_mismatch(&old, &longer).unwrap().contains("1500.0 s"));
        let st = Op::AddSource { source: old }
            .apply(&ProjectState::default())
            .unwrap();
        let st = Op::RelinkSource {
            id: 3,
            path: "/new/3.mkv".into(),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(
            st.source(3).unwrap().path,
            std::path::Path::new("/new/3.mkv")
        );
        assert!(
            Op::RelinkSource {
                id: 9,
                path: "/x".into()
            }
            .apply(&st)
            .is_err()
        );
    }

    #[test]
    fn defaults_and_auto_arrange() {
        let base = src(
            0,
            vec![
                ps(0, StreamKind::Video, "und", None, false),
                ps(
                    1,
                    StreamKind::Audio,
                    "ukr",
                    Some("Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA"),
                    false,
                ),
                ps(2, StreamKind::Audio, "eng", None, false),
                ps(3, StreamKind::Audio, "jpn", None, false),
                ps(
                    4,
                    StreamKind::Subtitles,
                    "ukr",
                    Some("Ukrainian | Forced"),
                    true,
                ),
                ps(
                    5,
                    StreamKind::Subtitles,
                    "eng",
                    Some("English | Forced"),
                    false,
                ),
                ps(
                    6,
                    StreamKind::Subtitles,
                    "eng",
                    Some("English | Full"),
                    false,
                ),
            ],
        );
        let dub = src(
            1,
            vec![
                ps(0, StreamKind::Video, "jpn", None, true),
                ps(
                    1,
                    StreamKind::Audio,
                    "ukr",
                    Some("Багатоголосе озвучення"),
                    true,
                ),
                ps(
                    2,
                    StreamKind::Subtitles,
                    "ukr",
                    Some("Форсовані субтитри (написи) від StudioB"),
                    true,
                ),
            ],
        );
        let dub2 = src(
            2,
            vec![ps(0, StreamKind::Audio, "und", Some("Дубляж"), false)],
        );
        let mut st = ProjectState::default();
        st = Op::AddSource {
            source: base.clone(),
        }
        .apply(&st)
        .unwrap();
        let inc = default_includes(&st, &base, true, None);
        let ids: Vec<&str> = inc.iter().map(|t| t.track.as_str()).collect();
        assert_eq!(ids, ["0:0", "0:1", "0:3", "0:4", "0:5", "0:6"]);
        for e in inc {
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: None,
            }
            .apply(&st)
            .unwrap();
        }
        for s in [&dub, &dub2] {
            st = Op::AddSource {
                source: (*s).clone(),
            }
            .apply(&st)
            .unwrap();
            for e in default_includes(&st, s, false, Some("jpn")) {
                st = Op::IncludeTrack {
                    entry: e,
                    at: Some(0),
                    reference: None,
                }
                .apply(&st)
                .unwrap();
            }
        }
        assert_eq!(st.fits["1:1"].reference, "0:3");
        assert_eq!(st.output_track("2:0").unwrap().lang, "ukr");
        assert_eq!(
            st.output_track("2:0").unwrap().vo_type.as_deref(),
            Some("DUB")
        );
        assert_eq!(
            st.output_track("1:1").unwrap().vo_type.as_deref(),
            Some("MVO")
        );
        let l = arrange(&st, Some("jpn"));
        let ids: Vec<&str> = l.iter().map(|t| t.track.as_str()).collect();
        // Video; DUB before MVO (the base's MVO, kept as is, before the
        // added one), then jpn; subtitles: ukr Forced in audio order (the
        // base's before the MVO dub's) → eng Forced → eng Full.
        assert_eq!(
            ids,
            [
                "0:0", "2:0", "0:1", "1:1", "0:3", "0:4", "1:2", "0:5", "0:6"
            ]
        );
        let flags: Vec<(bool, bool)> = l.iter().map(|t| (t.default, t.forced)).collect();
        assert_eq!(
            flags,
            [
                (true, false),
                (true, false),
                (false, false),
                (false, false),
                (false, false),
                (true, true),
                (false, false),
                (false, true),
                (false, false)
            ]
        );
        assert_eq!(voice_of_title("Двоголосе закадрове"), Some(VoiceType::Dvo));
    }
}
