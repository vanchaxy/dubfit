//! Track roles: one role per pool track, derived from the layout and the
//! fits, the ops that set a role, and the Track roles screen's response
//! (`track_roles`) with names, suggestions, title previews, warnings with
//! their actions and the order check.

use std::collections::BTreeMap;

use mux::{AudioTitle, StreamFacts};
use project::{
    Op, OutputTrack, PoolStream, ProjectState, SourceEntry, SourceKind, StreamKind, TrackId,
    Treatment, split_track_id, suggest, track_id,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::layout_mux::{audio_title, sub_title_with};
use crate::pool::{arrange, default_entry, lang_name, original_lang};

/// What happens to a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Others are fitted against it, and it is in the output.
    ReferenceKeep,
    /// Others are fitted against it; not in the output.
    Reference,
    Keep,
    Fit,
    Sync,
    Compatibility,
    Drop,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::ReferenceKeep => "reference_keep",
            Role::Reference => "reference",
            Role::Keep => "keep",
            Role::Fit => "fit",
            Role::Sync => "sync",
            Role::Compatibility => "compatibility",
            Role::Drop => "drop",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "reference_keep" => Role::ReferenceKeep,
            "reference" => Role::Reference,
            "keep" => Role::Keep,
            "fit" => Role::Fit,
            "sync" => Role::Sync,
            "compatibility" => Role::Compatibility,
            "drop" => Role::Drop,
            _ => return None,
        })
    }

    /// The words the UI shows.
    pub fn label(self) -> &'static str {
        match self {
            Role::ReferenceKeep => "Reference + Keep",
            Role::Reference => "Reference only",
            Role::Keep => "Keep as is",
            Role::Fit => "Fit to reference",
            Role::Sync => "Sync",
            Role::Compatibility => "Compatibility copy",
            Role::Drop => "Drop",
        }
    }

    pub fn in_output(self) -> bool {
        !matches!(self, Role::Reference | Role::Drop)
    }
}

/// Whether a fit of a track in the output uses `track` as its reference.
pub fn is_reference(st: &ProjectState, track: &str) -> bool {
    st.active_fit_ids()
        .iter()
        .any(|f| st.fits.get(f).is_some_and(|x| x.reference == track))
}

/// The role of a pool track or a derived layout track.
pub fn role_of(st: &ProjectState, track: &str) -> Role {
    let entry = st.output_track(track);
    if is_reference(st, track) {
        return if entry.is_some() {
            Role::ReferenceKeep
        } else {
            Role::Reference
        };
    }
    match entry.map(|e| &e.treatment) {
        None => Role::Drop,
        Some(Treatment::PassThrough) => Role::Keep,
        Some(Treatment::Fit) => Role::Fit,
        Some(Treatment::SubSync) => Role::Sync,
        Some(Treatment::Derived { .. }) => Role::Compatibility,
    }
}

/// The roles a track may take.
pub fn role_options(st: &ProjectState, track: &str) -> Vec<Role> {
    if st
        .output_track(track)
        .is_some_and(|e| matches!(e.treatment, Treatment::Derived { .. }))
    {
        return vec![Role::Compatibility, Role::Drop];
    }
    let Some((src, Some(p))) = st.pool_stream(track) else {
        return vec![];
    };
    let is_base = st.base == Some(src.id);
    match p.kind {
        StreamKind::Video if is_base && first_video(src) == Some(p.index) => vec![Role::Keep],
        StreamKind::Video => vec![Role::Drop, Role::Keep],
        StreamKind::Audio if is_reference(st, track) => {
            vec![Role::ReferenceKeep, Role::Reference]
        }
        StreamKind::Audio if is_base && mux::lang::same(&p.lang, "ukr") => {
            vec![Role::Keep, Role::Fit, Role::Drop]
        }
        // Another language of the base can become the reference of the
        // fits, e.g. English for a voice-over made on it.
        StreamKind::Audio if is_base && reference_candidate(st, track) => {
            vec![Role::Keep, Role::Drop, Role::ReferenceKeep, Role::Reference]
        }
        StreamKind::Audio if is_base => vec![Role::Keep, Role::Drop],
        StreamKind::Audio => vec![Role::Fit, Role::Drop],
        StreamKind::Subtitles if is_base => vec![Role::Keep, Role::Drop],
        StreamKind::Subtitles => vec![Role::Sync, Role::Keep, Role::Drop],
    }
}

/// A base audio track that may be chosen as a reference from its own row:
/// one of the reference check's candidates while there are fits.
fn reference_candidate(st: &ProjectState, track: &str) -> bool {
    !st.active_fit_ids().is_empty() && crate::refcheck::candidates(st).iter().any(|t| t == track)
}

/// The fits that follow a reference picked on its own row: those whose
/// reference the user hasn't chosen (still a suggestion); all fits when
/// every one was chosen by hand is refused.
fn fits_for_new_reference(st: &ProjectState, track: &str) -> Vec<String> {
    st.active_fit_ids()
        .into_iter()
        .filter(|f| f != track)
        .filter(|f| st.suggestions_of(f).contains_key(suggest::REFERENCE))
        .collect()
}

fn first_video(src: &SourceEntry) -> Option<u32> {
    src.streams
        .iter()
        .flatten()
        .find(|s| s.kind == StreamKind::Video)
        .map(|s| s.index)
}

/// The track id of a fitted track's compatibility copy.
pub fn compat_id(track: &str) -> TrackId {
    format!("{track}#compat")
}

/// Whether a codec needs (TrueHD) or is offered (DTS) a compatibility copy
/// when fitted.
fn wants_compat(p: &PoolStream) -> Option<bool> {
    match p.codec.as_str() {
        "truehd" | "mlp" => Some(true),
        "dts" => Some(false),
        _ => None,
    }
}

/// The ops that give `track` `role` (empty when it already has it). The
/// caller applies them as one history node.
pub fn role_ops(
    st: &ProjectState,
    track: &str,
    role: Role,
    reference: Option<&str>,
) -> Result<Vec<Op>, String> {
    let current = role_of(st, track);
    let original = original_lang(st);
    let entry = st.output_track(track).cloned();
    if role == Role::Compatibility {
        return compat_ops(st, track);
    }
    if matches!(
        entry.as_ref().map(|e| &e.treatment),
        Some(Treatment::Derived { .. })
    ) {
        return match role {
            Role::Drop => Ok(vec![Op::ExcludeTrack {
                track: track.to_string(),
            }]),
            _ => Err("a compatibility copy can only be kept or dropped".into()),
        };
    }
    let (src, p) = match st.pool_stream(track) {
        Some((src, Some(p))) => (src, p),
        _ => return Err(format!("no pool track {track}")),
    };
    let referenced = is_reference(st, track);
    match role {
        Role::Fit if p.kind != StreamKind::Audio => {
            return Err(format!("{track} is not audio: only audio can be fitted"));
        }
        Role::Sync if p.kind != StreamKind::Subtitles => {
            return Err(format!(
                "{track} is not a subtitle track: only subtitles are synced"
            ));
        }
        Role::Reference | Role::ReferenceKeep if !referenced => {
            let fits = if reference_candidate(st, track) {
                fits_for_new_reference(st, track)
            } else {
                vec![]
            };
            if fits.is_empty() {
                return Err(format!(
                    "no fitted track uses {track} as its reference: choose it as a fit's sync reference first"
                ));
            }
            // Keep or drop the track itself, then move the fits to it.
            let keep = if role == Role::ReferenceKeep {
                Role::Keep
            } else {
                Role::Drop
            };
            let mut ops = Vec::new();
            // The original language is read from the default fit's
            // reference otherwise: keep it where it is.
            if st.settings.original_lang.is_none()
                && let Some(l) = original.clone()
            {
                let mut settings = st.settings.clone();
                settings.original_lang = Some(l);
                ops.push(Op::SetSettings { settings });
            }
            ops.extend(role_ops(st, track, keep, None)?);
            ops.extend(fits.into_iter().map(|f| Op::SetReference {
                track: f,
                reference: track.to_string(),
            }));
            return Ok(ops);
        }
        Role::Fit | Role::Sync if referenced => {
            return Err(format!(
                "{track} is the reference of a fitted track: change that fit's reference first"
            ));
        }
        _ => {}
    }
    let mut ops = Vec::new();
    let want = match role {
        Role::Keep | Role::ReferenceKeep => Some(Treatment::PassThrough),
        Role::Fit => Some(Treatment::Fit),
        Role::Sync => Some(Treatment::SubSync),
        Role::Drop | Role::Reference => None,
        Role::Compatibility => unreachable!("handled above"),
    };
    match (&entry, want.clone()) {
        (Some(_), None) => ops.push(Op::ExcludeTrack {
            track: track.to_string(),
        }),
        (None, None) => {}
        (Some(e), Some(t)) => {
            if e.treatment != t {
                ops.push(Op::SetTreatment {
                    track: track.to_string(),
                    treatment: t.clone(),
                });
            }
        }
        (None, Some(t)) => {
            let mut e = default_entry(src, p, st.base == Some(src.id));
            e.treatment = t.clone();
            let r = if t == Treatment::Fit {
                st.fits
                    .get(track)
                    .map(|f| f.reference.clone())
                    .or_else(|| reference.map(str::to_string))
                    .or_else(|| st.default_reference(original.as_deref()))
            } else {
                None
            };
            ops.push(Op::IncludeTrack {
                entry: e,
                at: None,
                reference: r,
            });
        }
    }
    let mut after = st.clone();
    for op in &ops {
        after = op.apply(&after).map_err(|e| e.to_string())?;
    }
    if want == Some(Treatment::Fit)
        && let Some(r) = reference
        && after.fits.get(track).is_some_and(|f| f.reference != r)
    {
        let op = Op::SetReference {
            track: track.to_string(),
            reference: r.to_string(),
        };
        after = op.apply(&after).map_err(|e| e.to_string())?;
        ops.push(op);
    }
    // A track that enters the output goes where auto-arrange puts it.
    if entry.is_none() && want.is_some() {
        let arranged = arrange(&after, original_lang(&after).as_deref());
        if let Some(to) = arranged.iter().position(|t| t.track == track)
            && after.layout_index(track) != Some(to)
        {
            ops.push(Op::MoveTrack {
                track: track.to_string(),
                to,
            });
        }
    }
    if ops.is_empty() && current == role {
        // Choosing the role it has confirms it.
        ops.push(Op::ConfirmSuggestions {
            tracks: Some(vec![track.to_string()]),
            fields: Some(vec![suggest::ROLE.to_string()]),
        });
    }
    Ok(ops)
}

