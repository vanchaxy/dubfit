//! Season mode: source groups, episode matching, templates (a layout
//! pattern) and batch apply.
//!
//! A **season** is a small JSON manifest (`Name.dubseason`) next to one
//! ordinary project per episode (`Name.episodes/S01E01.dubfit`, …), so
//! every episode keeps its own history, undo and jobs, and the single-
//! episode pipeline runs unchanged.
//!
//! * **Groups** are the season's source folders or file lists: the `base`
//!   group (the videos that define each episode's timeline) and any number
//!   of extra groups (a Ukrainian release, raw dubs, subtitles).
//! * **Episode matching** pairs files across groups by `SxxEyy` in the
//!   file (or folder) name, then by duration, then by a chromaprint
//!   similarity of the first 5 minutes; ambiguities are listed.
//! * A **template** is made from a finished episode: the layout pattern
//!   (source group + stream selector + treatment + reference + track
//!   properties + subtitle method, per output track), the chapter choice,
//!   the structure (intro/outro cuts, ad breaks as fractions of runtime),
//!   signatures of every accepted cut (ads, jingles, credits), the fill
//!   policy, the encode profile, the naming, the review decisions and the
//!   accept thresholds. Templates are versioned; applying one never
//!   touches rendered episodes unless forced.
//! * **Apply** runs one job per episode: sources → layout pattern →
//!   analysis of every fit → signature labelling (+ optional ad
//!   detection) → template decisions (actor `Auto`, undoable) → subtitle
//!   syncs → render plan. Whatever the template cannot decide is an
//!   **exception** of the dashboard.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use edl::{EdlItem, Mode, ReviewItem, ReviewKind};
use project::{
    Actor, ChapterChoice, Op, OutputTrack, PoolStream, Settings, SourceEntry, StreamKind,
    SubSyncMethod, Treatment,
};
use serde::{Deserialize, Serialize};

use crate::pipeline::Session;

pub const SEASON_VERSION: u32 = 1;
/// Project meta key of an episode's last template application.
pub const META_RESULT: &str = "season_result";

/// Role of a source group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupRole {
    /// The base videos (one per episode, the output timeline).
    Base,
    /// Any other files (releases, raw audio, subtitles).
    Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceGroup {
    pub name: String,
    pub role: GroupRole,
    /// Folder scanned for media files (non-recursive), if any.
    #[serde(default)]
    pub dir: Option<PathBuf>,
    /// Explicit files (added to the folder's).
    #[serde(default)]
    pub files: Vec<PathBuf>,
    /// Only files whose name contains this (case-insensitive).
    #[serde(default)]
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeFile {
    pub path: PathBuf,
    /// `name`, `duration` or `fingerprint`.
    pub matched_by: String,
    #[serde(default)]
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonEpisode {
    /// `S01E03`.
    pub id: String,
    pub season: u32,
    pub episode: u32,
    /// Group name → file.
    pub files: BTreeMap<String, EpisodeFile>,
    /// The episode's project file.
    pub project: PathBuf,
    #[serde(default)]
    pub ambiguities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Season {
    pub version: u32,
    pub name: String,
    pub settings: Settings,
    pub groups: Vec<SourceGroup>,
    pub episodes: Vec<SeasonEpisode>,
    /// Every template version (newest last).
    pub templates: Vec<Template>,
    #[serde(default)]
    pub active_template: Option<u32>,
    /// Files no episode could take.
    #[serde(default)]
    pub unmatched: Vec<PathBuf>,
    /// Files put into an episode by hand: they win over matching.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assigned: Vec<Assignment>,
    #[serde(skip)]
    pub path: PathBuf,
}

/// A file put into an episode's group by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assignment {
    pub file: PathBuf,
    pub episode: String,
    pub group: String,
}

// ------------------------------------------------------------ templates

/// Which stream of a source a track pattern takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamSelector {
    pub kind: StreamKind,
    pub lang: String,
    #[serde(default)]
    pub codec: Option<String>,
    /// The template episode's title (matched case-insensitively when the
    /// kind + language is ambiguous).
    #[serde(default)]
    pub title: Option<String>,
    /// Index among the source's streams of the same kind and language.
    pub nth: usize,
}

impl StreamSelector {
    pub fn of(src: &SourceEntry, s: &PoolStream) -> Self {
        let nth = src
            .streams
            .iter()
            .flatten()
            .filter(|x| x.kind == s.kind && x.lang == s.lang && x.index < s.index)
            .count();
        Self {
            kind: s.kind,
            lang: s.lang.clone(),
            codec: Some(s.codec.clone()),
            title: s.title.clone(),
            nth,
        }
    }

    /// The matching stream, or why there is none / several.
    pub fn pick<'a>(&self, src: &'a SourceEntry) -> std::result::Result<&'a PoolStream, String> {
        let same: Vec<&PoolStream> = src
            .streams
            .iter()
            .flatten()
            .filter(|x| x.kind == self.kind && x.lang == self.lang)
            .collect();
        if same.is_empty() {
            return Err(format!(
                "no {:?} stream in '{}' with language {}",
                self.kind,
                src.file_name(),
                self.lang
            ));
        }
        if same.len() == 1 {
            return Ok(same[0]);
        }
        if let Some(t) = &self.title {
            let by_title: Vec<&PoolStream> = same
                .iter()
                .copied()
                .filter(|x| {
                    x.title
                        .as_deref()
                        .is_some_and(|y| y.eq_ignore_ascii_case(t))
                })
                .collect();
            if by_title.len() == 1 {
                return Ok(by_title[0]);
            }
        }
        same.get(self.nth).copied().ok_or_else(|| {
            format!(
                "{} {:?}/{} streams in '{}', the template wants #{}",
                same.len(),
                self.kind,
                self.lang,
                src.file_name(),
                self.nth + 1
            )
        })
    }
}

/// One output track of the layout pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackPattern {
    /// Source group.
    pub group: String,
    pub selector: StreamSelector,
    /// `pass_through`, `fit`, `sub_sync` (derived tracks follow their fit).
    pub treatment: String,
    /// A fit's reference: (group, selector).
    #[serde(default)]
    pub reference: Option<(String, StreamSelector)>,
    /// The output track's properties (the track id is filled per episode).
    /// Its Default/Forced flags are not applied: every episode's flags come
    /// from the utp arrangement of its own tracks, then `flags`.
    pub entry: OutputTrack,
    #[serde(default)]
    pub sub_method: Option<SubSyncMethod>,
    /// The template episode's flag choices on top of the utp arrangement.
    #[serde(default, skip_serializing_if = "FlagChoice::is_empty")]
    pub flags: FlagChoice,
}

/// A flag the template episode set differently from the utp arrangement
/// while still satisfying the rules (a user choice, applied per episode
/// only where it still satisfies them).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FlagChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced: Option<bool>,
}

impl FlagChoice {
    pub fn is_empty(&self) -> bool {
        self.default.is_none() && self.forced.is_none()
    }

    fn set(&mut self, field: &str, v: bool) {
        match field {
            "Default" => self.default = Some(v),
            _ => self.forced = Some(v),
        }
    }

    fn fields(&self) -> Vec<(&'static str, bool)> {
        let mut v = Vec::new();
        if let Some(d) = self.default {
            v.push(("Default", d));
        }
        if let Some(f) = self.forced {
            v.push(("Forced", f));
        }
        v
    }
}

fn flag_of(t: &OutputTrack, field: &str) -> bool {
    if field == "Default" {
        t.default
    } else {
        t.forced
    }
}

fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

/// `layout` with `field` of `track` set to `v`, when that breaks no utp
/// flag rule `layout` keeps; else the rules it would break.
fn try_flag(
    layout: &[OutputTrack],
    track: &str,
    field: &str,
    v: bool,
) -> std::result::Result<Vec<OutputTrack>, Vec<String>> {
    let before = crate::pool::flag_findings(layout);
    let mut l = layout.to_vec();
    let Some(t) = l.iter_mut().find(|t| t.track == track) else {
        return Ok(l);
    };
    if field == "Default" {
        t.default = v;
    } else {
        t.forced = v;
    }
    let new: Vec<String> = crate::pool::flag_findings(&l)
        .into_iter()
        .filter(|f| !before.contains(f))
        .collect();
    if new.is_empty() { Ok(l) } else { Err(new) }
}

/// The template episode's flag choices (track → choice): its flags that
/// differ from the utp arrangement of its own tracks and still satisfy the
/// rules. Flags that break them are not carried; each gives a note.
pub fn template_flag_choices(
    st: &project::ProjectState,
) -> (BTreeMap<String, FlagChoice>, Vec<String>) {
    let original = crate::pool::original_lang(st);
    let mut arranged = crate::pool::arrange(st, original.as_deref());
    let mut choices: BTreeMap<String, FlagChoice> = BTreeMap::new();
    let mut notes = Vec::new();
    for t in &st.layout {
        for field in ["Default", "Forced"] {
            let Some(a) = arranged.iter().find(|a| a.track == t.track) else {
                continue;
            };
            let (mine, rule) = (flag_of(t, field), flag_of(a, field));
            if mine == rule {
                continue;
            }
            match try_flag(&arranged, &t.track, field, mine) {
                Ok(l) => {
                    arranged = l;
                    choices.entry(t.track.clone()).or_default().set(field, mine);
                }
                Err(why) => notes.push(format!(
                    "{} has {field} {} on the template episode, which breaks the utp rules ({}): the template leaves it to the rules",
                    crate::roles::track_name(st, &t.track),
                    on_off(mine),
                    why.join("; ")
                )),
            }
        }
    }
    (choices, notes)
}