fn compat_ops(st: &ProjectState, track: &str) -> Result<Vec<Op>, String> {
    let e = st
        .output_track(track)
        .filter(|e| e.treatment == Treatment::Fit)
        .ok_or_else(|| format!("{track} is not a fitted track in the output"))?;
    let p = st
        .pool_stream(track)
        .and_then(|(_, p)| p)
        .ok_or_else(|| format!("no pool track {track}"))?;
    if wants_compat(p).is_none() {
        return Err(format!(
            "{track} is {}: only fitted TrueHD and DTS tracks get a compatibility copy",
            p.codec
        ));
    }
    let id = compat_id(track);
    if st.output_track(&id).is_some() {
        return Ok(vec![]);
    }
    let mut c = OutputTrack::new(
        id,
        Treatment::Derived {
            from: track.to_string(),
            codec: "ac3".into(),
        },
        StreamKind::Audio,
        &e.lang,
    );
    c.vo_type = e.vo_type.clone();
    c.source_label = e.source_label.clone();
    c.studio = e.studio.clone();
    Ok(vec![Op::IncludeTrack {
        entry: c,
        at: st.layout_index(track).map(|i| i + 1),
        reference: None,
    }])
}

// ------------------------------------------------------------ names

/// `Студія «VoiceA»` → `VoiceA`.
fn bare_studio(s: &str) -> String {
    s.trim_start_matches("Студія")
        .trim_start_matches("Studio")
        .trim()
        .trim_matches(|c| matches!(c, '«' | '»' | '"' | '“' | '”'))
        .trim()
        .to_string()
}

/// The utp format name of a pool stream (`aac` → `AAC`).
pub fn format_name(p: &PoolStream) -> String {
    let prof = p.profile.as_deref().unwrap_or("");
    match p.codec.as_str() {
        "aac" if prof.contains("HE") => "HE-AAC",
        "aac" => "AAC",
        "ac3" => "AC-3",
        "eac3" if prof.contains("JOC") || prof.contains("Atmos") => "E-AC-3 JOC",
        "eac3" => "E-AC-3",
        "truehd" if prof.contains("Atmos") => "TrueHD Atmos",
        "truehd" | "mlp" => "TrueHD",
        "dts" if prof.contains("MA") => "DTS-HD MA",
        "dts" if prof.contains("HRA") || prof.contains("High Resolution") => "DTS-HD HRA",
        "dts" if prof.contains("Express") => "DTS Express",
        "dts" if prof.contains("ES") => "DTS-ES",
        "dts" => "DTS",
        "flac" => "FLAC",
        "opus" => "Opus",
        "mp3" => "MP3",
        c if c.starts_with("pcm") => "PCM",
        c => return c.to_uppercase(),
    }
    .to_string()
}

/// The facts a title preview is built from (format, channels, bitrate).
pub fn facts_of(p: &PoolStream) -> Option<StreamFacts> {
    (p.kind == StreamKind::Audio).then(|| StreamFacts {
        format: format_name(p),
        channels: p
            .channels
            .map(mux::title::channels_label_from_count)
            .unwrap_or_default(),
        bitrate_kbps: p.bitrate_kbps,
    })
}

/// The pages/40 title the track would get (an explicit title wins; a
/// pass-through audio track keeps a valid utp title of its own).
pub fn title_preview(t: &OutputTrack, p: Option<&PoolStream>) -> Option<String> {
    title_preview_in(t, p, &[], None)
}

/// [`title_preview`] in its layout: subtitle titles shared by several
/// tracks name their studio.
pub fn title_preview_in(
    t: &OutputTrack,
    p: Option<&PoolStream>,
    layout: &[OutputTrack],
    file_of: Option<crate::layout_mux::FileOf<'_>>,
) -> Option<String> {
    if let Some(x) = &t.title {
        return Some(x.clone());
    }
    match t.kind {
        StreamKind::Audio => {
            let f = p.and_then(facts_of).unwrap_or(StreamFacts {
                format: String::new(),
                channels: String::new(),
                bitrate_kbps: None,
            });
            let own = own_title(t, p, &f);
            Some(own.unwrap_or_else(|| audio_title(t, &f)))
        }
        StreamKind::Subtitles => Some(sub_title_with(t, layout, file_of)),
        StreamKind::Video => p.and_then(|p| p.title.clone()),
    }
}

fn own_title(t: &OutputTrack, p: Option<&PoolStream>, f: &StreamFacts) -> Option<String> {
    p.and_then(|p| p.title.clone())
        .filter(|_| t.treatment == Treatment::PassThrough)
        .and_then(|x| AudioTitle::parse(&x).ok())
        .filter(|x| x.check_facts(f).is_empty())
        .map(|x| x.to_string())
}

/// The track's name in the main UI: "Japanese audio", "Ukrainian MVO
/// (VoiceA)", "Japanese audio (jap.aac)", "English subtitles — Full".
pub fn track_name(st: &ProjectState, track: &str) -> String {
    if let Some(e) = st.output_track(track)
        && let Treatment::Derived { from, .. } = &e.treatment
    {
        return format!("{} — compatibility copy", track_name(st, from));
    }
    let Some((src, Some(p))) = st.pool_stream(track) else {
        return "Unknown track".into();
    };
    let e = st.output_track(track);
    let is_base = st.base == Some(src.id);
    let lang = e.map_or(p.lang.as_str(), |e| e.lang.as_str());
    let file = src.file_name();
    let raw = src.kind != SourceKind::Container;
    match p.kind {
        StreamKind::Video if is_base => "Video".into(),
        StreamKind::Video => format!("Video ({file})"),
        StreamKind::Audio => {
            let vo = e.and_then(|e| e.vo_type.clone()).or_else(|| {
                (mux::lang::same(lang, "ukr"))
                    .then(|| p.title.as_deref().and_then(crate::pool::voice_of_title))
                    .flatten()
                    .map(|v| v.as_str().to_string())
            });
            let ukr = mux::lang::same(lang, "ukr");
            let commentary = e.map_or(p.commentary, |e| e.commentary);
            let head = match (&vo, ukr, commentary) {
                (_, _, true) => format!("{} commentary", lang_name(lang)),
                (Some(v), true, _) => format!("Ukrainian {v}"),
                _ => format!("{} audio", lang_name(lang)),
            };
            let label = e
                .and_then(|e| {
                    e.studio
                        .clone()
                        .map(|s| bare_studio(&s))
                        .or(e.source_label.clone())
                })
                .filter(|s| !s.is_empty());
            match (is_base, raw, label) {
                (true, _, Some(l)) if ukr => format!("{head} ({l})"),
                (true, ..) => head,
                (false, true, _) => format!("{head} ({file})"),
                (false, false, Some(l)) => format!("{head} ({l})"),
                (false, false, None) => format!("{head} ({file})"),
            }
        }
        StreamKind::Subtitles => {
            let kind = e.and_then(|e| e.sub_kind.clone()).unwrap_or_else(|| {
                crate::pool::sub_kind_of(p.title.as_deref(), p.forced)
                    .as_str()
                    .to_string()
            });
            let kind = if kind == "Forced" && looks_signs(p.title.as_deref()) {
                "Signs & songs".to_string()
            } else {
                kind
            };
            let head = format!("{} subtitles — {kind}", lang_name(lang));
            if is_base {
                head
            } else {
                format!("{head} ({file})")
            }
        }
    }
}

fn looks_signs(title: Option<&str>) -> bool {
    title.is_some_and(|t| {
        let l = t.to_lowercase();
        l.contains("signs") || l.contains("напис")
    })
}

/// The reference's name as the Sync reference column shows it.
pub fn reference_name(st: &ProjectState, track: &str) -> String {
    let n = track_name(st, track);
    match split_track_id(track) {
        Some((sid, _)) if st.base == Some(sid) => format!("{n} (base)"),
        _ => n,
    }
}

/// The small line under a track's name ("AAC 2.0 · 212 kbps").
fn caption(st: &ProjectState, src: &SourceEntry, p: &PoolStream, lang: &str) -> String {
    let mut v: Vec<String> = Vec::new();
    match p.kind {
        StreamKind::Video => {
            v.push(p.codec.to_uppercase());
            if let Some(wh) = &p.width_height {
                v.push(wh.replace('x', "×"));
            }
            if let Some(f) = p.fps {
                v.push(format!("{} fps", trim_num(f, 3)));
            }
        }
        StreamKind::Audio => {
            let f = facts_of(p).expect("audio");
            v.push(format!("{} {}", f.format, f.channels).trim().to_string());
            if let Some(b) = p.bitrate_kbps {
                v.push(format!("{b} kbps"));
            }
            if st.base == Some(src.id)
                && original_lang(st).is_some_and(|o| mux::lang::same(&o, lang))
            {
                v.push("original language".into());
            }
        }
        StreamKind::Subtitles => {
            v.push(match p.codec.as_str() {
                "subrip" => "SRT".into(),
                "hdmv_pgs_subtitle" => "PGS".into(),
                c => c.to_uppercase(),
            });
        }
    }
    v.join(" · ")
}

fn trim_num(x: f64, places: usize) -> String {
    let s = format!("{x:.places$}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ------------------------------------------------------------ response

/// An action that resolves a warning: an MCP tool with its arguments, or
/// a UI-local action (`ui_add_files`, `ui_focus`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleAction {
    pub label: String,
    pub tool: String,
    pub args: Value,
}

fn act(label: &str, tool: &str, args: Value) -> RoleAction {
    RoleAction {
        label: label.into(),
        tool: tool.into(),
        args,
    }
}

/// A warning about the layout with its fix.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleWarning {
    /// `blocked`, `warning` or `info`.
    pub severity: String,
    pub text: String,
    #[serde(default)]
    pub track: Option<String>,
    pub actions: Vec<RoleAction>,
}