/// An episode's output layout: the utp arrangement of `st`'s tracks, then
/// each template flag choice that still satisfies the rules; a choice that
/// breaks them is left out and becomes a `layout` exception.
pub fn arrange_with_choices(
    st: &project::ProjectState,
    choices: &[(String, FlagChoice)],
) -> (Vec<OutputTrack>, Vec<Exception>) {
    let original = crate::pool::original_lang(st);
    let mut layout = crate::pool::arrange(st, original.as_deref());
    let mut ex = Vec::new();
    for (track, c) in choices {
        for (field, v) in c.fields() {
            let Some(a) = layout.iter().find(|a| &a.track == track) else {
                continue;
            };
            let rule = flag_of(a, field);
            if rule == v {
                continue;
            }
            match try_flag(&layout, track, field, v) {
                Ok(l) => layout = l,
                Err(why) => ex.push(Exception {
                    kind: "layout".into(),
                    message: format!(
                        "The template sets {field} {} on {}, which breaks the utp rules here ({}); kept {field} {} as the rules say",
                        on_off(v),
                        crate::roles::track_name(st, track),
                        why.join("; "),
                        on_off(rule)
                    ),
                    track: Some(track.clone()),
                    at_secs: None,
                }),
            }
        }
    }
    (layout, ex)
}

/// The template episode's structure, **for reference only**: every
/// episode's cuts, fills, offsets and speed are measured on its own, and
/// different intro/outro/ad lengths or positions are reported as info.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Structure {
    /// Matched segments of the default fit.
    pub segments: usize,
    /// Dub-only seconds at the start / end, reference-only at the start.
    pub intro_cut_secs: f64,
    pub intro_fill_secs: f64,
    pub outro_cut_secs: f64,
    /// Interior dub-only spans (ad breaks): (fraction of runtime, secs).
    pub ad_breaks: Vec<(f64, f64)>,
    /// `same`, `standard 25/23.976`, `variable`, …
    pub speed: String,
    pub runtime_secs: f64,
    /// Act-break pauses (fills on black frames) of the template episode,
    /// expected on every episode (absent in older templates).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act_break_pauses: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillPolicy {
    /// The rule: fills and mutes take the reference, with the bed gain
    /// estimated per episode and per item (never copied from the template).
    pub rule: String,
    /// Crossfade length of fills and mutes (ms).
    pub xfade_ms: f32,
    /// Sanity range (dB) from the template's fills and mutes ±6 dB: an
    /// episode's estimated gain outside it is reported as info for review,
    /// never applied.
    #[serde(default)]
    pub gain_sanity_db: Option<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodeProfile {
    pub encoder: Option<String>,
    /// `auto`, `whole` or `patches`.
    pub speed_strategy: String,
    /// A confirmed retime ratio (`num/den`).
    pub retime_ratio: Option<(i64, i64)>,
    /// Small constant drift: `auto`, `frame_copy` or `retime`.
    #[serde(default = "auto_word")]
    pub drift_plan: String,
    /// Sync limit of the drift plan choice, ms (default 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_limit_ms: Option<f64>,
}

fn auto_word() -> String {
    "auto".into()
}

impl EncodeProfile {
    /// The drift options every episode is analysed with.
    pub fn drift_options(&self) -> edl::DriftOptions {
        edl::DriftOptions {
            choice: edl::DriftChoice::parse(&self.drift_plan).unwrap_or_default(),
            sync_limit_ms: self
                .sync_limit_ms
                .unwrap_or(edl::drift::DEFAULT_SYNC_LIMIT_MS),
        }
    }
}

/// A review decision to repeat: items of the same kind/shape get the same
/// option.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionPattern {
    pub key: String,
    pub option: String,
    pub example: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    /// Minimum median PSR of every segment (auto-accept).
    pub min_psr: f64,
    /// Maximum signature bit error (of 32).
    pub signature_ber: f64,
    /// Intro/outro length differences above this are mentioned (info only,
    /// never an exception: they differ from episode to episode).
    pub structure_tol_secs: f64,
    /// Encode budget above which an episode is an exception (same-fps %).
    pub max_budget_pct: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            min_psr: 12.0,
            signature_ber: 9.0,
            structure_tol_secs: 5.0,
            max_budget_pct: 1.0,
        }
    }
}

/// An ad decision by category (never by position): e.g. a studio's
/// `channel_promo` over matched content → `mute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryDecision {
    pub category: String,
    /// `mute` or `keep`.
    pub action: String,
    /// The template episode's example (text), for the reader.
    #[serde(default)]
    pub example: String,
}

/// Ad detection when applying the template. Ads land in different places
/// in every episode, so detection always runs per episode; the template
/// only adds hints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdsProfile {
    /// Full per-episode detection (detectors 1, 2, 4: alignment, whisper +
    /// classifier, residual voice). On by default.
    pub detect: bool,
    /// Also search the template's signatures (detector 3, a hint that
    /// labels recurring station promos / credits faster).
    pub signatures: bool,
    #[serde(default)]
    pub anime_mal: bool,
    /// Decisions by category learned from the template episode (the
    /// user's / Claude's labels).
    #[serde(default)]
    pub decisions: Vec<CategoryDecision>,
}