/// A rule hint on the row that breaks the rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowHint {
    pub text: String,
    pub actions: Vec<RoleAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefChoice {
    pub track: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleRow {
    pub track: String,
    /// `video`, `audio`, `subtitles`.
    pub kind: StreamKind,
    pub name: String,
    pub caption: String,
    pub role: Role,
    pub role_label: String,
    pub role_options: Vec<Role>,
    pub in_output: bool,
    /// 1-based output position.
    pub position: Option<usize>,
    pub reference: Option<RefChoice>,
    pub reference_options: Vec<RefChoice>,
    /// How many fits in the output use this track as their reference.
    pub referenced_by: usize,
    pub lang: String,
    pub lang_name: String,
    pub vo_type: Option<String>,
    pub source_label: Option<String>,
    pub studio: Option<String>,
    pub sub_kind: Option<String>,
    pub translator: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub commentary: bool,
    /// Explicit title (`None` = automatic).
    pub title: Option<String>,
    pub title_preview: Option<String>,
    /// A valid utp title of the source stream, kept for pass-through audio.
    pub own_title: Option<String>,
    /// The track's title in its file, as it was.
    #[serde(default)]
    pub pool_title: Option<String>,
    /// A fit: how closely it matches each base audio track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_base: Option<crate::refcheck::BestBase>,
    pub facts: Option<StreamFacts>,
    /// Field → reason for every guessed value.
    pub suggested: BTreeMap<String, String>,
    /// Field → reason for values the release needs and nobody set.
    pub needs: BTreeMap<String, String>,
    pub hints: Vec<RowHint>,
    /// The original language of the release.
    pub original: bool,
    /// Copied from the base (in sync with its video).
    pub base: bool,
    /// A synced subtitle track: the fitted audio it follows.
    #[serde(default)]
    pub follows: Option<RefChoice>,
    /// The fitted audio tracks (any file) it can be linked to.
    #[serde(default)]
    pub follow_options: Vec<RefChoice>,
    /// A synced subtitle track: its method ("Synced to").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_sync: Option<SubSyncView>,
}

/// A synced subtitle track's method as Track roles shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubSyncView {
    /// The method in effect: `follow`, `follow_speech`, `base_subs`,
    /// `speech`, `manual` (times as delivered when the offset is 0) or
    /// `pass_through`.
    pub method: String,
    /// Chosen by the cascade (the user left it on automatic).
    pub auto: bool,
    /// The manual offset, ms.
    #[serde(default)]
    pub offset_ms: f64,
    /// A Forced (signs) track: never synced to speech.
    pub forced: bool,
    /// The base has subtitle tracks to align to.
    pub base_subs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleGroup {
    pub source: u32,
    pub file_name: String,
    pub base: bool,
    /// `container`, `audio`, `subtitles`.
    pub kind: SourceKind,
    pub title: String,
    pub caption: String,
    pub rows: Vec<RoleRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleCounts {
    pub tracks: usize,
    pub in_output: usize,
    pub dropped: usize,
    pub with_suggestions: usize,
    pub suggested_values: usize,
    pub needs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterOption {
    /// `base`, `none` or a source id.
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderCheck {
    pub follows_rules: bool,
    /// Passed checks, in words.
    pub checks: Vec<String>,
    /// The utp order (track ids).
    pub arranged: Vec<String>,
}

/// Everything the Track roles screen shows (`track_roles`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackRoles {
    pub groups: Vec<RoleGroup>,
    pub counts: RoleCounts,
    /// No suggestions left.
    pub confirmed: bool,
    pub original_lang: Option<String>,
    pub chapters: String,
    pub chapter_options: Vec<ChapterOption>,
    pub warnings: Vec<RoleWarning>,
    pub order: OrderCheck,
    /// Fits not compared with the base's audio tracks yet: the screen runs
    /// the reference check on them (filled by `with_follows`).
    #[serde(default)]
    pub reference_check_pending: Vec<String>,
    /// Audio in the output with no known bitrate: the screen measures it.
    #[serde(default)]
    pub bitrate_missing: Vec<String>,
}

fn row(st: &ProjectState, src: &SourceEntry, p: &PoolStream) -> RoleRow {
    let id = track_id(src.id, p.index);
    let e = st.output_track(&id);
    let role = role_of(st, &id);
    let lang = e.map_or(p.lang.clone(), |e| e.lang.clone());
    let mut suggested = st.suggestions_of(&id);
    if e.is_some_and(|e| e.lang_suggested) && !suggested.contains_key(suggest::LANG) {
        suggested.insert(suggest::LANG.into(), "Language guessed".into());
    }
    let mut needs = BTreeMap::new();
    let mut hints = Vec::new();
    if role.in_output() && p.kind != StreamKind::Video && (lang == "und" || lang.is_empty()) {
        needs.insert(
            suggest::LANG.to_string(),
            "Nothing in the file says it. Choose the language.".to_string(),
        );
    }
    if role.in_output()
        && p.kind == StreamKind::Audio
        && mux::lang::same(&lang, "ukr")
        && e.is_some_and(|e| e.vo_type.is_none() && !e.commentary)
    {
        needs.insert(
            suggest::VO_TYPE.to_string(),
            "Nothing in the file says it. Listen and choose.".to_string(),
        );
        hints.push(RowHint {
            text: "Type needed for the title".into(),
            actions: vec![act(
                "Set type",
                "ui_focus",
                json!({ "track": id, "field": "vo_type" }),
            )],
        });
    }
    let fit_ref = e
        .filter(|e| e.treatment == Treatment::Fit)
        .and_then(|_| st.fits.get(&id))
        .map(|f| RefChoice {
            track: f.reference.clone(),
            name: reference_name(st, &f.reference),
        });
    let reference_options = if p.kind == StreamKind::Audio {
        st.sources
            .iter()
            .flat_map(|s| {
                s.streams
                    .iter()
                    .flatten()
                    .filter(|x| x.kind == StreamKind::Audio)
                    .map(move |x| track_id(s.id, x.index))
            })
            .filter(|t| *t != id)
            .map(|t| RefChoice {
                name: reference_name(st, &t),
                track: t,
            })
            .collect()
    } else {
        vec![]
    };
    let referenced_by = st
        .active_fit_ids()
        .iter()
        .filter(|f| st.fits.get(*f).is_some_and(|x| x.reference == id))
        .count();
    let facts = facts_of(p);
    let shown = e
        .cloned()
        .unwrap_or_else(|| default_entry(src, p, st.base == Some(src.id)));
    RoleRow {
        track: id.clone(),
        kind: p.kind,
        name: track_name(st, &id),
        caption: caption(st, src, p, &lang),
        role,
        role_label: role.label().into(),
        role_options: role_options(st, &id),
        in_output: e.is_some(),
        position: st.layout_index(&id).map(|i| i + 1),
        reference: fit_ref,
        reference_options,
        referenced_by,
        lang_name: lang_name(&lang),
        lang,
        vo_type: shown.vo_type.clone(),
        source_label: shown.source_label.clone(),
        studio: shown.studio.clone(),
        sub_kind: shown.sub_kind.clone(),
        translator: shown.translator.clone(),
        default: e.is_some_and(|e| e.default),
        forced: e.is_some_and(|e| e.forced),
        commentary: shown.commentary,
        title: e.and_then(|e| e.title.clone()),
        title_preview: e.and_then(|e| {
            let file = |id: &str| st.pool_stream(id).map(|(s, _)| s.file_name());
            title_preview_in(
                e,
                Some(p),
                &st.layout.iter().cloned().collect::<Vec<_>>(),
                Some(&file),
            )
        }),
        own_title: facts.as_ref().and_then(|f| {
            own_title(
                &OutputTrack {
                    treatment: Treatment::PassThrough,
                    ..shown.clone()
                },
                Some(p),
                f,
            )
        }),
        pool_title: p.title.clone().filter(|t| !t.trim().is_empty()),
        best_base: None,
        facts,
        suggested,
        needs,
        hints,
        original: st.base == Some(src.id)
            && p.kind == StreamKind::Audio
            && original_lang(st).is_some_and(|o| mux::lang::same(&o, &p.lang)),
        base: st.base == Some(src.id),
        follows: None,
        follow_options: vec![],
        sub_sync: None,
    }
}

fn group_title(st: &ProjectState, src: &SourceEntry) -> (String, String) {
    let n = src.streams.as_ref().map_or(0, |s| s.len());
    let tracks = if n == 1 {
        "1 track".to_string()
    } else {
        format!("{n} tracks")
    };
    let file = src.file_name();
    if st.base == Some(src.id) {
        let title = release_title_guess(&src.file_name());
        (title, format!("{file} · {tracks}"))
    } else {
        let kind = match src.kind {
            SourceKind::Container => "Release",
            SourceKind::Audio => "Raw audio",
            SourceKind::Subtitles => "Raw subtitles",
        };
        (file, format!("{kind} · {tracks}"))
    }
}

/// A readable title from a release file name:
/// `Anna's.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv` → `Anna's Example
/// Show S01E01 · BDRip 1080p`.
pub fn release_title_guess(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(a, _)| a);
    let toks: Vec<&str> = stem
        .split(['.', '_', ' '])
        .filter(|t| !t.is_empty())
        .collect();
    let is_year = |t: &str| {
        t.len() == 4 && t.starts_with(['1', '2']) && t.chars().all(|c| c.is_ascii_digit())
    };
    let is_ep = |t: &str| {
        let u = t.to_ascii_uppercase();
        u.len() >= 4
            && u.starts_with('S')
            && u[1..].contains('E')
            && u[1..].replace('E', "").chars().all(|c| c.is_ascii_digit())
    };
    const SOURCES: &[&str] = &[
        "BDRip", "BDRemux", "BluRay", "WEB-DL", "WEBRip", "HDTV", "DVDRip", "HDRip", "UHD", "Remux",
    ];
    let is_res = |t: &str| {
        matches!(
            t.to_ascii_lowercase().as_str(),
            "480p" | "576p" | "720p" | "1080p" | "1080i" | "2160p" | "4k"
        )
    };
    let mut title = Vec::new();
    let mut ep = None;
    let mut extra = Vec::new();
    let mut in_title = true;
    for t in toks {
        if is_ep(t) {
            ep = Some(t.to_ascii_uppercase());
            in_title = false;
        } else if is_year(t) || is_res(t) || SOURCES.iter().any(|s| s.eq_ignore_ascii_case(t)) {
            in_title = false;
            if !is_year(t) {
                extra.push(t.to_string());
            }
        } else if in_title {
            title.push(t.to_string());
        }
    }
    let mut out = title.join(" ");
    if out.is_empty() {
        out = stem.to_string();
    }
    if let Some(e) = ep {
        out = format!("{out} {e}");
    }
    if !extra.is_empty() {
        out = format!("{out} · {}", extra.join(" "));
    }
    out
}

/// The Track roles response for the current state.
pub fn track_roles(st: &ProjectState) -> TrackRoles {
    let original = original_lang(st);
    let mut sources: Vec<&SourceEntry> = st.sources.iter().collect();
    sources.sort_by_key(|s| (st.base != Some(s.id), s.id));
    let mut groups: Vec<RoleGroup> = sources
        .iter()
        .map(|src| {
            let (title, caption) = group_title(st, src);
            RoleGroup {
                source: src.id,
                file_name: src.file_name(),
                base: st.base == Some(src.id),
                kind: src.kind,
                title,
                caption,
                rows: src
                    .streams
                    .iter()
                    .flatten()
                    .map(|p| row(st, src, p))
                    .collect(),
            }
        })
        .collect();
    // Compatibility copies sit with their fitted track's source.
    for t in st.layout.iter() {
        if let Treatment::Derived { from, .. } = &t.treatment
            && let Some((sid, _)) = split_track_id(from)
            && let Some(g) = groups.iter_mut().find(|g| g.source == sid)
        {
            let at = g
                .rows
                .iter()
                .position(|r| r.track == *from)
                .map_or(g.rows.len(), |i| i + 1);
            g.rows.insert(at, derived_row(st, t));
        }
    }
    let warnings = warnings(st, &groups, original.as_deref());
    // Row hints for the duplicate-language warning.
    for w in &warnings {
        if w.text.starts_with("Two ")
            && let Some(t) = &w.track
            && let Some(r) = groups
                .iter_mut()
                .flat_map(|g| g.rows.iter_mut())
                .find(|r| r.track == *t)
        {
            r.hints.push(RowHint {
                text: format!("Two {} audio tracks", r.lang_name),
                actions: w.actions.clone(),
            });
        }
    }
    let rows: Vec<&RoleRow> = groups.iter().flat_map(|g| g.rows.iter()).collect();
    let counts = RoleCounts {
        tracks: rows.len(),
        in_output: rows.iter().filter(|r| r.in_output).count(),
        dropped: rows.iter().filter(|r| !r.in_output).count(),
        with_suggestions: rows.iter().filter(|r| !r.suggested.is_empty()).count(),
        suggested_values: rows.iter().map(|r| r.suggested.len()).sum(),
        needs: rows.iter().map(|r| r.needs.len()).sum(),
    };
    let mut chapter_options = Vec::new();
    if let Some(b) = st.base_source() {
        chapter_options.push(ChapterOption {
            value: "base".into(),
            label: if b.chapters > 0 {
                format!("Base ({})", b.chapters)
            } else {
                "Base (none in the file)".into()
            },
        });
    }
    for s in st
        .sources
        .iter()
        .filter(|s| st.base != Some(s.id) && s.chapters > 0)
    {
        chapter_options.push(ChapterOption {
            value: s.id.to_string(),
            label: format!("{} ({})", s.file_name(), s.chapters),
        });
    }
    chapter_options.push(ChapterOption {
        value: "none".into(),
        label: "None".into(),
    });
    let chapters = match &st.chapters {
        project::ChapterChoice::Base => "base".to_string(),
        project::ChapterChoice::None => "none".to_string(),
        project::ChapterChoice::Source { source } => source.to_string(),
    };
    TrackRoles {
        confirmed: counts.with_suggestions == 0,
        counts,
        original_lang: original.clone(),
        chapters,
        chapter_options,
        order: order_check(st, original.as_deref()),
        warnings,
        groups,
        reference_check_pending: vec![],
        bitrate_missing: crate::pool::bitrate_missing(st),
    }
}

fn derived_row(st: &ProjectState, t: &OutputTrack) -> RoleRow {
    let from = match &t.treatment {
        Treatment::Derived { from, codec } => (from.clone(), codec.clone()),
        _ => unreachable!("derived rows only"),
    };
    RoleRow {
        track: t.track.clone(),
        kind: StreamKind::Audio,
        name: track_name(st, &t.track),
        caption: format!(
            "{} from the fitted track",
            from.1.to_uppercase().replace("AC3", "AC-3")
        ),
        role: Role::Compatibility,
        role_label: Role::Compatibility.label().into(),
        role_options: vec![Role::Compatibility, Role::Drop],
        in_output: true,
        position: st.layout_index(&t.track).map(|i| i + 1),
        reference: None,
        reference_options: vec![],
        referenced_by: 0,
        lang: t.lang.clone(),
        lang_name: lang_name(&t.lang),
        vo_type: t.vo_type.clone(),
        source_label: t.source_label.clone(),
        studio: t.studio.clone(),
        sub_kind: None,
        translator: None,
        default: t.default,
        forced: t.forced,
        commentary: t.commentary,
        title: t.title.clone(),
        title_preview: None,
        own_title: None,
        pool_title: None,
        best_base: None,
        facts: None,
        suggested: BTreeMap::new(),
        needs: BTreeMap::new(),
        hints: vec![],
        original: false,
        base: false,
        follows: None,
        follow_options: vec![],
        sub_sync: None,
    }
}

/// Fills the subtitle link column of synced subtitle rows: the fit each
/// follows and the fits it can follow.
pub fn with_follows(s: &crate::pipeline::Session, mut r: TrackRoles) -> TrackRoles {
    let st = s.project.state();
    let fits: Vec<RefChoice> = st
        .fit_ids()
        .into_iter()
        .map(|f| RefChoice {
            name: track_name(st, &f),
            track: f,
        })
        .collect();
    r.reference_check_pending = crate::refcheck::pending(s);
    for row in r.groups.iter_mut().flat_map(|g| g.rows.iter_mut()) {
        if row.role == Role::Fit {
            row.best_base = crate::refcheck::result_of(s, &row.track);
        }
        if row.kind == StreamKind::Subtitles && row.role == Role::Sync {
            row.follows = s.sub_follows(&row.track).map(|f| RefChoice {
                name: track_name(st, &f),
                track: f,
            });
            row.follow_options = fits.clone();
            let set = st
                .sub_syncs
                .get(&row.track)
                .map_or(project::SubSyncMethod::Auto, |x| x.method.clone());
            let auto = set == project::SubSyncMethod::Auto;
            let m = if auto {
                crate::subsync::auto_method(st, &row.track).unwrap_or(set)
            } else {
                set
            };
            row.sub_sync = Some(SubSyncView {
                method: m.name().to_string(),
                auto,
                offset_ms: match m {
                    project::SubSyncMethod::Manual { offset_ms, .. } => offset_ms,
                    _ => 0.0,
                },
                forced: crate::subsync::is_forced_sub(st, &row.track),
                base_subs: !s.base_subtitle_tracks(Some(&row.track)).is_empty(),
            });
        }
    }
    r
}

fn set_role(track: &str, role: Role) -> Value {
    json!({ "track": track, "role": role.as_str() })
}

fn warnings(st: &ProjectState, groups: &[RoleGroup], original: Option<&str>) -> Vec<RoleWarning> {
    let rows: Vec<&RoleRow> = groups.iter().flat_map(|g| g.rows.iter()).collect();
    let out: Vec<&&RoleRow> = rows.iter().filter(|r| r.in_output).collect();
    let mut v = Vec::new();
    if st.base.is_none() {
        return v;
    }
    let audio_out: Vec<&&&RoleRow> = out.iter().filter(|r| r.kind == StreamKind::Audio).collect();
    if !audio_out.iter().any(|r| mux::lang::same(&r.lang, "ukr")) {
        v.push(RoleWarning {
            severity: "blocked".into(),
            text: "No Ukrainian audio in the output. A utp release needs at least one Ukrainian track."
                .into(),
            track: None,
            actions: vec![act("Add a dub…", "ui_add_files", json!({}))],
        });
    }
    let videos: Vec<&&&RoleRow> = out.iter().filter(|r| r.kind == StreamKind::Video).collect();
    if videos.len() > 1 {
        let second = videos.iter().find(|r| !r.base).unwrap_or(&videos[1]);
        v.push(RoleWarning {
            severity: "warning".into(),
            text: "Two videos in the output — the release keeps one.".into(),
            track: Some(second.track.clone()),
            actions: vec![act(
                "Drop the second",
                "track_role_set",
                set_role(&second.track, Role::Drop),
            )],
        });
    } else if videos.is_empty()
        && let Some(b) = rows.iter().find(|r| r.base && r.kind == StreamKind::Video)
    {
        v.push(RoleWarning {
            severity: "warning".into(),
            text: "No video in the output — the release keeps the base video.".into(),
            track: Some(b.track.clone()),
            actions: vec![act(
                "Keep the base video",
                "track_role_set",
                set_role(&b.track, Role::Keep),
            )],
        });
    }
    for r in &audio_out {
        if r.needs.contains_key(suggest::VO_TYPE) {
            v.push(RoleWarning {
                severity: "warning".into(),
                text: format!(
                    "{} has no type (DUB / MVO / DVO / SVO). The utp title needs it.",
                    r.name
                ),
                track: Some(r.track.clone()),
                actions: vec![act(
                    "Set type",
                    "ui_focus",
                    json!({ "track": r.track, "field": "vo_type" }),
                )],
            });
        }
    }
    // Two audio tracks of one non-Ukrainian language, while either role is
    // still a suggestion.
    let mut by_lang: BTreeMap<String, Vec<&&&RoleRow>> = BTreeMap::new();
    for r in &audio_out {
        if !mux::lang::same(&r.lang, "ukr") && r.role != Role::Compatibility && !r.commentary {
            by_lang.entry(r.lang.clone()).or_default().push(r);
        }
    }
    for (lang, rs) in by_lang {
        if rs.len() < 2 || !rs.iter().any(|r| r.suggested.contains_key(suggest::ROLE)) {
            continue;
        }
        // Every extra track gets its own Drop (three English tracks need
        // two drops; the count is said).
        let extras: Vec<&&&RoleRow> = {
            let v: Vec<&&&RoleRow> = rs.iter().copied().filter(|r| !r.base).collect();
            if v.len() == rs.len() {
                v[1..].to_vec()
            } else {
                v
            }
        };
        let extra = extras[0];
        let names: Vec<String> = rs
            .iter()
            .map(|r| {
                if r.base {
                    "the base's".to_string()
                } else {
                    st.pool_stream(&r.track)
                        .map(|(s, _)| s.file_name())
                        .unwrap_or_else(|| r.name.clone())
                }
            })
            .collect();
        let mut actions: Vec<_> = extras
            .iter()
            .map(|x| {
                let file = st
                    .pool_stream(&x.track)
                    .map(|(s, _)| s.file_name())
                    .unwrap_or_else(|| x.name.clone());
                act(
                    &format!("Drop {file}"),
                    "track_role_set",
                    set_role(&x.track, Role::Drop),
                )
            })
            .collect();
        let count = match rs.len() {
            2 => "Two".to_string(),
            3 => "Three".to_string(),
            4 => "Four".to_string(),
            n => n.to_string(),
        };
        let last = names.len() - 1;
        let listed = if last == 0 {
            names[0].clone()
        } else {
            format!("{} and {}", names[..last].join(", "), names[last])
        };
        actions.push(act(
            if rs.len() == 2 { "Keep both" } else { "Keep all" },
            "suggestions_confirm",
            json!({ "tracks": rs.iter().map(|r| r.track.clone()).collect::<Vec<_>>(), "fields": ["role"] }),
        ));
        v.push(RoleWarning {
            severity: "warning".into(),
            text: format!(
                "{count} {} audio tracks go to the output: {listed}. Usually one is enough.",
                lang_name(&lang),
            ),
            track: Some(extra.track.clone()),
            actions,
        });
    }
    if !original.is_some_and(|o| mux::lang::same(o, "eng")) {
        for r in rows.iter().filter(|r| {
            r.base
                && r.kind == StreamKind::Audio
                && !r.in_output
                && mux::lang::same(&r.lang, "eng")
                && r.suggested.contains_key(suggest::ROLE)
        }) {
            v.push(RoleWarning {
                severity: "info".into(),
                text: "English audio is dropped. If you keep it, utp puts it after the Ukrainian tracks."
                    .into(),
                track: Some(r.track.clone()),
                actions: vec![act("Keep English audio", "track_role_set", set_role(&r.track, Role::Keep))],
            });
        }
    }
    for r in &audio_out {
        if r.role == Role::Fit
            && let Some((_, Some(p))) = st.pool_stream(&r.track)
            && let Some(mandatory) = wants_compat(p)
            && st.output_track(&compat_id(&r.track)).is_none()
        {
            v.push(RoleWarning {
                severity: if mandatory { "warning" } else { "info" }.into(),
                text: if mandatory {
                    format!(
                        "{} (TrueHD) needs a compatibility copy (utp p4 §5.4.4).",
                        r.name
                    )
                } else {
                    format!(
                        "{} (DTS) may get a compatibility copy (utp p4 §5.4.5).",
                        r.name
                    )
                },
                track: Some(r.track.clone()),
                actions: vec![act(
                    "Add compatibility copy",
                    "track_role_set",
                    set_role(&r.track, Role::Compatibility),
                )],
            });
        }
    }
    let oc = order_check(st, original);
    if !oc.follows_rules {
        let first_audio = st.layout.iter().find(|t| t.kind == StreamKind::Audio);
        let has_ukr = st
            .layout
            .iter()
            .any(|t| t.kind == StreamKind::Audio && mux::lang::same(&t.lang, "ukr"));
        let defaults = st
            .layout
            .iter()
            .filter(|t| t.kind == StreamKind::Audio && t.default)
            .count();
        let text = match first_audio {
            Some(a) if has_ukr && !mux::lang::same(&a.lang, "ukr") => format!(
                "Ukrainian audio must come first — {} is above it.",
                track_name(st, &a.track)
            ),
            _ if defaults > 1 => "Only the first audio may be Default.".to_string(),
            _ => "The output order or flags differ from the utp rules.".to_string(),
        };
        v.push(RoleWarning {
            severity: "warning".into(),
            text,
            track: None,
            actions: vec![act(
                "Arrange by utp rules",
                "layout_auto_arrange",
                json!({}),
            )],
        });
    }
    v
}

fn order_check(st: &ProjectState, original: Option<&str>) -> OrderCheck {
    let arranged = arrange(st, original);
    let same = arranged.len() == st.layout.len()
        && arranged
            .iter()
            .zip(st.layout.iter())
            .all(|(a, b)| a.track == b.track && a.default == b.default && a.forced == b.forced);
    let mut checks = Vec::new();
    if same {
        let ukr: Vec<String> = st
            .layout
            .iter()
            .filter(|t| t.kind == StreamKind::Audio && mux::lang::same(&t.lang, "ukr"))
            .map(|t| track_name(st, &t.track))
            .collect();
        if !ukr.is_empty() {
            checks.push(format!(
                "Ukrainian audio first ({}), original language after.",
                ukr.join(", then ")
            ));
        }
        checks.push("Default on the first video and the first audio only.".into());
        let forced: Vec<String> = st
            .layout
            .iter()
            .filter(|t| t.kind == StreamKind::Subtitles && t.forced)
            .map(|t| track_name(st, &t.track))
            .collect();
        checks.push(if forced.is_empty() {
            "No forced subtitles.".into()
        } else {
            format!("Forced only on {}.", forced.join(" and "))
        });
    }
    OrderCheck {
        follows_rules: same,
        checks,
        arranged: arranged.into_iter().map(|t| t.track).collect(),
    }
}

/// A one-line label of a role change for the history ("Role of Japanese
/// audio (jap.aac): Drop").
pub fn role_change_label(st: &ProjectState, track: &str, role: Role) -> String {
    if role == Role::Compatibility {
        return format!("Add a compatibility copy of {}", track_name(st, track));
    }
    format!("Role of {}: {}", track_name(st, track), role.label())
}

/// A plain-language history label for a layout op: track names instead of
/// ids. `None` for ops this does not cover.
pub fn op_label(st: &ProjectState, op: &Op) -> Option<String> {
    let n = |t: &str| track_name(st, t);
    Some(match op {
        Op::RemoveSource { id } => format!(
            "Remove {}",
            st.source(*id)
                .map_or_else(|| "a file".into(), |s| s.file_name())
        ),
        Op::IncludeTrack { entry, .. } => format!("Add {} to the output", n(&entry.track)),
        Op::ExcludeTrack { track } => format!("Drop {}", n(track)),
        Op::MoveTrack { track, .. } => format!("Move {}", n(track)),
        Op::SetLayout { .. } => "Reorder the output tracks".into(),
        Op::SetTrackProps { track, props } => {
            let what: Vec<&str> = [
                (props.lang.is_some(), "language"),
                (props.title.is_some(), "title"),
                (props.default.is_some() || props.forced.is_some(), "flags"),
                (props.vo_type.is_some(), "type"),
                (props.source_label.is_some(), "source"),
                (props.studio.is_some(), "studio"),
                (props.sub_kind.is_some(), "type"),
                (props.translator.is_some(), "translator"),
            ]
            .into_iter()
            .filter_map(|(on, w)| on.then_some(w))
            .collect();
            format!(
                "Set {} of {}",
                if what.is_empty() {
                    "properties".to_string()
                } else {
                    what.join(", ")
                },
                n(track)
            )
        }
        Op::SetTreatment { track, .. } => format!("Change the role of {}", n(track)),
        Op::SetReference { track, reference } => {
            format!("Fit {} to {}", n(track), reference_name(st, reference))
        }
        Op::SetChapters { .. } => "Change chapters".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use project::{Op, SourceEntry, SourceKind};

    fn ps(index: u32, kind: StreamKind, lang: &str, title: Option<&str>) -> PoolStream {
        PoolStream {
            index,
            kind,
            codec: match kind {
                StreamKind::Video => "hevc",
                StreamKind::Audio => "aac",
                StreamKind::Subtitles => "ass",
            }
            .into(),
            lang: lang.into(),
            title: title.map(str::to_string),
            default: false,
            forced: false,
            commentary: false,
            channels: (kind == StreamKind::Audio).then_some(2),
            sample_rate: None,
            bitrate_kbps: (kind == StreamKind::Audio).then_some(192),
            delay_ms: 0.0,
            width_height: None,
            fps: None,
            mkv_id: Some(index),
            profile: None,
            lang_guess: None,
        }
    }

    fn src(id: u32, path: &str, kind: SourceKind, streams: Vec<PoolStream>) -> SourceEntry {
        SourceEntry {
            id,
            path: path.into(),
            kind,
            streams: Some(streams),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        }
    }

    /// Base (video, ukr MVO, eng, jpn, 2 subtitles) with `jap.aac` fitted
    /// and `ukr.aac` fitted, by the same ops `add_source` uses.
    fn fixture() -> ProjectState {
        let mut base = src(
            0,
            "/m/Show.S01E01.mkv",
            SourceKind::Container,
            vec![
                ps(0, StreamKind::Video, "und", None),
                ps(
                    1,
                    StreamKind::Audio,
                    "ukr",
                    Some("Ukrainian | AAC | 2.0 | 212 kbps | MVO | VoiceA"),
                ),
                ps(
                    2,
                    StreamKind::Audio,
                    "eng",
                    Some("English | AAC | 2.0 | 113 kbps"),
                ),
                ps(3, StreamKind::Audio, "jpn", None),
                ps(4, StreamKind::Subtitles, "ukr", Some("Ukrainian | Forced")),
                ps(5, StreamKind::Subtitles, "eng", Some("English | Full")),
            ],
        );
        base.streams.as_mut().unwrap()[1].bitrate_kbps = Some(212);
        let mut jap = ps(0, StreamKind::Audio, "und", None);
        jap.lang_guess = Some("jpn".into());
        let mut ukr = ps(0, StreamKind::Audio, "und", None);
        ukr.lang_guess = Some("ukr".into());
        let mut st = ProjectState::default();
        for (s, is_base) in [
            (base, true),
            (src(1, "/m/jap.aac", SourceKind::Audio, vec![jap]), false),
            (src(2, "/m/ukr.aac", SourceKind::Audio, vec![ukr]), false),
        ] {
            st = Op::AddSource { source: s.clone() }.apply(&st).unwrap();
            let original = original_lang(&st);
            for e in crate::pool::default_includes(&st, &s, is_base, original.as_deref()) {
                let reference = (e.treatment == Treatment::Fit)
                    .then(|| st.default_reference(original.as_deref()))
                    .flatten();
                st = Op::IncludeTrack {
                    entry: e,
                    at: None,
                    reference,
                }
                .apply(&st)
                .unwrap();
            }
            st = Op::SetLayout {
                layout: arrange(&st, original.as_deref()),
            }
            .apply(&st)
            .unwrap();
            let tracks: Vec<String> = s
                .streams
                .iter()
                .flatten()
                .map(|p| track_id(s.id, p.index))
                .collect();
            let sug: Vec<_> = tracks
                .iter()
                .flat_map(|t| crate::pool::suggestions_for(&st, t))
                .collect();
            st = Op::SetSuggestions { suggestions: sug }.apply(&st).unwrap();
        }
        st
    }

    fn row_of<'a>(r: &'a TrackRoles, t: &str) -> &'a RoleRow {
        r.groups
            .iter()
            .flat_map(|g| g.rows.iter())
            .find(|x| x.track == t)
            .unwrap()
    }

    /// On a base without subtitles a Forced track with nothing to follow
    /// keeps its times (manual), never speech; a Full one gets speech; a
    /// speech method on the Forced one is refused.
    #[test]
    fn forced_subtitles_never_get_speech() {
        let base = src(
            0,
            "/m/Show.S01E01.mkv",
            SourceKind::Container,
            vec![
                ps(0, StreamKind::Video, "und", None),
                ps(1, StreamKind::Audio, "jpn", None),
            ],
        );
        let mut signs = ps(0, StreamKind::Subtitles, "ukr", Some("Forced"));
        signs.forced = true;
        let full = ps(0, StreamKind::Subtitles, "ukr", Some("Full"));
        let mut st = ProjectState::default();
        for (s, is_base) in [
            (base, true),
            (
                src(1, "/m/signs.ass", SourceKind::Subtitles, vec![signs]),
                false,
            ),
            (
                src(2, "/m/full.ass", SourceKind::Subtitles, vec![full]),
                false,
            ),
        ] {
            st = Op::AddSource { source: s.clone() }.apply(&st).unwrap();
            let original = original_lang(&st);
            for e in crate::pool::default_includes(&st, &s, is_base, original.as_deref()) {
                st = Op::IncludeTrack {
                    entry: e,
                    at: None,
                    reference: None,
                }
                .apply(&st)
                .unwrap();
            }
        }
        if !crate::subsync::is_forced_sub(&st, "1:0") {
            st = Op::SetTrackProps {
                track: "1:0".into(),
                props: project::TrackProps {
                    sub_kind: Some(Some("Forced".into())),
                    ..Default::default()
                },
            }
            .apply(&st)
            .unwrap();
        }
        assert!(crate::subsync::is_forced_sub(&st, "1:0"));
        assert!(!crate::subsync::is_forced_sub(&st, "2:0"));
        assert_eq!(
            crate::subsync::auto_method(&st, "1:0").unwrap(),
            project::SubSyncMethod::Manual {
                offset_ms: 0.0,
                ratio: None
            }
        );
        assert_eq!(
            crate::subsync::auto_method(&st, "2:0").unwrap(),
            project::SubSyncMethod::Speech { reference: None }
        );
        let w = crate::subsync::forced_speech_refusal(&st, "1:0").unwrap();
        assert!(w.contains("signs don't follow speech"), "{w}");
        assert_eq!(crate::subsync::forced_speech_refusal(&st, "2:0"), None);
    }

    #[test]
    fn subtitles_of_a_dub_file_wait_for_its_analysis() {
        let mut st = fixture();
        let dub = src(
            3,
            "/m/dub.mkv",
            SourceKind::Container,
            vec![
                ps(0, StreamKind::Audio, "ukr", Some("DUB")),
                ps(1, StreamKind::Subtitles, "ukr", Some("Full")),
            ],
        );
        st = Op::AddSource {
            source: dub.clone(),
        }
        .apply(&st)
        .unwrap();
        let original = original_lang(&st);
        for e in crate::pool::default_includes(&st, &dub, false, original.as_deref()) {
            let reference = (e.treatment == Treatment::Fit)
                .then(|| st.default_reference(original.as_deref()))
                .flatten();
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference,
            }
            .apply(&st)
            .unwrap();
        }
        // The automatic method follows the dub of the same file, which has
        // no edit list yet: the sync waits for its analysis.
        assert_eq!(
            crate::subsync::auto_follow_fit(&st, "3:1").as_deref(),
            Some("3:0")
        );
        assert_eq!(
            crate::subsync::waits_for_fit(&st, "3:1").as_deref(),
            Some("3:0")
        );
        // The base's own subtitles follow nothing and never wait.
        assert_eq!(crate::subsync::auto_follow_fit(&st, "0:4"), None);
        assert_eq!(crate::subsync::waits_for_fit(&st, "0:4"), None);
        // A method that follows nothing doesn't wait either.
        let st2 = Op::SetSubSync {
            track: "3:1".into(),
            method: project::SubSyncMethod::BaseSubs { reference: None },
        }
        .apply(&st)
        .unwrap();
        assert_eq!(crate::subsync::waits_for_fit(&st2, "3:1"), None);
    }

    #[test]
    fn original_titles_and_measured_bitrates_show() {
        let st = fixture();
        let r = track_roles(&st);
        // The file's own title, as it was.
        assert_eq!(
            row_of(&r, "0:5").pool_title.as_deref(),
            Some("English | Full")
        );
        assert_eq!(row_of(&r, "1:0").pool_title, None);
        assert!(r.bitrate_missing.is_empty());
        // A stream without a bitrate is listed, and a measured one fills
        // the title.
        let mut st2 = st.clone();
        st2.sources[1].streams.as_mut().unwrap()[0].bitrate_kbps = None;
        assert_eq!(crate::pool::bitrate_missing(&st2), ["1:0"]);
        let st3 = Op::SetStreamBitrate {
            track: "1:0".into(),
            bitrate_kbps: 303,
        }
        .apply(&st2)
        .unwrap();
        assert!(crate::pool::bitrate_missing(&st3).is_empty());
        assert_eq!(
            st3.pool_stream("1:0").unwrap().1.unwrap().bitrate_kbps,
            Some(303)
        );
        assert!(
            Op::SetStreamBitrate {
                track: "1:9".into(),
                bitrate_kbps: 1
            }
            .apply(&st2)
            .is_err()
        );
    }

    #[test]
    fn another_base_language_can_become_the_reference() {
        let st = fixture();
        // English and Japanese are candidates; both fits still have the
        // unchecked guess.
        assert_eq!(crate::refcheck::candidates(&st), ["0:2", "0:3"]);
        assert_eq!(
            role_options(&st, "0:2"),
            [Role::Keep, Role::Drop, Role::ReferenceKeep, Role::Reference]
        );
        // The base's Ukrainian audio is no candidate.
        assert!(!role_options(&st, "0:1").contains(&Role::Reference));
        let mut after = st.clone();
        for op in role_ops(&st, "0:2", Role::ReferenceKeep, None).unwrap() {
            after = op.apply(&after).unwrap();
        }
        for f in ["1:0", "2:0"] {
            assert_eq!(after.fits[f].reference, "0:2", "{f}");
        }
        assert_eq!(role_of(&after, "0:2"), Role::ReferenceKeep);
        assert_eq!(role_of(&after, "0:3"), Role::Keep);
        // The original language stays Japanese.
        assert_eq!(after.settings.original_lang.as_deref(), Some("jpn"));
        assert_eq!(original_lang(&after).as_deref(), Some("jpn"));
        // Fits whose reference was picked by hand don't move: none left.
        assert!(role_ops(&after, "0:3", Role::Reference, None).is_err());
        // Reference only: English leaves the output.
        let mut only = st.clone();
        for op in role_ops(&st, "0:2", Role::Reference, None).unwrap() {
            only = op.apply(&only).unwrap();
        }
        assert_eq!(role_of(&only, "0:2"), Role::Reference);
    }

    #[test]
    fn first_use_roles_and_suggestions() {
        let st = fixture();
        let r = track_roles(&st);
        let roles: Vec<(&str, Role)> = r
            .groups
            .iter()
            .flat_map(|g| g.rows.iter())
            .map(|x| (x.track.as_str(), x.role))
            .collect();
        assert_eq!(
            roles,
            [
                ("0:0", Role::Keep),
                ("0:1", Role::Keep),
                ("0:2", Role::Drop),
                ("0:3", Role::ReferenceKeep),
                ("0:4", Role::Keep),
                ("0:5", Role::Keep),
                ("1:0", Role::Fit),
                ("2:0", Role::Fit),
            ]
        );
        assert_eq!(row_of(&r, "0:1").name, "Ukrainian MVO (VoiceA)");
        assert_eq!(row_of(&r, "0:3").name, "Japanese audio");
        assert_eq!(row_of(&r, "1:0").name, "Japanese audio (jap.aac)");
        assert_eq!(row_of(&r, "2:0").name, "Ukrainian audio (ukr.aac)");
        assert_eq!(row_of(&r, "0:4").name, "Ukrainian subtitles — Forced");
        // Fits against the base's Japanese audio, suggested.
        for t in ["1:0", "2:0"] {
            let x = row_of(&r, t);
            assert_eq!(x.reference.as_ref().unwrap().name, "Japanese audio (base)");
            assert!(x.suggested.contains_key("reference"), "{t}");
            assert!(x.suggested.contains_key("role"), "{t}");
        }
        assert_eq!(row_of(&r, "1:0").lang, "jpn");
        assert_eq!(
            row_of(&r, "1:0").suggested["lang"],
            "Language from the file name “jap.aac”"
        );
        assert_eq!(row_of(&r, "2:0").lang, "ukr");
        assert!(row_of(&r, "2:0").needs.contains_key("vo_type"));
        assert_eq!(
            row_of(&r, "0:3").suggested["role"],
            "Japanese is the original language of this release"
        );
        assert_eq!(
            row_of(&r, "0:1").suggested["role"],
            "Kept: already in sync with the base video"
        );
        assert!(row_of(&r, "0:2").suggested["role"].starts_with("Not the original language"));
        assert!(row_of(&r, "0:0").suggested.is_empty());
        assert!(row_of(&r, "0:4").suggested.is_empty());
        // Titles: the base MVO keeps its own utp title.
        assert_eq!(
            row_of(&r, "0:1").title_preview.as_deref(),
            Some("Ukrainian | AAC | 2.0 | 212 kbps | MVO | VoiceA")
        );
        assert_eq!(
            row_of(&r, "1:0").title_preview.as_deref(),
            Some("Japanese | AAC | 2.0 | 192 kbps")
        );
        assert_eq!(
            row_of(&r, "2:0").title_preview.as_deref(),
            Some("Ukrainian | AAC | 2.0 | 192 kbps")
        );
        assert_eq!(
            row_of(&r, "0:4").title_preview.as_deref(),
            Some("Ukrainian | Forced")
        );
        assert!(!r.confirmed);
        assert_eq!(r.counts.tracks, 8);
        assert_eq!(r.counts.in_output, 7);
        // Warnings, each with an action.
        let texts: Vec<&str> = r.warnings.iter().map(|w| w.text.as_str()).collect();
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Ukrainian audio (ukr.aac) has no type")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Two Japanese audio tracks")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("English audio is dropped")),
            "{texts:?}"
        );
        assert!(r.warnings.iter().all(|w| !w.actions.is_empty()));
        assert!(r.order.follows_rules, "{:?}", r.order);
    }

    /// Three tracks of one language say three and offer a Drop for each
    /// extra one; after one drop the warning names the two left.
    #[test]
    fn three_of_one_language_each_with_its_drop() {
        let mut st = fixture();
        let mut jap2 = ps(0, StreamKind::Audio, "und", None);
        jap2.lang_guess = Some("jpn".into());
        let s3 = src(3, "/m/jap2.aac", SourceKind::Audio, vec![jap2]);
        st = Op::AddSource { source: s3.clone() }.apply(&st).unwrap();
        let original = original_lang(&st);
        for e in crate::pool::default_includes(&st, &s3, false, original.as_deref()) {
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: None,
            }
            .apply(&st)
            .unwrap();
        }
        let sug = crate::pool::suggestions_for(&st, "3:0");
        st = Op::SetSuggestions { suggestions: sug }.apply(&st).unwrap();
        let r = track_roles(&st);
        let w = r
            .warnings
            .iter()
            .find(|w| w.text.contains("Japanese audio tracks"))
            .unwrap_or_else(|| panic!("{:?}", r.warnings));
        assert!(
            w.text.starts_with(
                "Three Japanese audio tracks go to the output: the base's, jap.aac and jap2.aac"
            ),
            "{}",
            w.text
        );
        let drops: Vec<&str> = w
            .actions
            .iter()
            .map(|a| a.label.as_str())
            .filter(|l| l.starts_with("Drop"))
            .collect();
        assert_eq!(drops, vec!["Drop jap.aac", "Drop jap2.aac"]);
        assert_eq!(w.actions.last().unwrap().label, "Keep all");
        for op in role_ops(&st, "1:0", Role::Drop, None).unwrap() {
            st = op.apply(&st).unwrap();
        }
        let r = track_roles(&st);
        let w = r
            .warnings
            .iter()
            .find(|w| w.text.contains("Japanese audio tracks"))
            .unwrap();
        assert!(
            w.text
                .starts_with("Two Japanese audio tracks go to the output: the base's and jap2.aac"),
            "{}",
            w.text
        );
        assert_eq!(
            w.actions
                .iter()
                .filter(|a| a.label.starts_with("Drop"))
                .count(),
            1
        );
    }

    #[test]
    fn role_mapping_both_ways() {
        let st = fixture();
        // Drop jap.aac: one Exclude; the role is then drop; undo = before.
        let ops = role_ops(&st, "1:0", Role::Drop, None).unwrap();
        assert_eq!(ops.len(), 1);
        let s2 = Op::Batch { ops }.apply(&st).unwrap();
        assert_eq!(role_of(&s2, "1:0"), Role::Drop);
        assert!(!s2.suggestions_of("1:0").contains_key("role"));
        // The fit's work is kept: fit again restores it, placed by the rules.
        let ops = role_ops(&s2, "1:0", Role::Fit, None).unwrap();
        let s3 = Op::Batch { ops }.apply(&s2).unwrap();
        assert_eq!(role_of(&s3, "1:0"), Role::Fit);
        assert_eq!(s3.fits["1:0"].reference, "0:3");
        assert_eq!(
            arrange(&s3, Some("jpn"))
                .iter()
                .map(|t| t.track.clone())
                .collect::<Vec<_>>(),
            s3.layout
                .iter()
                .map(|t| t.track.clone())
                .collect::<Vec<_>>()
        );
        // Keep English: included as pass-through after the Ukrainian tracks.
        let ops = role_ops(&st, "0:2", Role::Keep, None).unwrap();
        let s4 = Op::Batch { ops }.apply(&st).unwrap();
        assert_eq!(role_of(&s4, "0:2"), Role::Keep);
        let pos = |t: &str| s4.layout_index(t).unwrap();
        assert!(pos("0:2") > pos("2:0") && pos("0:2") < pos("0:3"));
        // The reference: only reference roles; reference only = excluded.
        assert_eq!(
            role_options(&st, "0:3"),
            [Role::ReferenceKeep, Role::Reference]
        );
        let ops = role_ops(&st, "0:3", Role::Reference, None).unwrap();
        let s5 = Op::Batch { ops }.apply(&st).unwrap();
        assert_eq!(role_of(&s5, "0:3"), Role::Reference);
        assert!(s5.output_track("0:3").is_none());
        // Base Ukrainian: keep / fit / drop; fit it, then keep again.
        assert_eq!(
            role_options(&st, "0:1"),
            [Role::Keep, Role::Fit, Role::Drop]
        );
        let ops = role_ops(&st, "0:1", Role::Fit, None).unwrap();
        let s6 = Op::Batch { ops }.apply(&st).unwrap();
        assert_eq!(role_of(&s6, "0:1"), Role::Fit);
        let ops = role_ops(&s6, "0:1", Role::Keep, None).unwrap();
        assert_eq!(
            role_of(&Op::Batch { ops }.apply(&s6).unwrap(), "0:1"),
            Role::Keep
        );
        // Refusals.
        assert!(role_ops(&st, "0:4", Role::Fit, None).is_err());
        assert!(role_ops(&st, "1:0", Role::Sync, None).is_err());
        assert!(role_ops(&st, "1:0", Role::Reference, None).is_err());
        assert!(role_ops(&st, "1:0", Role::Compatibility, None).is_err());
        // Choosing the role a track has confirms that suggestion.
        let ops = role_ops(&st, "2:0", Role::Fit, None).unwrap();
        let s7 = Op::Batch { ops }.apply(&st).unwrap();
        assert!(!s7.suggestions_of("2:0").contains_key("role"));
        assert!(s7.suggestions_of("2:0").contains_key("lang"));
        // A fit with a chosen reference.
        let ops = role_ops(&s2, "1:0", Role::Fit, Some("0:1")).unwrap();
        let s8 = Op::Batch { ops }.apply(&s2).unwrap();
        assert_eq!(s8.fits["1:0"].reference, "0:1");
    }

    #[test]
    fn confirm_and_edits_clear_suggestions() {
        let st = fixture();
        let n = track_roles(&st).counts.with_suggestions;
        assert!(n >= 5, "{n}");
        // Editing the language confirms it.
        let s2 = Op::SetTrackProps {
            track: "1:0".into(),
            props: project::TrackProps {
                lang: Some("jpn".into()),
                ..Default::default()
            },
        }
        .apply(&st)
        .unwrap();
        assert!(
            !row_of(&track_roles(&s2), "1:0")
                .suggested
                .contains_key("lang")
        );
        // One track, then all.
        let s3 = Op::ConfirmSuggestions {
            tracks: Some(vec!["2:0".into()]),
            fields: None,
        }
        .apply(&st)
        .unwrap();
        assert!(row_of(&track_roles(&s3), "2:0").suggested.is_empty());
        assert!(!row_of(&track_roles(&s3), "1:0").suggested.is_empty());
        let s4 = Op::ConfirmSuggestions {
            tracks: None,
            fields: None,
        }
        .apply(&st)
        .unwrap();
        let r = track_roles(&s4);
        assert!(r.confirmed, "{:?}", r.counts);
        assert_eq!(r.counts.suggested_values, 0);
        // The warnings that only apply to suggestions are gone; the type is
        // still needed.
        assert!(
            !r.warnings
                .iter()
                .any(|w| w.text.starts_with("Two Japanese"))
        );
        assert!(r.warnings.iter().any(|w| w.text.contains("has no type")));
        // Setting the type gives the name and the title.
        let s5 = Op::SetTrackProps {
            track: "2:0".into(),
            props: project::TrackProps {
                vo_type: Some(Some("DVO".into())),
                ..Default::default()
            },
        }
        .apply(&s4)
        .unwrap();
        let x = track_roles(&s5);
        assert_eq!(row_of(&x, "2:0").name, "Ukrainian DVO (ukr.aac)");
        assert_eq!(
            row_of(&x, "2:0").title_preview.as_deref(),
            Some("Ukrainian | AAC | 2.0 | 192 kbps | DVO")
        );
        assert!(row_of(&x, "2:0").needs.is_empty());
    }

    #[test]
    fn blocked_without_ukrainian_audio_and_order_warning() {
        let st = fixture();
        let mut s = st.clone();
        for t in ["0:1", "2:0"] {
            s = Op::Batch {
                ops: role_ops(&s, t, Role::Drop, None).unwrap(),
            }
            .apply(&s)
            .unwrap();
        }
        let r = track_roles(&s);
        let w = r.warnings.iter().find(|w| w.severity == "blocked").unwrap();
        assert_eq!(w.actions[0].tool, "ui_add_files");
        // Moving the Japanese audio first breaks the order.
        let s2 = Op::MoveTrack {
            track: "0:3".into(),
            to: 0,
        }
        .apply(&st)
        .unwrap();
        let r2 = track_roles(&s2);
        assert!(!r2.order.follows_rules);
        let w = r2
            .warnings
            .iter()
            .find(|w| w.actions[0].tool == "layout_auto_arrange")
            .unwrap();
        assert!(
            w.text.starts_with("Ukrainian audio must come first"),
            "{}",
            w.text
        );
    }

    #[test]
    fn release_titles_from_file_names() {
        assert_eq!(
            release_title_guess("Anna's.Example.Show.S01E01.2012.BDRip.1080p.x265.mkv"),
            "Anna's Example Show S01E01 · BDRip 1080p"
        );
        assert_eq!(
            release_title_guess("Movie.2019.WEB-DL.2160p.mkv"),
            "Movie · WEB-DL 2160p"
        );
        assert_eq!(release_title_guess("base.mkv"), "base");
    }

    #[test]
    fn compatibility_copy_of_a_fitted_truehd() {
        let mut st = fixture();
        let mut thd = ps(0, StreamKind::Audio, "ukr", Some("Дубляж"));
        thd.codec = "truehd".into();
        thd.channels = Some(8);
        let s = src(3, "/m/dub.thd", SourceKind::Audio, vec![thd]);
        st = Op::AddSource { source: s.clone() }.apply(&st).unwrap();
        for e in crate::pool::default_includes(&st, &s, false, Some("jpn")) {
            st = Op::IncludeTrack {
                entry: e,
                at: None,
                reference: Some("0:3".into()),
            }
            .apply(&st)
            .unwrap();
        }
        let r = track_roles(&st);
        let w = r
            .warnings
            .iter()
            .find(|w| w.text.contains("compatibility copy"))
            .unwrap();
        assert_eq!(w.severity, "warning");
        let ops = role_ops(&st, "3:0", Role::Compatibility, None).unwrap();
        let s2 = Op::Batch { ops }.apply(&st).unwrap();
        assert_eq!(role_of(&s2, "3:0#compat"), Role::Compatibility);
        assert_eq!(
            s2.layout_index("3:0#compat"),
            s2.layout_index("3:0").map(|i| i + 1)
        );
        let r2 = track_roles(&s2);
        assert!(
            !r2.warnings
                .iter()
                .any(|w| w.text.contains("compatibility copy"))
        );
        assert_eq!(
            row_of(&r2, "3:0#compat").name,
            "Ukrainian DUB (dub.thd) — compatibility copy"
        );
    }
}