impl Default for AdsProfile {
    fn default() -> Self {
        Self {
            detect: true,
            signatures: true,
            anime_mal: false,
            decisions: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub version: u32,
    pub from_episode: String,
    pub created_at: i64,
    pub layout: Vec<TrackPattern>,
    pub chapters: String,
    pub structure: Structure,
    pub signatures: Vec<ads::Signature>,
    pub fill: FillPolicy,
    pub encode: EncodeProfile,
    /// Naming fields (project meta `naming`).
    #[serde(default)]
    pub naming: Option<serde_json::Value>,
    pub decisions: Vec<DecisionPattern>,
    pub thresholds: Thresholds,
    pub ads: AdsProfile,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One thing a template could not decide for an episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exception {
    /// `files`, `selector`, `layout`, `review`, `sync`, `structure`,
    /// `speed`, `ads`, `budget`, `blocked`, `error`.
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub track: Option<String>,
    #[serde(default)]
    pub at_secs: Option<f64>,
}

/// The result of applying a template to one episode (also stored in the
/// episode project's meta `season_result`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeResult {
    pub episode: String,
    pub template_version: u32,
    pub applied_at: i64,
    pub exceptions: Vec<Exception>,
    /// Review items the template resolved (actor `Auto`).
    pub auto_resolved: Vec<String>,
    /// Per fit: EDL summary.
    pub fits: Vec<FitSummary>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FitSummary {
    pub track: String,
    pub segments: usize,
    pub offsets_ms: Vec<f64>,
    pub min_psr: f64,
    pub edl_items: usize,
    pub edl: String,
    pub review_open: usize,
    pub reencoded_secs: Option<f64>,
    /// The whole track is re-encoded once (a speed change).
    #[serde(default)]
    pub reencoded_whole: bool,
    pub budget_pct: Option<f64>,
    pub plan_blocked: Option<String>,
}

// ------------------------------------------------------------ season file

fn now() -> i64 {
    jobs::now() as i64
}

impl Season {
    /// Folder of the episode projects: `Name.episodes/` next to the file.
    pub fn episodes_dir(&self) -> PathBuf {
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "season".into());
        self.path.with_file_name(format!("{stem}.episodes"))
    }

    pub fn create(path: &Path, name: &str, settings: Settings) -> Result<Season> {
        if path.exists() {
            bail!("{} exists (open it instead)", path.display());
        }
        let s = Season {
            version: SEASON_VERSION,
            name: name.into(),
            settings,
            groups: vec![],
            episodes: vec![],
            templates: vec![],
            active_template: None,
            unmatched: vec![],
            assigned: vec![],
            path: path.to_owned(),
        };
        s.save()?;
        Ok(s)
    }

    pub fn open(path: &Path) -> Result<Season> {
        let b = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let mut s: Season =
            serde_json::from_slice(&b).with_context(|| format!("parsing {}", path.display()))?;
        if s.version > SEASON_VERSION {
            bail!(
                "{}: season file version {} is newer than this app",
                path.display(),
                s.version
            );
        }
        s.path = path.to_owned();
        Ok(s)
    }

    /// Atomic write (temp file + rename).
    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("dubseason.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn episode(&self, id: &str) -> Option<&SeasonEpisode> {
        let want = normalize_ep(id);
        self.episodes.iter().find(|e| {
            e.id.eq_ignore_ascii_case(id)
                || want.is_some_and(|(s, n)| (s == 0 || s == e.season) && n == e.episode)
        })
    }

    pub fn template(&self, version: Option<u32>) -> Option<&Template> {
        match version.or(self.active_template) {
            Some(v) => self.templates.iter().find(|t| t.version == v),
            None => self.templates.last(),
        }
    }

    pub fn group(&self, name: &str) -> Option<&SourceGroup> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// Group name of a file of episode `ep`.
    pub fn group_of(&self, ep: &SeasonEpisode, path: &Path) -> Option<String> {
        ep.files
            .iter()
            .find(|(_, f)| f.path == path)
            .map(|(g, _)| g.clone())
    }
}

/// `S01E03`, `e03`, `3`, `1x03` → (season or 0, episode).
pub fn normalize_ep(id: &str) -> Option<(u32, u32)> {
    let t = id.trim().to_ascii_uppercase();
    if let Some(k) = episode_key(&t) {
        return Some(k);
    }
    let digits = t.trim_start_matches(['E', 'P']);
    digits.parse::<u32>().ok().map(|n| (0, n))
}

const MEDIA_EXT: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "ts", "m2ts", "mka", "m4a", "aac", "ac3", "eac3", "ec3", "dts",
    "dtshd", "thd", "flac", "wav", "w64", "opus", "mp3", "srt", "ass", "ssa", "sup", "mks",
];

/// The media files of a group (sorted).
pub fn group_files(g: &SourceGroup) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = g.files.clone();
    if let Some(d) = &g.dir {
        for e in std::fs::read_dir(d).with_context(|| format!("reading {}", d.display()))? {
            let p = e?.path();
            let ext = p
                .extension()
                .map(|x| x.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if p.is_file() && MEDIA_EXT.contains(&ext.as_str()) {
                v.push(p);
            }
        }
    }
    if let Some(pat) = &g.pattern {
        let pat = pat.to_lowercase();
        v.retain(|p| p.to_string_lossy().to_lowercase().contains(&pat));
    }
    v.sort();
    v.dedup();
    Ok(v)
}

/// `SxxEyy` (or `1x03`, `E03`/`EP03`, `Episode 3`, ` - 03 `) in a name.
pub fn episode_key(name: &str) -> Option<(u32, u32)> {
    let u = name.to_ascii_uppercase();
    let b = u.as_bytes();
    let digits_at = |i: usize| -> (u32, usize) {
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() && j - i < 4 {
            j += 1;
        }
        (u[i..j].parse().unwrap_or(0), j - i)
    };
    let boundary = |i: usize| i == 0 || !b[i - 1].is_ascii_alphanumeric();
    // S01E02 / S1E2
    for i in 0..b.len() {
        if b[i] == b'S' && boundary(i) {
            let (s, ns) = digits_at(i + 1);
            if ns > 0 && b.get(i + 1 + ns) == Some(&b'E') {
                let (e, ne) = digits_at(i + 2 + ns);
                if ne > 0 {
                    return Some((s, e));
                }
            }
        }
    }
    // 1x03
    for i in 1..b.len() {
        if b[i] == b'X' && b[i - 1].is_ascii_digit() {
            let mut k = i;
            while k > 0 && b[k - 1].is_ascii_digit() {
                k -= 1;
            }
            let (e, ne) = digits_at(i + 1);
            if ne >= 2 && boundary(k) {
                return Some((u[k..i].parse().unwrap_or(1), e));
            }
        }
    }
    // EP03 / E03 / EPISODE 3
    for (tag, skip) in [("EPISODE ", 8usize), ("EP", 2), ("E", 1)] {
        let mut from = 0;
        while let Some(p) = u[from..].find(tag) {
            let i = from + p;
            from = i + 1;
            if !boundary(i) {
                continue;
            }
            let (e, ne) = digits_at(i + skip);
            if ne > 0
                && !b
                    .get(i + skip + ne)
                    .is_some_and(|c| c.is_ascii_alphabetic())
            {
                return Some((0, e));
            }
        }
    }
    // Anime style "Title - 03 [..]".
    if let Some(p) = u.find(" - ") {
        let (e, ne) = digits_at(p + 3);
        if (1..=3).contains(&ne) {
            return Some((0, e));
        }
    }
    None
}

/// The key of a file: its own name, else its folder's name (`e03/ukr.aac`).
pub fn file_key(p: &Path) -> Option<(u32, u32)> {
    let stem = p.file_stem()?.to_string_lossy().into_owned();
    episode_key(&stem).or_else(|| {
        p.parent()
            .and_then(|d| d.file_name())
            .and_then(|n| episode_key(&n.to_string_lossy()))
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchReport {
    pub episodes: usize,
    pub by_name: usize,
    pub by_duration: usize,
    pub by_fingerprint: usize,
    pub ambiguities: Vec<String>,
    pub unmatched: Vec<PathBuf>,
}

/// File durations (ffprobe, cached in the season cache).
fn durations(prober: &probe::Prober, files: &[PathBuf]) -> BTreeMap<PathBuf, f64> {
    files
        .iter()
        .filter_map(|p| {
            let d = prober.probe(p).ok()?.info.duration_secs?;
            Some((p.clone(), d))
        })
        .collect()
}

/// Similarity (0–1) of the first 5 minutes of two files' first audio
/// streams: 1 − best mean bit error / 16 over the windowed Hough vote.
fn fp_similarity(prober: &probe::Prober, a: &Path, b: &Path) -> Result<f64> {
    let fp = |p: &Path| -> Result<sync::fingerprint::Fingerprint> {
        let src = prober.probe(p)?;
        let st = src
            .info
            .streams
            .iter()
            .find(|s| s.kind == probe::StreamKind::Audio)
            .ok_or_else(|| anyhow!("{}: no audio", p.display()))?;
        let d = prober.decode(&src, st.index, pcm::Purpose::Analysis)?;
        let f = d.open()?;
        let x = f.as_f32().ok_or_else(|| anyhow!("analysis PCM"))?;
        let n = (300 * f.sample_rate() as usize).min(x.len());
        Ok(sync::fingerprint::fingerprint(&x[..n], f.sample_rate()))
    };
    let (fa, fb) = (fp(a)?, fp(b)?);
    let w = sync::fingerprint::coarse_windows(&fa, &fb, &Default::default());
    let best = w.iter().map(|w| w.bit_error).fold(f64::INFINITY, f64::min);
    Ok((1.0 - best / 16.0).clamp(0.0, 1.0))
}

impl Season {
    /// (Re)matches every group's files to episodes.
    /// Episode projects already created keep their path.
    pub fn match_episodes(&mut self, prober: &probe::Prober) -> Result<MatchReport> {
        let base = self
            .groups
            .iter()
            .find(|g| g.role == GroupRole::Base)
            .cloned()
            .ok_or_else(|| anyhow!("the season has no base group (season_add_group role=base)"))?;
        let mut rep = MatchReport {
            episodes: 0,
            by_name: 0,
            by_duration: 0,
            by_fingerprint: 0,
            ambiguities: vec![],
            unmatched: vec![],
        };
        let base_files = group_files(&base)?;
        let mut eps: BTreeMap<(u32, u32), SeasonEpisode> = BTreeMap::new();
        let old: BTreeMap<String, PathBuf> = self
            .episodes
            .iter()
            .map(|e| (e.id.clone(), e.project.clone()))
            .collect();
        let dir = self.episodes_dir();
        let mut keyless_base = Vec::new();
        for p in &base_files {
            match file_key(p) {
                Some((s, e)) => {
                    let s = if s == 0 { 1 } else { s };
                    let id = format!("S{s:02}E{e:02}");
                    let ep = eps.entry((s, e)).or_insert_with(|| SeasonEpisode {
                        project: old
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| dir.join(format!("{id}.dubfit"))),
                        id: id.clone(),
                        season: s,
                        episode: e,
                        files: BTreeMap::new(),
                        ambiguities: vec![],
                    });
                    if ep.files.contains_key(&base.name) {
                        ep.ambiguities
                            .push(format!("two base files for {id}: {}", p.display()));
                    } else {
                        ep.files.insert(
                            base.name.clone(),
                            EpisodeFile {
                                path: p.clone(),
                                matched_by: "name".into(),
                                confidence: 1.0,
                            },
                        );
                        rep.by_name += 1;
                    }
                }
                None => keyless_base.push(p.clone()),
            }
        }
        if !keyless_base.is_empty() {
            rep.ambiguities.push(format!(
                "{} base file(s) without an episode number: {}",
                keyless_base.len(),
                keyless_base
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            rep.unmatched.extend(keyless_base);
        }
        // Base durations only when some extra file has no episode number.
        let mut base_dur: Option<BTreeMap<PathBuf, f64>> = None;
        let season_of = eps.keys().next().map_or(1, |k| k.0);
        for g in self.groups.iter().filter(|g| g.role == GroupRole::Extra) {
            let files = group_files(g)?;
            let mut keyless = Vec::new();
            for p in &files {
                match file_key(p) {
                    Some((s, e)) => {
                        let s = if s == 0 { season_of } else { s };
                        match eps.get_mut(&(s, e)) {
                            Some(ep) if !ep.files.contains_key(&g.name) => {
                                ep.files.insert(
                                    g.name.clone(),
                                    EpisodeFile {
                                        path: p.clone(),
                                        matched_by: "name".into(),
                                        confidence: 1.0,
                                    },
                                );
                                rep.by_name += 1;
                            }
                            Some(ep) => ep.ambiguities.push(format!(
                                "two '{}' files for {}: {}",
                                g.name,
                                ep.id,
                                p.display()
                            )),
                            None => {
                                rep.unmatched.push(p.clone());
                            }
                        }
                    }
                    None => keyless.push(p.clone()),
                }
            }
            // Duration, then fingerprints, for files without a number.
            if !keyless.is_empty() {
                let base_dur = base_dur.get_or_insert_with(|| {
                    durations(
                        prober,
                        &eps.values()
                            .filter_map(|e| e.files.get(&base.name).map(|f| f.path.clone()))
                            .collect::<Vec<_>>(),
                    )
                });
                let d = durations(prober, &keyless);
                for p in keyless {
                    let Some(&dp) = d.get(&p) else {
                        rep.unmatched.push(p);
                        continue;
                    };
                    let mut cands: Vec<((u32, u32), f64)> = eps
                        .iter()
                        .filter(|(_, e)| !e.files.contains_key(&g.name))
                        .filter_map(|(k, e)| {
                            let bd = *base_dur.get(&e.files.get(&base.name)?.path)?;
                            let r = dp / bd;
                            // Same fps, or a PAL/NTSC speed-up.
                            let ok = [1.0, 25.0 / 23.976, 23.976 / 25.0, 25.0 / 24.0, 24.0 / 25.0]
                                .iter()
                                .any(|x| (r / x - 1.0).abs() < 0.004);
                            ok.then_some((*k, (r - 1.0).abs()))
                        })
                        .collect();
                    cands.sort_by(|a, b| a.1.total_cmp(&b.1));
                    let pick = match cands.len() {
                        0 => None,
                        1 => Some((cands[0].0, "duration", 0.8)),
                        _ => {
                            let mut best: Option<((u32, u32), f64)> = None;
                            for (k, _) in cands.iter().take(4) {
                                let bp = &eps[k].files[&base.name].path;
                                if let Ok(sim) = fp_similarity(prober, bp, &p)
                                    && best.is_none_or(|b| sim > b.1)
                                {
                                    best = Some((*k, sim));
                                }
                            }
                            best.filter(|b| b.1 > 0.35)
                                .map(|b| (b.0, "fingerprint", b.1))
                        }
                    };
                    match pick {
                        Some((k, how, c)) => {
                            let ep = eps.get_mut(&k).expect("candidate");
                            ep.files.insert(
                                g.name.clone(),
                                EpisodeFile {
                                    path: p.clone(),
                                    matched_by: how.into(),
                                    confidence: c,
                                },
                            );
                            if how == "duration" {
                                rep.by_duration += 1;
                            } else {
                                rep.by_fingerprint += 1;
                            }
                        }
                        None => {
                            rep.ambiguities.push(format!(
                                "'{}': no episode by duration/fingerprint ({:.1} s)",
                                p.display(),
                                dp
                            ));
                            rep.unmatched.push(p);
                        }
                    }
                }
            }
        }
        for e in eps.values() {
            for g in &self.groups {
                if !e.files.contains_key(&g.name) {
                    rep.ambiguities
                        .push(format!("{}: no file of group '{}'", e.id, g.name));
                }
            }
            rep.ambiguities.extend(e.ambiguities.iter().cloned());
        }
        rep.episodes = eps.len();
        self.episodes = eps.into_values().collect();
        self.unmatched = rep.unmatched.clone();
        self.apply_assignments();
        rep.unmatched = self.unmatched.clone();
        let filled: Vec<String> = self
            .assigned
            .iter()
            .map(|a| format!("{}: no file of group '{}'", a.episode, a.group))
            .collect();
        rep.ambiguities.retain(|x| !filled.contains(x));
        self.save()?;
        Ok(rep)
    }

    /// Puts `file` into episode `ep`'s group by hand: `group` defaults to
    /// the group whose files include it. Saved; wins over later matching.
    pub fn assign(&mut self, file: &Path, ep: &str, group: Option<&str>) -> Result<()> {
        let id = self
            .episode(ep)
            .map(|e| e.id.clone())
            .ok_or_else(|| anyhow!("the season has no episode '{ep}'"))?;
        let group = match group {
            Some(g) => {
                self.group(g)
                    .ok_or_else(|| anyhow!("the season has no group '{g}'"))?;
                g.to_string()
            }
            None => self
                .groups
                .iter()
                .find(|g| group_files(g).is_ok_and(|fs| fs.iter().any(|f| f == file)))
                .map(|g| g.name.clone())
                .ok_or_else(|| {
                    anyhow!(
                        "{} is in none of the season's groups: add its folder as a group first",
                        file.display()
                    )
                })?,
        };
        self.assigned
            .retain(|a| a.file != file && !(a.episode == id && a.group == group));
        self.assigned.push(Assignment {
            file: file.to_path_buf(),
            episode: id,
            group,
        });
        self.apply_assignments();
        self.save()
    }

    /// Applies the hand assignments to the matched episodes: each file
    /// leaves wherever matching put it and replaces its episode's file of
    /// that group (which becomes unmatched).
    fn apply_assignments(&mut self) {
        for a in self.assigned.clone() {
            self.unmatched.retain(|p| p != &a.file);
            for e in &mut self.episodes {
                e.files
                    .retain(|g, f| !(f.path == a.file && (e.id != a.episode || g != &a.group)));
            }
            let Some(ep) = self.episodes.iter_mut().find(|e| e.id == a.episode) else {
                self.unmatched.push(a.file.clone());
                continue;
            };
            let old = ep.files.insert(
                a.group.clone(),
                EpisodeFile {
                    path: a.file.clone(),
                    matched_by: "hand".into(),
                    confidence: 1.0,
                },
            );
            if let Some(o) = old
                && o.path != a.file
                && !self.assigned.iter().any(|x| x.file == o.path)
                && !self.unmatched.contains(&o.path)
            {
                self.unmatched.push(o.path);
            }
        }
    }
}

// ------------------------------------------------------------ templates

fn treatment_name(t: &Treatment) -> &'static str {
    match t {
        Treatment::PassThrough => "pass_through",
        Treatment::Fit => "fit",
        Treatment::SubSync => "sub_sync",
        Treatment::Derived { .. } => "derived",
    }
}

/// The decision key of a review item: its kind, shape and options.
pub fn decision_key(r: &ReviewItem) -> String {
    let mut o: Vec<&str> = r.option_names();
    o.sort();
    let first = r.message.split([':', '(']).next().unwrap_or("").trim();
    format!(
        "{:?}|{}|{}|{}",
        r.kind,
        if r.tail { "tail" } else { "span" },
        o.join(","),
        first
    )
}

fn gap_speed_name(m: &sync::MatchMap) -> String {
    match m.speed.kind {
        sync::SpeedKind::Same => "same".into(),
        sync::SpeedKind::Variable => "variable".into(),
        _ => format!(
            "{:?} {}",
            m.speed.kind,
            m.speed.ratio_name.clone().unwrap_or_default()
        )
        .to_lowercase(),
    }
}

/// The structure of a MatchMap.
/// The exception when an episode's act-break pauses differ from the
/// template's count.
pub fn pause_exception(expected: Option<usize>, found: usize) -> Option<String> {
    let n = expected?;
    let w = |k: usize| format!("{k} act-break pause{}", if k == 1 { "" } else { "s" });
    (n != found).then(|| format!("{}, the template expects {n}", w(found)))
}

pub fn structure_of(m: &sync::MatchMap) -> Structure {
    let runtime = m.reference.duration_secs.max(1.0);
    let mut st = Structure {
        segments: m.segments.len(),
        speed: gap_speed_name(m),
        runtime_secs: runtime,
        ..Default::default()
    };
    for g in &m.gaps {
        match g.kind {
            sync::GapKind::Intro => {
                st.intro_cut_secs = g.dub_len().max(0.0);
                st.intro_fill_secs = g.ref_len().max(0.0);
            }
            sync::GapKind::Outro => st.outro_cut_secs = g.dub_len().max(0.0),
            _ if g.dub_len() >= 1.0 => st.ad_breaks.push((g.ref_start / runtime, g.dub_len())),
            _ => {}
        }
    }
    st
}

impl Season {
    /// Makes a new template version from episode `ep` (its project must be
    /// analysed). Returns the version.
    pub fn template_from(&mut self, ep_id: &str) -> Result<u32> {
        let ep = self
            .episode(ep_id)
            .cloned()
            .ok_or_else(|| anyhow!("no episode {ep_id} in the season"))?;
        if !ep.project.exists() {
            bail!("{}: no project yet ({})", ep.id, ep.project.display());
        }
        let mut s = Session::open(&ep.project)?;
        let st = s.project.state().clone();
        let mut notes = Vec::new();
        let group_of_source = |id: u32| -> Option<String> {
            let src = st.source(id)?;
            self.group_of(&ep, &src.path)
        };
        let sel_of = |track: &str| -> Option<(String, StreamSelector)> {
            let (src, ps) = st.pool_stream(track)?;
            Some((group_of_source(src.id)?, StreamSelector::of(src, ps?)))
        };
        let (mut choices, flag_notes) = template_flag_choices(&st);
        notes.extend(flag_notes);
        let mut layout = Vec::new();
        for t in &st.layout {
            if matches!(t.treatment, Treatment::Derived { .. }) {
                notes.push(format!(
                    "derived track {} is re-derived per episode",
                    t.track
                ));
                continue;
            }
            let Some((group, selector)) = sel_of(&t.track) else {
                notes.push(format!(
                    "track {} is not from a season group file: left out",
                    t.track
                ));
                continue;
            };
            let reference = st.fits.get(&t.track).and_then(|f| sel_of(&f.reference));
            // No flag values: the rules decide them per episode.
            let mut entry = t.clone();
            entry.default = false;
            entry.forced = false;
            layout.push(TrackPattern {
                group,
                selector,
                treatment: treatment_name(&t.treatment).into(),
                reference,
                entry,
                sub_method: st.sub_syncs.get(&t.track).map(|x| x.method.clone()),
                flags: choices.remove(&t.track).unwrap_or_default(),
            });
        }
        let chapters = match &st.chapters {
            ChapterChoice::Base => "base".to_string(),
            ChapterChoice::None => "none".to_string(),
            ChapterChoice::Source { source } => {
                group_of_source(*source).map_or("base".into(), |g| format!("group:{g}"))
            }
        };
        let fit_id = st
            .default_fit_id()
            .ok_or_else(|| anyhow!("{}: no fitted track", ep.id))?;
        s.select_fit(Some(&fit_id))?;
        let map = s
            .matchmap()
            .context("the template episode must be analysed")?;
        let mut structure = structure_of(&map);
        structure.act_break_pauses = s.analysis().map(|a| a.pauses.len());
        let fit = s.fit()?.clone();
        let edl = s.edl()?.clone();
        // Fill policy.
        let mut gains: Vec<f32> = edl
            .items
            .iter()
            .filter_map(|i| match i {
                EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => {
                    Some(gain.start_db.iter().sum::<f32>() / gain.start_db.len().max(1) as f32)
                }
                _ => None,
            })
            .collect();
        gains.sort_by(f32::total_cmp);
        // Ad decisions by category: the labels a human (or Claude) gave on
        // the template episode, over matched content.
        let mut ad_decisions: Vec<CategoryDecision> = Vec::new();
        if let Some(a) = &fit.ads {
            for c in &a.candidates {
                if c.placement != "inserted"
                    && c.category != "none"
                    && (c.by == "user" || c.by == "claude")
                    && !ad_decisions.iter().any(|d| d.category == c.category)
                {
                    ad_decisions.push(CategoryDecision {
                        category: c.category.clone(),
                        action: c.action.clone(),
                        example: c.text.chars().take(60).collect(),
                    });
                }
            }
        }
        let xfade = edl
            .items
            .iter()
            .find_map(|i| match i {
                EdlItem::Fill { xfade_in_ms, .. } => Some(*xfade_in_ms),
                _ => None,
            })
            .unwrap_or(30.0);
        // Signatures of accepted cuts: every dub-only span ≥ 3 s (ads,
        // jingles, credits), labelled from the ad detection if any.
        let mut signatures = Vec::new();
        let (_r, d) = s.load_tracks()?;
        let dsig = d.analysis_signal()?;
        let lead = dsig.lead_samples;
        for g in &map.gaps {
            if g.dub_len() < 3.0 {
                continue;
            }
            let label = fit
                .ads
                .as_ref()
                .and_then(|a| {
                    a.candidates.iter().find(|c| {
                        c.detector == "alignment" && (c.dub_start - g.dub_start).abs() < 0.5
                    })
                })
                .map(|c| (c.category.clone(), c.text.clone()));
            let cat = label
                .as_ref()
                .and_then(|l| ads::Category::parse(&l.0))
                .unwrap_or(ads::Category::Other);
            let a = ((g.dub_start * dsig.rate as f64) - lead).max(0.0) as usize;
            let b =
                (((g.dub_end * dsig.rate as f64) - lead).max(0.0) as usize).min(dsig.data.len());
            if b <= a {
                continue;
            }
            let name = format!(
                "{} cut {:.1}–{:.1} s{}",
                ep.id,
                g.dub_start,
                g.dub_end,
                label
                    .as_ref()
                    .filter(|l| !l.1.is_empty())
                    .map(|l| format!(": {}", l.1.chars().take(40).collect::<String>()))
                    .unwrap_or_default()
            );
            if let Some(sig) =
                ads::Signature::from_audio(&name, cat, &ep.id, &dsig.data[a..b], dsig.rate)
            {
                signatures.push(sig);
            }
        }
        // Review decisions.
        let decisions: Vec<DecisionPattern> = st
            .fits
            .values()
            .flat_map(|f| f.review.iter())
            .filter(|r| r.kind != ReviewKind::Ad && r.kind != ReviewKind::FrameFix)
            .filter_map(|r| {
                Some(DecisionPattern {
                    key: decision_key(r),
                    option: r.resolved.clone()?,
                    example: r.message.clone(),
                })
            })
            .collect();
        // A small drift is measured per episode (its plan choice is
        // carried instead of the ratio).
        let drift = s.analysis().and_then(|a| a.drift.clone());
        let retime = match edl.mode {
            Mode::Retime { num, den } if drift.is_none() => Some((num, den)),
            _ => None,
        };
        let min_psr = map
            .segments
            .iter()
            .map(|g| g.median_psr)
            .fold(f64::INFINITY, f64::min);
        let thresholds = Thresholds {
            min_psr: if min_psr.is_finite() {
                (min_psr * 0.3).clamp(8.0, 20.0)
            } else {
                Thresholds::default().min_psr
            },
            ..Default::default()
        };
        let version = self.templates.iter().map(|t| t.version).max().unwrap_or(0) + 1;
        let t = Template {
            version,
            from_episode: ep.id.clone(),
            created_at: now(),
            layout,
            chapters,
            structure,
            signatures,
            fill: FillPolicy {
                rule: "fills and mutes from the reference; bed gain estimated per episode and item, edges on quiet points".into(),
                xfade_ms: xfade,
                gain_sanity_db: gains
                    .first()
                    .zip(gains.last())
                    .map(|(a, b)| (a - 6.0, b + 6.0)),
            },
            encode: EncodeProfile {
                encoder: st.settings.encoder.clone(),
                speed_strategy: "auto".into(),
                retime_ratio: retime,
                drift_plan: drift
                    .as_ref()
                    .map_or("auto", |d| d.choice.as_str())
                    .into(),
                sync_limit_ms: drift.as_ref().map(|d| d.limit_ms),
            },
            naming: s
                .project
                .meta("naming")?
                .and_then(|n| serde_json::from_str(&n).ok()),
            decisions,
            thresholds,
            ads: AdsProfile {
                decisions: ad_decisions,
                ..Default::default()
            },
            notes,
        };
        self.templates.push(t);
        self.active_template = Some(version);
        self.save()?;
        Ok(version)
    }
}

// ------------------------------------------------------------ apply

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApplyOptions {
    /// Re-apply to rendered episodes too.
    pub force: bool,
    /// Override the template's ad profile: run full detection.
    pub detect_ads: Option<bool>,
    /// Skip the analysis (layout only).
    pub layout_only: bool,
}

/// Whether an episode project has a rendered output for any fit.
pub fn is_rendered(s: &Session) -> bool {
    s.project
        .state()
        .fit_ids()
        .iter()
        .any(|f| s.rendered_for(f).is_ok())
}

/// Adds the episode's matched files to its project, the base group first
/// (so it becomes the base), then the other groups; files already in the
/// pool are kept. Returns the source id per group. Used by the template
/// apply (no ticks) and by opening an episode (default ticks).
pub fn add_episode_sources(
    season: &Season,
    ep: &SeasonEpisode,
    s: &mut Session,
    auto_include: bool,
) -> Result<BTreeMap<String, u32>> {
    let mut src_of_group: BTreeMap<String, u32> = BTreeMap::new();
    let mut order: Vec<&String> = ep
        .files
        .keys()
        .filter(|g| season.group(g).is_some_and(|x| x.role == GroupRole::Base))
        .collect();
    order.extend(
        ep.files
            .keys()
            .filter(|g| season.group(g).is_none_or(|x| x.role != GroupRole::Base)),
    );
    for g in order {
        let f = &ep.files[g];
        let existing = s
            .project
            .state()
            .sources
            .iter()
            .find(|x| x.path == f.path)
            .map(|x| x.id);
        let id = match existing {
            Some(id) => id,
            None => s.add_source(&f.path, auto_include)?.0,
        };
        src_of_group.insert(g.clone(), id);
    }
    Ok(src_of_group)
}

/// Applies `t` to episode `ep` (runs in a job; `progress` is the job's
/// stage callback through the session).
pub fn apply_template(
    season: &Season,
    ep: &SeasonEpisode,
    t: &Template,
    o: &ApplyOptions,
    session_hook: &dyn Fn(Session) -> Session,
) -> Result<EpisodeResult> {
    let mut ex: Vec<Exception> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut auto_resolved = Vec::new();
    let e = |kind: &str, message: String| Exception {
        kind: kind.into(),
        message,
        track: None,
        at_secs: None,
    };
    // 1. The project.
    if let Some(d) = ep.project.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut s = if ep.project.exists() {
        Session::open(&ep.project)?
    } else {
        let mut settings = season.settings.clone();
        if settings.encoder.is_none() {
            settings.encoder = t.encode.encoder.clone();
        }
        Session::create_as(&ep.project, settings, Actor::Auto, None)?
    };
    s = session_hook(s);
    if !o.force && is_rendered(&s) {
        bail!(
            "{} is rendered: the template does not touch finished episodes (force to re-apply)",
            ep.id
        );
    }
    s.stage(0.02, "sources")?;
    // 2. Sources: base first, then the other groups (no auto ticks).
    let src_of_group = add_episode_sources(season, ep, &mut s, false)?;
    for g in &season.groups {
        if !ep.files.contains_key(&g.name) {
            ex.push(e("files", format!("no file of group '{}'", g.name)));
        }
    }
    // 3. The layout pattern, as one node.
    let st = s.project.state().clone();
    let resolve = |group: &str, sel: &StreamSelector| -> std::result::Result<String, String> {
        let sid = src_of_group
            .get(group)
            .ok_or_else(|| format!("no '{group}' file"))?;
        let src = st.source(*sid).ok_or("source missing")?;
        let ps = sel.pick(src)?;
        Ok(project::track_id(src.id, ps.index))
    };
    let mut layout: Vec<OutputTrack> = Vec::new();
    let mut ops: Vec<Op> = Vec::new();
    let mut fit_refs: Vec<(String, Option<String>)> = Vec::new();
    let mut subs: Vec<(String, SubSyncMethod)> = Vec::new();
    let mut choices: Vec<(String, FlagChoice)> = Vec::new();
    for p in &t.layout {
        let track = match resolve(&p.group, &p.selector) {
            Ok(tr) => tr,
            Err(m) => {
                ex.push(Exception {
                    kind: "selector".into(),
                    message: format!(
                        "{} {:?} {} ({}): {m}",
                        p.group, p.selector.kind, p.selector.lang, p.treatment
                    ),
                    track: None,
                    at_secs: None,
                });
                continue;
            }
        };
        let mut entry = p.entry.clone();
        entry.track = track.clone();
        if !p.flags.is_empty() {
            choices.push((track.clone(), p.flags.clone()));
        }
        let reference = match &p.reference {
            Some((g, sel)) => match resolve(g, sel) {
                Ok(r) => Some(r),
                Err(m) => {
                    ex.push(Exception {
                        kind: "selector".into(),
                        message: format!("reference of {track}: {m}"),
                        track: Some(track.clone()),
                        at_secs: None,
                    });
                    None
                }
            },
            None => None,
        };
        if entry.treatment == Treatment::Fit {
            fit_refs.push((track.clone(), reference.clone()));
        }
        if let Some(m) = &p.sub_method {
            subs.push((track.clone(), m.clone()));
        }
        if st.layout_index(&track).is_none() {
            ops.push(Op::IncludeTrack {
                entry: entry.clone(),
                at: None,
                reference: reference.clone(),
            });
        } else if let Some(r) = &reference
            && st.fits.get(&track).is_some_and(|f| &f.reference != r)
        {
            ops.push(Op::SetReference {
                track: track.clone(),
                reference: r.clone(),
            });
        }
        layout.push(entry);
    }
    if layout.is_empty() {
        bail!("{}: no template track matched", ep.id);
    }
    // Order and flags: the utp rules on this episode's tracks (equal tracks
    // keep the template's order), then the template's choices that still
    // satisfy them.
    let mut trial = st.clone();
    for op in ops.iter().chain([&Op::SetLayout { layout }]) {
        trial = op
            .apply(&trial)
            .context("instantiating the layout pattern")?;
    }
    let (layout, flag_ex) = arrange_with_choices(&trial, &choices);
    ex.extend(flag_ex);
    ops.push(Op::SetLayout { layout });
    let chapters = match t.chapters.as_str() {
        "none" => ChapterChoice::None,
        c if c.starts_with("group:") => src_of_group
            .get(&c[6..])
            .map_or(ChapterChoice::Base, |id| ChapterChoice::Source {
                source: *id,
            }),
        _ => ChapterChoice::Base,
    };
    ops.push(Op::SetChapters { chapters });
    for (tr, m) in &subs {
        ops.push(Op::SetSubSync {
            track: tr.clone(),
            method: m.clone(),
        });
    }
    s.apply(Op::Batch { ops }, Actor::Auto)
        .context("instantiating the layout pattern")?;
    if let Some(n) = &t.naming {
        s.project.set_meta("naming", &n.to_string())?;
    }
    let mut fits_out = Vec::new();
    if !o.layout_only {
        let n_fits = fit_refs.len().max(1);
        for (k, (fit, _)) in fit_refs.iter().enumerate() {
            s.select_fit(Some(fit))?;
            s.stage(
                0.1 + 0.6 * k as f32 / n_fits as f32,
                &format!("analysing {fit}"),
            )?;
            let strategy = match t.encode.speed_strategy.as_str() {
                "whole" => edl::SpeedStrategy::WholeTrack,
                "patches" => edl::SpeedStrategy::Patches,
                _ => edl::SpeedStrategy::Auto,
            };
            if let Err(err) = s.analyze_full(
                t.encode.retime_ratio,
                strategy,
                Some(t.encode.drift_options()),
            ) {
                ex.push(Exception {
                    kind: "error".into(),
                    message: format!("analysis of {fit}: {err:#}"),
                    track: Some(fit.clone()),
                    at_secs: None,
                });
                continue;
            }
            let map = s.matchmap()?;
            let st2 = structure_of(&map);
            // Sync confidence.
            for g in &map.segments {
                if g.median_psr < t.thresholds.min_psr {
                    ex.push(Exception {
                        kind: "sync".into(),
                        message: format!(
                            "segment {:.1}–{:.1} s: median PSR {:.1} below the template threshold {:.1}",
                            g.ref_start, g.ref_end, g.median_psr, t.thresholds.min_psr
                        ),
                        track: Some(fit.clone()),
                        at_secs: Some(g.ref_start),
                    });
                }
            }
            if let Some(e) = pause_exception(
                t.structure.act_break_pauses,
                s.analysis().map_or(0, |a| a.pauses.len()),
            ) {
                ex.push(Exception {
                    kind: "pauses".into(),
                    message: e,
                    track: Some(fit.clone()),
                    at_secs: None,
                });
            }
            if st2.speed != t.structure.speed {
                ex.push(Exception {
                    kind: "speed".into(),
                    message: format!("speed '{}' (template: '{}')", st2.speed, t.structure.speed),
                    track: Some(fit.clone()),
                    at_secs: None,
                });
            }
            let tol = t.thresholds.structure_tol_secs;
            for (what, a, b) in [
                ("intro cut", st2.intro_cut_secs, t.structure.intro_cut_secs),
                ("outro cut", st2.outro_cut_secs, t.structure.outro_cut_secs),
            ] {
                if (a - b).abs() > tol {
                    notes.push(format!(
                        "{fit}: {what} {a:.1} s (template {b:.1} s; measured per episode)"
                    ));
                }
            }
            for (frac, secs) in &st2.ad_breaks {
                let known = t
                    .structure
                    .ad_breaks
                    .iter()
                    .any(|(f, l)| (f - frac).abs() < 0.05 && (l - secs).abs() < tol);
                if !known {
                    notes.push(format!(
                        "{fit}: dub-only span of {secs:.1} s at {:.0} % (cut; measured per episode)",
                        frac * 100.0
                    ));
                }
            }
            // Fill gains are measured per episode; the template's range is
            // only a sanity check (info).
            if let Some((lo, hi)) = t.fill.gain_sanity_db {
                let edl = s.edl()?.clone();
                for it in edl.items.iter() {
                    if let EdlItem::Fill {
                        gain, out_start, ..
                    } = it
                    {
                        let g =
                            gain.start_db.iter().sum::<f32>() / gain.start_db.len().max(1) as f32;
                        if g < lo || g > hi {
                            notes.push(format!(
                                "{fit}: fill at {:.1} s has gain {g:.1} dB, outside the template's sanity range {lo:.1}…{hi:.1} dB: listen to it",
                                *out_start as f64 / edl.rate as f64
                            ));
                        }
                    }
                }
            }
            // Ads: full per-episode detection (default); the template's
            // signatures and category decisions are hints.
            let detect = o.detect_ads.unwrap_or(t.ads.detect);
            if detect || (t.ads.signatures && !t.signatures.is_empty()) {
                s.stage(0.75, &format!("ads {fit}"))?;
                let ao = crate::ads::AdsOptions {
                    transcribe: detect,
                    residual: detect,
                    reference_vad: detect,
                    signatures: if t.ads.signatures {
                        t.signatures.clone()
                    } else {
                        vec![]
                    },
                    anime_mal: t.ads.anime_mal,
                    category_actions: t
                        .ads
                        .decisions
                        .iter()
                        .map(|d| (d.category.clone(), d.action.clone()))
                        .collect(),
                    llm: if detect {
                        crate::classifier::setup()
                    } else {
                        None
                    },
                    ..Default::default()
                };
                match s.ads_detect(&ao) {
                    Ok(r) => notes.push(format!("{fit}: {}", r.summary)),
                    Err(err) => notes.push(format!("{fit}: ad detection failed: {err:#}")),
                }
            }
            // Template decisions (actor Auto).
            let open: Vec<ReviewItem> = s.fit()?.unresolved_review().cloned().collect();
            for r in open {
                let key = decision_key(&r);
                if let Some(d) = t.decisions.iter().find(|d| d.key == key)
                    && r.option(&d.option).is_some()
                {
                    s.resolve(r.id, &d.option)?;
                    auto_resolved.push(format!("{fit} #{} → {} ({})", r.id, d.option, r.message));
                }
            }
            for r in s.fit()?.unresolved_review() {
                ex.push(Exception {
                    kind: if r.kind == ReviewKind::Ad {
                        "ads"
                    } else {
                        "review"
                    }
                    .into(),
                    message: format!(
                        "#{} {}: {} [options {}]",
                        r.id,
                        format!("{:?}", r.kind).to_lowercase(),
                        r.message,
                        r.option_names().join("/")
                    ),
                    track: Some(fit.clone()),
                    at_secs: Some(r.out_start as f64 / s.edl()?.rate as f64),
                });
            }
            fits_out.push(fit_summary(&s, fit, &map, t, &mut ex));
        }
        // Subtitle syncs (follow is instant; others may run whisper).
        s.stage(0.9, "subtitle syncs")?;
        for (tr, _) in &subs {
            if let Err(err) = s.sub_sync_run(tr, None) {
                ex.push(Exception {
                    kind: "error".into(),
                    message: format!("subtitle sync {tr}: {err:#}"),
                    track: Some(tr.clone()),
                    at_secs: None,
                });
            }
        }
    }
    let r = EpisodeResult {
        episode: ep.id.clone(),
        template_version: t.version,
        applied_at: now(),
        exceptions: ex,
        auto_resolved,
        fits: fits_out,
        notes,
    };
    s.project
        .set_meta(META_RESULT, &serde_json::to_string(&r)?)?;
    Ok(r)
}

fn fit_summary(
    s: &Session,
    fit: &str,
    map: &sync::MatchMap,
    t: &Template,
    ex: &mut Vec<Exception>,
) -> FitSummary {
    let edl = s.edl().ok();
    let mut fs = FitSummary {
        track: fit.into(),
        segments: map.segments.len(),
        offsets_ms: map.segments.iter().map(|g| g.offset * 1000.0).collect(),
        min_psr: map
            .segments
            .iter()
            .map(|g| g.median_psr)
            .fold(f64::INFINITY, f64::min),
        edl_items: edl.map_or(0, |e| e.items.len()),
        edl: edl.map(|e| e.describe()).unwrap_or_default(),
        review_open: s.fit().map_or(0, |f| f.unresolved_review().count()),
        reencoded_secs: None,
        reencoded_whole: false,
        budget_pct: None,
        plan_blocked: None,
    };
    match crate::api::render_plan_for(s) {
        Ok(p) => {
            fs.reencoded_secs = p.reencoded_secs;
            fs.reencoded_whole = p.whole_track;
            fs.budget_pct = p.budget_pct;
            fs.plan_blocked = p.blocked.clone();
            // Open review items are listed on their own.
            if let Some(b) = &p.blocked {
                ex.push(Exception {
                    kind: "blocked".into(),
                    message: format!("render plan: {b}"),
                    track: Some(fit.into()),
                    at_secs: None,
                });
            }
            if p.kind == "same_fps"
                && p.budget_pct
                    .is_some_and(|b| b > t.thresholds.max_budget_pct)
            {
                ex.push(Exception {
                    kind: "budget".into(),
                    message: format!(
                        "{:.2} % re-encoded (> {:.1} %)",
                        p.budget_pct.unwrap_or(0.0),
                        t.thresholds.max_budget_pct
                    ),
                    track: Some(fit.into()),
                    at_secs: None,
                });
            }
        }
        Err(err) => fs.plan_blocked = Some(format!("{err:#}")),
    }
    fs
}

// ------------------------------------------------------------ dashboard

/// One dashboard row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeRow {
    pub id: String,
    pub project: PathBuf,
    /// `new`, `matched`, `applied`, `review`, `ready`, `rendered`, `muxed`.
    pub status: String,
    pub files: BTreeMap<String, String>,
    pub template_version: Option<u32>,
    pub exceptions: usize,
    pub exception_list: Vec<Exception>,
    pub review_open: usize,
    pub reencoded_secs: Option<f64>,
    /// Some fit re-encodes its whole track once (a speed change).
    #[serde(default)]
    pub reencoded_whole: bool,
    pub budget_pct: Option<f64>,
    pub qc: Option<String>,
    pub final_sync_ms: Option<f64>,
    pub muxed: Option<PathBuf>,
    pub ambiguities: Vec<String>,
    /// Every review item of its fits, decided or not ("3 of 11").
    #[serde(default)]
    pub review_total: usize,
    /// The episode's workflow step; none without a project.
    #[serde(default)]
    pub step: Option<EpisodeStep>,
}

/// Where an episode is in the workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeStep {
    /// The workflow's `current` (1-based, of its seven steps).
    pub current: usize,
    /// That step's id (`base`, `sources`, `roles`, `analyze`, `review`,
    /// `render`, `mux`).
    pub id: String,
}

impl Season {
    pub fn status(&self) -> Vec<EpisodeRow> {
        self.episodes
            .iter()
            .map(|ep| {
                let mut row = EpisodeRow {
                    id: ep.id.clone(),
                    project: ep.project.clone(),
                    status: "matched".into(),
                    files: ep
                        .files
                        .iter()
                        .map(|(g, f)| {
                            (
                                g.clone(),
                                f.path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default(),
                            )
                        })
                        .collect(),
                    template_version: None,
                    exceptions: 0,
                    exception_list: vec![],
                    review_open: 0,
                    reencoded_secs: None,
                    reencoded_whole: false,
                    budget_pct: None,
                    qc: None,
                    final_sync_ms: None,
                    muxed: None,
                    ambiguities: ep.ambiguities.clone(),
                    review_total: 0,
                    step: None,
                };
                if !ep.project.exists() {
                    return row;
                }
                let Ok(s) = Session::open(&ep.project) else {
                    row.status = "error".into();
                    return row;
                };
                row.status = "new".into();
                let res: Option<EpisodeResult> = s
                    .project
                    .meta(META_RESULT)
                    .ok()
                    .flatten()
                    .and_then(|m| serde_json::from_str(&m).ok());
                let st = s.project.state();
                row.review_open = st.unresolved_review().count();
                row.review_total = st.fits.values().map(|f| f.review.len()).sum();
                row.step = crate::api::workflow_for(&s, &[], &[])
                    .ok()
                    .map(|w| EpisodeStep {
                        id: w
                            .steps
                            .get(w.current.saturating_sub(1))
                            .map(|x| x.id.clone())
                            .unwrap_or_default(),
                        current: w.current,
                    });
                if let Some(r) = &res {
                    row.template_version = Some(r.template_version);
                    row.status = "applied".into();
                    // Exceptions still open: review ones are re-read live.
                    row.exception_list = r
                        .exceptions
                        .iter()
                        .filter(|x| x.kind != "review" && x.kind != "ads")
                        .cloned()
                        .collect();
                    for fid in st.fit_ids() {
                        if let Some(f) = st.fits.get(&fid) {
                            for i in f.unresolved_review() {
                                row.exception_list.push(Exception {
                                    kind: if i.kind == ReviewKind::Ad {
                                        "ads"
                                    } else {
                                        "review"
                                    }
                                    .into(),
                                    message: format!("#{} {}", i.id, i.message),
                                    track: Some(fid.clone()),
                                    at_secs: None,
                                });
                            }
                        }
                    }
                    row.exceptions = row.exception_list.len();
                    row.reencoded_secs = r
                        .fits
                        .iter()
                        .filter_map(|f| f.reencoded_secs)
                        .reduce(f64::max);
                    row.budget_pct = r.fits.iter().filter_map(|f| f.budget_pct).reduce(f64::max);
                    row.reencoded_whole = r.fits.iter().any(|f| f.reencoded_whole);
                    // Results saved before the flag existed: read it live.
                    if row.reencoded_secs.is_none()
                        && !row.reencoded_whole
                        && let Ok(mut s2) = Session::open(&ep.project)
                        && let Some(fid) = st.default_fit_id()
                        && s2.select_fit(Some(&fid)).is_ok()
                        && let Ok(p) = crate::api::render_plan_for(&s2)
                    {
                        row.reencoded_whole = p.whole_track;
                    }
                    row.status = if row.exceptions > 0 {
                        "review"
                    } else {
                        "ready"
                    }
                    .into();
                }
                if res.is_none() {
                    // Not applied (e.g. the template's own episode): live.
                    let analysed = st.fits.values().any(|f| f.analysis.is_some());
                    for fid in st.fit_ids() {
                        if let Some(f) = st.fits.get(&fid) {
                            for i in f.unresolved_review() {
                                row.exception_list.push(Exception {
                                    kind: if i.kind == ReviewKind::Ad {
                                        "ads"
                                    } else {
                                        "review"
                                    }
                                    .into(),
                                    message: format!("#{} {}", i.id, i.message),
                                    track: Some(fid.clone()),
                                    at_secs: None,
                                });
                            }
                        }
                    }
                    row.exceptions = row.exception_list.len();
                    if analysed {
                        let mut s2 = Session::open(&ep.project).ok();
                        if let Some(s2) = s2.as_mut()
                            && let Some(fid) = st.default_fit_id()
                            && s2.select_fit(Some(&fid)).is_ok()
                            && let Ok(p) = crate::api::render_plan_for(s2)
                        {
                            row.reencoded_secs = p.reencoded_secs;
                            row.reencoded_whole = p.whole_track;
                            row.budget_pct = p.budget_pct;
                        }
                        row.status = if row.exceptions > 0 {
                            "review"
                        } else {
                            "ready"
                        }
                        .into();
                    }
                    if self.templates.iter().any(|t| t.from_episode == ep.id) {
                        row.template_version = self
                            .templates
                            .iter()
                            .filter(|t| t.from_episode == ep.id)
                            .map(|t| t.version)
                            .max();
                    }
                }
                if let Some(fid) = st.default_fit_id()
                    && let Ok(out) = s.rendered_for(&fid)
                {
                    row.status = "rendered".into();
                    let qc = crate::pipeline::sidecar(&out.output, "qc.json");
                    if let Ok(b) = std::fs::read(&qc)
                        && let Ok(q) = serde_json::from_slice::<qc::QcReport>(&b)
                    {
                        // Judged as Render judges it: accepted stretches and
                        // stored keeps.
                        let fit = st.fits.get(&fid).map(|f| &**f);
                        let review: Vec<edl::ReviewItem> = fit
                            .map(|f| f.review.iter().cloned().collect())
                            .unwrap_or_default();
                        let lines = crate::steps::qc_lines_in(
                            &q,
                            &crate::steps::QcContext::of(&review, fit),
                        );
                        let overall = crate::steps::worst(&lines);
                        row.qc = Some(overall.to_uppercase());
                        if overall == "fail" {
                            row.exception_list.push(Exception {
                                kind: "qc".into(),
                                message: q
                                    .checks
                                    .iter()
                                    .zip(&lines)
                                    .filter(|(_, l)| l.status == "fail")
                                    .map(|(c, _)| format!("{}: {}", c.name, c.message))
                                    .collect::<Vec<_>>()
                                    .join("; "),
                                track: Some(fid.clone()),
                                at_secs: None,
                            });
                            row.exceptions = row.exception_list.len();
                            row.status = "review".into();
                        }
                        row.final_sync_ms = q
                            .checks
                            .iter()
                            .find(|c| c.name.starts_with("final sync"))
                            .and_then(|c| c.value);
                    }
                }
                if let Ok(Some(m)) = s.project.meta("muxed") {
                    row.muxed = Some(PathBuf::from(m));
                    row.status = "muxed".into();
                }
                row
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn season_scan_takes_mks_files() {
        let d = tempfile::tempdir().unwrap();
        for f in ["Show.S01E01.HBO.mks", "Show.S01E02.HBO.MKS", "notes.txt"] {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        let g = super::SourceGroup {
            name: "subs".into(),
            role: super::GroupRole::Extra,
            dir: Some(d.path().to_path_buf()),
            files: vec![],
            pattern: None,
        };
        let names: Vec<String> = super::group_files(&g)
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Show.S01E01.HBO.mks", "Show.S01E02.HBO.MKS"]);
    }

    /// A file put into an episode by hand stays there.
    #[test]
    fn hand_assignment_survives_a_rematch() {
        use super::*;
        let d = tempfile::tempdir().unwrap();
        let (base, dubs) = (d.path().join("base"), d.path().join("dubs"));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&dubs).unwrap();
        for f in ["Show.S01E01.mkv", "Show.S01E02.mkv"] {
            std::fs::write(base.join(f), b"x").unwrap();
        }
        for f in ["Show.S01E01.ukr.mka", "Show.S01E09.ukr.mka"] {
            std::fs::write(dubs.join(f), b"x").unwrap();
        }
        let stray = d.path().join("stray.mka");
        std::fs::write(&stray, b"x").unwrap();
        let mut s = Season::create(
            &d.path().join("Show.dubseason"),
            "Show",
            Settings::default(),
        )
        .unwrap();
        s.groups = vec![
            SourceGroup {
                name: "base".into(),
                role: GroupRole::Base,
                dir: Some(base),
                files: vec![],
                pattern: None,
            },
            SourceGroup {
                name: "dub".into(),
                role: GroupRole::Extra,
                dir: Some(dubs.clone()),
                files: vec![],
                pattern: None,
            },
        ];
        let prober = probe::Prober::new(
            tools::Tools::new(tools::ToolSettings::default()),
            pcm::CacheDir::new(d.path().join("cache")).unwrap(),
        );
        let e09 = dubs.join("Show.S01E09.ukr.mka");
        let rep = s.match_episodes(&prober).unwrap();
        assert_eq!(rep.unmatched, std::slice::from_ref(&e09));
        assert!(!s.episode("S01E02").unwrap().files.contains_key("dub"));

        s.assign(&e09, "e02", None).unwrap();
        let f = &s.episode("S01E02").unwrap().files["dub"];
        assert_eq!(
            (f.path.clone(), f.matched_by.as_str()),
            (e09.clone(), "hand")
        );
        assert!(s.unmatched.is_empty());
        // Saved, and kept by a re-match.
        let mut again = Season::open(&s.path).unwrap();
        let rep = again.match_episodes(&prober).unwrap();
        assert!(rep.unmatched.is_empty(), "{:?}", rep.unmatched);
        assert!(
            !rep.ambiguities
                .iter()
                .any(|a| a == "S01E02: no file of group 'dub'"),
            "{:?}",
            rep.ambiguities
        );
        assert_eq!(
            again.episode("S01E02").unwrap().files["dub"].matched_by,
            "hand"
        );
        // Moved to E01: E01's own file becomes unmatched.
        again.assign(&e09, "S01E01", Some("dub")).unwrap();
        assert_eq!(again.episode("S01E01").unwrap().files["dub"].path, e09);
        assert!(!again.episode("S01E02").unwrap().files.contains_key("dub"));
        assert_eq!(again.unmatched, [dubs.join("Show.S01E01.ukr.mka")]);
        // Refused: an unknown episode, a file of no group.
        assert!(
            again
                .assign(&e09, "S01E07", None)
                .unwrap_err()
                .to_string()
                .contains("no episode")
        );
        assert!(
            again
                .assign(&stray, "S01E01", None)
                .unwrap_err()
                .to_string()
                .contains("none of the season's groups")
        );
    }

    #[test]
    fn pause_count_differs_is_an_exception() {
        assert_eq!(pause_exception(None, 3), None);
        assert_eq!(pause_exception(Some(4), 4), None);
        assert_eq!(
            pause_exception(Some(4), 3).as_deref(),
            Some("3 act-break pauses, the template expects 4")
        );
        assert_eq!(
            pause_exception(Some(4), 1).as_deref(),
            Some("1 act-break pause, the template expects 4")
        );
    }

    #[test]
    fn encode_profile_carries_the_drift_plan() {
        // An older template: no drift fields → auto at 20 ms.
        let old: EncodeProfile =
            serde_json::from_str(r#"{"encoder":null,"speed_strategy":"auto","retime_ratio":null}"#)
                .unwrap();
        assert_eq!(old.drift_options(), edl::DriftOptions::default());
        let p = EncodeProfile {
            drift_plan: "frame_copy".into(),
            sync_limit_ms: Some(15.0),
            ..old
        };
        let o = p.drift_options();
        assert_eq!(
            (o.choice, o.sync_limit_ms),
            (edl::DriftChoice::FrameCopy, 15.0)
        );
        let back: EncodeProfile =
            serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        let st: Structure = serde_json::from_str(r#"{"segments":1,"intro_cut_secs":0,"intro_fill_secs":0,"outro_cut_secs":0,"ad_breaks":[],"speed":"same","runtime_secs":1}"#).unwrap();
        assert_eq!(st.act_break_pauses, None);
    }

    use super::*;

    #[test]
    fn episode_keys() {
        assert_eq!(
            episode_key("Anna's.Example.Show.S01E03.2012.BDRip.1080p.x265"),
            Some((1, 3))
        );
        assert_eq!(
            episode_key("Anna's Example Show (2012) S01E12 720p BluRay H.264 MVO"),
            Some((1, 12))
        );
        assert_eq!(episode_key("show.2x07.hdtv"), Some((2, 7)));
        assert_eq!(episode_key("e03"), Some((0, 3)));
        assert_eq!(episode_key("[Group] Title - 05 [1080p]"), Some((0, 5)));
        assert_eq!(episode_key("Episode 11"), Some((0, 11)));
        assert_eq!(episode_key("ukr"), None);
        assert_eq!(episode_key("Eng 5.1"), None);
        assert_eq!(file_key(Path::new("/media/show/e07/ukr.aac")), Some((0, 7)));
        assert_eq!(normalize_ep("S01E02"), Some((1, 2)));
        assert_eq!(normalize_ep("e2"), Some((0, 2)));
        assert_eq!(normalize_ep("2"), Some((0, 2)));
    }

    fn stream(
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

    /// A sample episode: the base (video, ukr MVO, eng, jpn audio; ukr
    /// Forced, eng Forced, eng Full subtitles) and the StudioA dub (ukr
    /// audio, ukr Forced subtitles), every default ticked and arranged.
    fn sample_episode(ep: u32) -> project::ProjectState {
        let mk = |id: u32, streams| SourceEntry {
            id,
            path: format!("/m/e{ep}-{id}.mkv").into(),
            kind: project::SourceKind::Container,
            streams: Some(streams),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let base = mk(
            0,
            vec![
                stream(0, StreamKind::Video, "und", None, false),
                stream(
                    1,
                    StreamKind::Audio,
                    "ukr",
                    Some("Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA"),
                    false,
                ),
                stream(2, StreamKind::Audio, "eng", None, false),
                stream(3, StreamKind::Audio, "jpn", None, false),
                stream(
                    4,
                    StreamKind::Subtitles,
                    "ukr",
                    Some("Ukrainian | Forced"),
                    true,
                ),
                stream(
                    5,
                    StreamKind::Subtitles,
                    "eng",
                    Some("English | Forced"),
                    false,
                ),
                stream(
                    6,
                    StreamKind::Subtitles,
                    "eng",
                    Some("English | Full"),
                    false,
                ),
            ],
        );
        let dub = mk(
            1,
            vec![
                stream(0, StreamKind::Video, "jpn", None, true),
                stream(
                    1,
                    StreamKind::Audio,
                    "ukr",
                    Some("Багатоголосе озвучення"),
                    true,
                ),
                stream(
                    2,
                    StreamKind::Subtitles,
                    "ukr",
                    Some("Форсовані субтитри (написи) від StudioB"),
                    true,
                ),
            ],
        );
        let mut st = project::ProjectState::default();
        for (src, is_base) in [(&base, true), (&dub, false)] {
            st = Op::AddSource {
                source: src.clone(),
            }
            .apply(&st)
            .unwrap();
            for e in crate::pool::default_includes(&st, src, is_base, Some("jpn")) {
                st = Op::IncludeTrack {
                    entry: e,
                    at: None,
                    reference: None,
                }
                .apply(&st)
                .unwrap();
            }
        }
        let layout = crate::pool::arrange(&st, Some("jpn"));
        Op::SetLayout { layout }.apply(&st).unwrap()
    }

    fn lv(st: &project::ProjectState) -> Vec<OutputTrack> {
        st.layout.iter().cloned().collect()
    }

    fn flags(l: &[OutputTrack]) -> Vec<(&str, bool, bool)> {
        l.iter()
            .filter(|t| t.kind != StreamKind::Video)
            .map(|t| (t.track.as_str(), t.default, t.forced))
            .collect()
    }

    /// The base's Ukrainian audio and subtitles are stripped on e01 after
    /// the arrangement, so e01's flags break the rules (the dub is first
    /// without Default, its Forced subtitles without Default + Forced). The
    /// template must not carry them: e02 gets the rules' flags; a
    /// rule-abiding choice is carried, a choice that breaks the rules on
    /// the episode is an exception.
    #[test]
    fn template_flags_are_rederived_per_episode() {
        let mut e01 = sample_episode(1);
        for t in ["0:1", "0:4"] {
            e01 = Op::ExcludeTrack { track: t.into() }.apply(&e01).unwrap();
        }
        assert_eq!(
            crate::pool::flag_findings(&lv(&e01)).len(),
            2,
            "{:?}",
            flags(&lv(&e01))
        );
        let (choices, notes) = template_flag_choices(&e01);
        assert!(choices.is_empty(), "{choices:?}");
        assert_eq!(notes.len(), 3, "{notes:?}");

        // e02 with e01's layout entries and flags (what the template used
        // to replay).
        let mut e02 = sample_episode(2);
        e02 = Op::SetLayout { layout: lv(&e01) }.apply(&e02).unwrap();
        assert!(!crate::pool::flag_findings(&lv(&e02)).is_empty());
        let (l, ex) = arrange_with_choices(&e02, &[]);
        assert!(ex.is_empty(), "{ex:?}");
        assert!(crate::pool::flag_findings(&l).is_empty(), "{:?}", flags(&l));
        assert_eq!(
            flags(&l),
            [
                ("1:1", true, false),
                ("0:3", false, false),
                ("1:2", true, true),
                ("0:5", false, true),
                ("0:6", false, false)
            ]
        );

        // A rule-abiding user choice (English Forced without the Forced
        // flag) is carried and applied.
        let i = e01.layout_index("0:5").unwrap();
        let mut t = e01.layout.get(i).unwrap().clone();
        t.forced = false;
        let mut l1 = lv(&e01);
        l1[i] = t;
        let e01b = Op::SetLayout { layout: l1 }.apply(&e01).unwrap();
        let (choices, _) = template_flag_choices(&e01b);
        assert_eq!(
            choices.into_iter().collect::<Vec<_>>(),
            [(
                "0:5".to_string(),
                FlagChoice {
                    default: None,
                    forced: Some(false)
                }
            )]
        );
        let c = vec![(
            "0:5".to_string(),
            FlagChoice {
                default: None,
                forced: Some(false),
            },
        )];
        let (l, ex) = arrange_with_choices(&e02, &c);
        assert!(ex.is_empty(), "{ex:?}");
        assert_eq!(flags(&l)[3], ("0:5", false, false));

        // A choice that breaks the rules on the episode: an exception, the
        // rules' flags kept.
        let c = vec![(
            "0:6".to_string(),
            FlagChoice {
                default: Some(true),
                forced: None,
            },
        )];
        let (l, ex) = arrange_with_choices(&e02, &c);
        assert_eq!(ex.len(), 1, "{ex:?}");
        assert_eq!(ex[0].kind, "layout");
        assert!(ex[0].message.contains("Default"), "{}", ex[0].message);
        assert!(crate::pool::flag_findings(&l).is_empty());
        assert_eq!(flags(&l)[4], ("0:6", false, false));
    }

    #[test]
    fn selector_picks_by_language_title_and_index() {
        let s = |index, lang: &str, title: Option<&str>| PoolStream {
            index,
            kind: StreamKind::Subtitles,
            codec: "ass".into(),
            lang: lang.into(),
            title: title.map(str::to_string),
            default: false,
            forced: false,
            commentary: false,
            channels: None,
            sample_rate: None,
            bitrate_kbps: None,
            delay_ms: 0.0,
            width_height: None,
            fps: None,
            mkv_id: None,
            profile: None,
            lang_guess: None,
        };
        let src = SourceEntry {
            id: 0,
            path: "/x/a.mkv".into(),
            kind: project::SourceKind::Container,
            streams: Some(vec![
                s(4, "ukr", Some("Forced")),
                s(5, "eng", Some("Forced")),
                s(6, "eng", Some("Full")),
            ]),
            attachments: vec![],
            chapters: 0,
            duration_secs: None,
        };
        let full = StreamSelector::of(&src, src.stream(6).unwrap());
        assert_eq!(full.nth, 1);
        assert_eq!(full.pick(&src).unwrap().index, 6);
        let mut t = full.clone();
        t.title = Some("FULL".into());
        t.nth = 0;
        assert_eq!(t.pick(&src).unwrap().index, 6, "title wins");
        let mut j = full.clone();
        j.lang = "jpn".into();
        assert!(j.pick(&src).is_err());
    }
}
