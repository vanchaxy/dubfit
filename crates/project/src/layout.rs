//! Sources, track pool and output layout, plus the per-track
//! fits and subtitle syncs.
//!
//! * A **source** is one input file (the base, other releases, raw audio,
//!   raw subtitles). Its streams form the **pool**.
//! * A **track id** is `"<source id>:<stream index>"` (the probe / mkvmerge
//!   track index inside that file).
//! * The **layout** is the ordered list of tracks that go into the output,
//!   each with a treatment and its output properties. Everything in the pool
//!   that is not in the layout is stripped.
//! * Every fitted audio track has a [`Fit`] (its own analysis, EDL and
//!   review items); every synced subtitle track a [`SubSync`].

use std::path::PathBuf;

use edl::{Edl, ReviewItem};
use serde::{Deserialize, Serialize};

use crate::state::Analysis;

/// `"<source>:<stream>"`.
pub type TrackId = String;

pub fn track_id(source: u32, stream: u32) -> TrackId {
    format!("{source}:{stream}")
}

/// Splits a track id into the source id and the stream part (an index, or
/// a legacy selector such as `jpn` or empty before migration).
pub fn split_track_id(id: &str) -> Option<(u32, &str)> {
    let (s, t) = id.split_once(':')?;
    Some((s.parse().ok()?, t))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// A container with any streams (mkv, mp4, subtitle-only mks, …).
    Container,
    /// A raw audio file (`.aac/.ac3/.eac3/.dts/.flac/.wav/.mka`).
    Audio,
    /// A raw subtitle file (`.srt/.ass/.sup`).
    Subtitles,
}

impl SourceKind {
    /// From the file extension.
    pub fn of_path(p: &std::path::Path) -> Self {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "aac" | "ac3" | "eac3" | "ec3" | "dts" | "dtshd" | "flac" | "wav" | "w64" | "mka"
            | "thd" | "m4a" | "opus" => SourceKind::Audio,
            "srt" | "ass" | "ssa" | "sup" => SourceKind::Subtitles,
            _ => SourceKind::Container,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Video,
    Audio,
    Subtitles,
}

/// One stream of a source, as probed when the source was added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolStream {
    /// Stream index inside the file (= mkvmerge track id for Matroska).
    pub index: u32,
    pub kind: StreamKind,
    /// Codec (ffprobe name, e.g. `aac`, `ass`, `hevc`).
    pub codec: String,
    /// ISO 639-2 language (`und` when unknown).
    pub lang: String,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    #[serde(default)]
    pub commentary: bool,
    #[serde(default)]
    pub channels: Option<u16>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
    /// Container delay (ms).
    #[serde(default)]
    pub delay_ms: f64,
    #[serde(default)]
    pub width_height: Option<String>,
    #[serde(default)]
    pub fps: Option<f64>,
    /// mkvmerge track id (Matroska; equals `index` there).
    #[serde(default)]
    pub mkv_id: Option<u32>,
    /// Codec profile (ffprobe: `DTS Express`, `Dolby TrueHD + Dolby
    /// Atmos`, `LC`, …) for the format policies.
    #[serde(default)]
    pub profile: Option<String>,
    /// A language guessed from the file name (`jap.aac` → `jpn`) when the
    /// container has none (`lang` is then `und`). A suggestion only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang_guess: Option<String>,
}

/// An attachment of a source (fonts for ASS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoolAttachment {
    /// mkvmerge attachment id.
    pub id: u32,
    pub file_name: String,
    pub content_type: String,
    pub font: bool,
}

/// One input file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceEntry {
    pub id: u32,
    pub path: PathBuf,
    pub kind: SourceKind,
    /// Probed streams. `None` only for a legacy (schema ≤ 2) source that
    /// has not been probed yet; the migration on open fills it.
    pub streams: Option<Vec<PoolStream>>,
    #[serde(default)]
    pub attachments: Vec<PoolAttachment>,
    #[serde(default)]
    pub chapters: usize,
    #[serde(default)]
    pub duration_secs: Option<f64>,
}

impl SourceEntry {
    pub fn stream(&self, index: u32) -> Option<&PoolStream> {
        self.streams.as_ref()?.iter().find(|s| s.index == index)
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// What happens to a track on its way into the output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Treatment {
    /// Copied as is (base tracks), keeping its container delay.
    PassThrough,
    /// Audio fitted to the base timeline.
    Fit,
    /// Subtitles re-timed by the subtitle-sync method cascade.
    SubSync,
    /// A compatibility track derived from a fitted track (TrueHD → AC3/E-AC3,
    /// DTS → E-AC3), produced by that track's render.
    Derived { from: TrackId, codec: String },
}

impl Treatment {
    pub fn name(&self) -> &'static str {
        match self {
            Treatment::PassThrough => "pass-through",
            Treatment::Fit => "fit",
            Treatment::SubSync => "sub-sync",
            Treatment::Derived { .. } => "derived",
        }
    }
}

/// One output track (the mkvmerge-style track list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputTrack {
    /// The pool track (for `Derived`, the fitted track it comes from plus
    /// a `#compat` suffix).
    pub track: TrackId,
    pub treatment: Treatment,
    pub kind: StreamKind,
    pub lang: String,
    /// Explicit track title; `None` = automatic (pages/40, filled from the
    /// rendered stream at mux time).
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub forced: bool,
    #[serde(default)]
    pub commentary: bool,
    /// `DUB` / `MVO` / `DVO` / `SVO` for translated audio.
    #[serde(default)]
    pub vo_type: Option<String>,
    /// Title "source" field (TV channel, service, disc, author).
    #[serde(default)]
    pub source_label: Option<String>,
    /// `Студія «…»`.
    #[serde(default)]
    pub studio: Option<String>,
    /// Subtitles: `Full` / `Forced` / `SDH`.
    #[serde(default)]
    pub sub_kind: Option<String>,
    /// Subtitles: translator (`Переклад: …`).
    #[serde(default)]
    pub translator: Option<String>,
    /// `lang` is a suggestion (guessed from the file name, or assumed
    /// Ukrainian for an untagged added track), not a container tag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lang_suggested: bool,
}

impl OutputTrack {
    pub fn new(track: TrackId, treatment: Treatment, kind: StreamKind, lang: &str) -> Self {
        Self {
            track,
            treatment,
            kind,
            lang: lang.into(),
            title: None,
            default: false,
            forced: false,
            commentary: false,
            vo_type: None,
            source_label: None,
            studio: None,
            sub_kind: None,
            translator: None,
            lang_suggested: false,
        }
    }
}

/// The guessed fields a track can carry as suggestions (field → reason in
/// `ProjectState::suggestions`).
pub mod suggest {
    pub const ROLE: &str = "role";
    pub const REFERENCE: &str = "reference";
    pub const LANG: &str = "lang";
    pub const VO_TYPE: &str = "vo_type";
    pub const SOURCE_LABEL: &str = "source_label";
    pub const STUDIO: &str = "studio";
    pub const SUB_KIND: &str = "sub_kind";
    /// Every field, in display order.
    pub const FIELDS: &[&str] = &[
        ROLE,
        REFERENCE,
        LANG,
        VO_TYPE,
        SOURCE_LABEL,
        STUDIO,
        SUB_KIND,
    ];
}

/// One guessed value of a track: the field and why the app chose it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub track: TrackId,
    pub field: String,
    pub reason: String,
}

/// A partial update of an output track's properties (`None` = unchanged;
/// `Some(None)` clears an optional field).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TrackProps {
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub title: Option<Option<String>>,
    #[serde(default)]
    pub default: Option<bool>,
    #[serde(default)]
    pub forced: Option<bool>,
    #[serde(default)]
    pub commentary: Option<bool>,
    #[serde(default)]
    pub vo_type: Option<Option<String>>,
    #[serde(default)]
    pub source_label: Option<Option<String>>,
    #[serde(default)]
    pub studio: Option<Option<String>>,
    #[serde(default)]
    pub sub_kind: Option<Option<String>>,
    #[serde(default)]
    pub translator: Option<Option<String>>,
}

impl TrackProps {
    pub fn apply(&self, t: &mut OutputTrack) {
        macro_rules! set {
            ($($f:ident),*) => {$( if let Some(v) = &self.$f { t.$f = v.clone(); } )*};
        }
        set!(
            lang,
            title,
            default,
            forced,
            commentary,
            vo_type,
            source_label,
            studio,
            sub_kind,
            translator
        );
        // A language the user set is no longer a suggestion.
        if self.lang.is_some() {
            t.lang_suggested = false;
        }
    }

    pub fn is_empty(&self) -> bool {
        self == &TrackProps::default()
    }

    /// The suggestion fields this update sets (an edit confirms them).
    pub fn suggestion_fields(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.lang.is_some() {
            v.push(suggest::LANG);
        }
        if self.vo_type.is_some() {
            v.push(suggest::VO_TYPE);
        }
        if self.source_label.is_some() {
            v.push(suggest::SOURCE_LABEL);
        }
        if self.studio.is_some() {
            v.push(suggest::STUDIO);
        }
        if self.sub_kind.is_some() {
            v.push(suggest::SUB_KIND);
        }
        v
    }
}

/// One fitted audio track: own MatchMap, EDL, review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    /// The track it is matched against (default: the base's
    /// original-language audio).
    pub reference: TrackId,
    pub analysis: Option<Analysis>,
    pub edl: Option<Edl>,
    #[serde(default)]
    pub review: im::Vector<ReviewItem>,
    /// Ad / promo detection result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ads: Option<AdsState>,
    /// The edit list as the analysis (and ad detection) left it: regions
    /// still in it are suggestions, others the user's changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<Edl>,
    /// Explicit decision states by key (`confirmed`, `rejected`).
    #[serde(default, skip_serializing_if = "im::OrdMap::is_empty")]
    pub decisions: im::OrdMap<String, String>,
    /// The user's sync points: base times pinned to file times, honoured
    /// by every later match of this fit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_points: Vec<SyncPoint>,
    /// The user's changes to this fit's sync, in order, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_edits: Vec<SyncEdit>,
    /// QC findings kept on purpose with a reason, by the piece they are
    /// about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qc_keeps: Vec<QcKeep>,
}

/// A QC finding kept on purpose: "Keep: natural change" on a fill's or
/// mute's bed level. It applies while the edit list still has a fill or
/// mute over exactly `start..end`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcKeep {
    /// The check it is about: `bed_level`.
    pub check: String,
    /// The piece's output range, in edit-list samples.
    pub start: i64,
    pub end: i64,
    pub reason: String,
}

/// A base time pinned to a dub file time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPoint {
    pub id: u32,
    /// Output (base) seconds.
    pub base_t: f64,
    /// Dub stream seconds.
    pub file_t: f64,
    /// The slip it made, in edit-list samples, and the offset it set
    /// (`dub_start − out_start`), so removing it can undo exactly that.
    #[serde(default)]
    pub delta: i64,
    #[serde(default)]
    pub offset: i64,
    /// The output range (samples) of the items it slipped.
    #[serde(default)]
    pub moved: (i64, i64),
}

/// One hand change to a fit's sync, in words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEdit {
    pub id: u32,
    /// `point`, `offset`, `boundary`, `split` or `rematch`.
    pub kind: String,
    pub words: String,
    /// The sync point it added (`kind: point`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<u32>,
}

/// One ad / promo candidate, as stored in the project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdCandidate {
    pub id: u32,
    /// Detector: `alignment` (unmatched dub span), `window` (start/end
    /// window transcript), `residual` (voice where the original has no
    /// speech), `signature` (season signature).
    pub detector: String,
    /// `inserted`, `over_matched` or `over_dialogue`.
    pub placement: String,
    /// Output-timeline seconds (the reference's stream-frame time); for
    /// an inserted span, the output point where it was cut.
    pub out_start: f64,
    pub out_end: f64,
    /// Dub stream-frame seconds.
    pub dub_start: f64,
    pub dub_end: f64,
    /// Transcript excerpt (classification input; empty without whisper).
    #[serde(default)]
    pub text: String,
    /// `ad.txt` category (`sponsor_ad`, …, `none`).
    pub category: String,
    /// `high`, `medium` or `low`.
    pub confidence: String,
    /// Who classified it: `offline`, `claude`, `user`, `signature`.
    pub by: String,
    pub reason: String,
    /// Proposed action: `cut`, `mute` or `keep`.
    pub action: String,
    /// Needs a human decision.
    pub review: bool,
    /// The policy rule applied.
    pub rule: String,
    /// The review item that applies it (mute/keep), if any.
    #[serde(default)]
    pub review_item: Option<u32>,
    /// Word timestamps used for the boundaries (output seconds).
    #[serde(default)]
    pub words: Vec<(f64, f64)>,
    /// The detector's (category, confidence) before the first relabel
    /// (the ad corpus's original guess).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected: Option<(String, String)>,
    /// The classifier of the detected verdict (`offline`, `signature`,
    /// `llm:<provider>/<model>`); kept through relabels (the corpus's
    /// `guess_by`). Empty in projects from before it was recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub classifier: String,
    /// The other classifier's verdict when the in-app LLM classified the
    /// candidate (the keyword verdict), for Review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<AltVerdict>,
}

/// A second verdict on an ad candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AltVerdict {
    /// `offline` (keywords).
    pub by: String,
    pub category: String,
    pub confidence: String,
    pub reason: String,
    /// The two verdicts lead to different actions.
    pub disagree: bool,
}

/// One run of the in-app LLM classifier. Holds no key and no URL.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ClassifierRun {
    /// `llm:<provider>/<model>`.
    pub by: String,
    /// `ok`, `cached` or `fallback`.
    pub status: String,
    /// Candidate texts sent (or looked up in the cache).
    pub items: usize,
    /// Verdicts received.
    pub verdicts: usize,
    /// Reply entries dropped by the parser.
    #[serde(default)]
    pub invalid: usize,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
    #[serde(default)]
    pub secs: f64,
    /// Why it fell back (scrubbed of keys).
    #[serde(default)]
    pub reason: Option<String>,
    /// Candidates that kept the keyword verdict.
    #[serde(default)]
    pub fallback_items: usize,
    /// The prompt version the run used (0: before it was recorded).
    #[serde(default)]
    pub prompt_version: u32,
}

/// A match inside a subtitle ad finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubAdMatch {
    /// `link`, `handle`, `email`, `card`, `iban`, `crypto`,
    /// `donation_link`, `phone`, `support_call`, `qr`, `keywords`.
    pub kind: String,
    /// In words ("link · Telegram", "bank card").
    pub label: String,
    /// What matched, as shown (card, IBAN and phone digits masked except
    /// the last 4).
    pub shown: String,
    /// The cue it is in (its number; 0 for a drawing group).
    #[serde(default)]
    pub cue: usize,
}

/// A QR code drawn with ASS vector drawings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubAdQr {
    /// Always `None`: QR codes are flagged by their geometry and never
    /// decoded. Kept so the field stays in the MCP output and in older
    /// projects.
    #[serde(default)]
    pub payload: Option<String>,
    /// The picture (`#` dark, `.` light rows): the drawing at most 64×64.
    pub modules: Vec<String>,
    /// Drawing events in the group.
    pub events: usize,
}

/// One ad finding in a subtitle track: one cue, a group of drawing events
/// (a QR code) or a whole credit block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubAdFinding {
    /// 1-based within the track's scan.
    pub id: u32,
    /// Stable across scans of the same file (`<kind>@<first event>-<last>`):
    /// decisions are kept by it.
    pub key: String,
    /// `promo`, `link`, `payment`, `qr`, `banner`, `credit_block`.
    pub kind: String,
    /// Source (file) seconds of the cues.
    pub start: f64,
    pub end: f64,
    /// Event ordinals (file order, 0-based) it covers.
    pub events: Vec<usize>,
    /// Their cue numbers.
    pub cues: Vec<usize>,
    /// The cues' display text (masked), one line per cue (at most 40).
    pub text: String,
    pub matches: Vec<SubAdMatch>,
    /// `ad.txt` category.
    pub category: String,
    pub confidence: String,
    /// The verdict's classifier: `offline`, `patterns`, `llm:<provider>/<model>`.
    pub by: String,
    pub reason: String,
    /// `delete`, `trim` or `keep`.
    pub suggested: String,
    /// The options offered (`delete`, `trim`, `keep`).
    pub options: Vec<String>,
    /// Needs a decision (no suggestion is applied until there is one).
    #[serde(default)]
    pub review: bool,
    /// In the end credits (the last 150 s of the track).
    #[serde(default)]
    pub credits: bool,
    /// Positioned like a banner (top of the screen, ≥ 5 s, not dialogue).
    #[serde(default)]
    pub banner: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qr: Option<SubAdQr>,
    /// The text after the trim (masked), when trimming is an option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The keyword verdict next to an LLM's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<AltVerdict>,
}

/// A subtitle track's ad scan.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SubAdsScan {
    /// Hash of the scanned subtitle file (a new file means a new scan).
    pub hash: String,
    /// Image subtitles (PGS, VobSub): not scanned, checked by eye.
    #[serde(default)]
    pub image: bool,
    /// Cues scanned.
    #[serde(default)]
    pub cues: usize,
    pub findings: Vec<SubAdFinding>,
    /// The in-app LLM classifier's run, when it was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier: Option<ClassifierRun>,
}

/// A decision on a subtitle ad finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubAdDecision {
    /// `delete`, `trim` or `keep`.
    pub action: String,
    /// `user`, `claude` or `auto` (a QR code removed by the scan).
    pub by: String,
    /// Kept because it is not an ad at all, as against an ad kept on
    /// purpose (`keep` alone).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_ad: bool,
}

/// Subtitle ad detection state of one subtitle track.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SubAds {
    pub scan: SubAdsScan,
    /// By finding key; kept over a new scan while the key still exists.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub decisions: std::collections::BTreeMap<String, SubAdDecision>,
}

impl SubAds {
    /// The action in effect: the decision, else the suggestion (nothing
    /// while it needs a decision).
    pub fn action<'a>(&'a self, f: &'a SubAdFinding) -> &'a str {
        match self.decisions.get(&f.key) {
            Some(d) => &d.action,
            None if f.review => "keep",
            None => &f.suggested,
        }
    }

    /// The review state of a finding: `suggested`, `needs`, `confirmed`,
    /// `changed` or `rejected`.
    pub fn state(&self, f: &SubAdFinding) -> &'static str {
        match self.decisions.get(&f.key) {
            None if f.review => "needs",
            None => "suggested",
            Some(d) if d.action == f.suggested => "confirmed",
            Some(d) if d.action == "keep" => "rejected",
            Some(_) => "changed",
        }
    }
}

/// Ad detection state of one fit.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AdsState {
    pub candidates: Vec<AdCandidate>,
    /// Cache key of the packed transcript (the `transcript` resource).
    #[serde(default)]
    pub transcript_key: Option<String>,
    pub notes: Vec<String>,
    pub summary: String,
    /// The in-app LLM classifier's run, when it was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classifier: Option<ClassifierRun>,
    /// Transcript stretches that are recognition noise (dub seconds): the
    /// original voices or music written as words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noise: Vec<(f64, f64)>,
}

impl Fit {
    pub fn new(reference: TrackId) -> Self {
        Self {
            reference,
            analysis: None,
            edl: None,
            review: im::Vector::new(),
            ads: None,
            suggested: None,
            decisions: im::OrdMap::new(),
            sync_points: Vec::new(),
            sync_edits: Vec::new(),
            qc_keeps: Vec::new(),
        }
    }

    pub fn unresolved_review(&self) -> impl Iterator<Item = &ReviewItem> {
        self.review.iter().filter(|r| r.resolved.is_none())
    }
}

/// The subtitle-sync method cascade.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "method")]
pub enum SubSyncMethod {
    /// The first method that applies.
    Auto,
    /// Untouched (base subtitles).
    PassThrough,
    /// Follow a fitted audio track's EDL time map (any file).
    /// Recomputed from the fit's current edit list on every read.
    Follow { fit: TrackId },
    /// Align the cues to the speech of the linked fitted audio's own source
    /// (whisper timings), then follow that fit.
    FollowSpeech { fit: TrackId },
    /// Activity alignment against a base subtitle track (`None` = the best
    /// of the base's subtitle tracks).
    BaseSubs {
        #[serde(default)]
        reference: Option<TrackId>,
    },
    /// Activity alignment against the whisper speech timeline of an audio
    /// track (`None` = the base's original-language audio).
    Speech {
        #[serde(default)]
        reference: Option<TrackId>,
    },
    /// A constant offset (ms) and optional ratio `num/den`.
    Manual {
        offset_ms: f64,
        #[serde(default)]
        ratio: Option<(i64, i64)>,
    },
}

impl SubSyncMethod {
    /// The fitted audio track this method links the subtitles to.
    pub fn linked_fit(&self) -> Option<&TrackId> {
        match self {
            SubSyncMethod::Follow { fit } | SubSyncMethod::FollowSpeech { fit } => Some(fit),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            SubSyncMethod::Auto => "auto",
            SubSyncMethod::PassThrough => "pass_through",
            SubSyncMethod::Follow { .. } => "follow",
            SubSyncMethod::FollowSpeech { .. } => "follow_speech",
            SubSyncMethod::BaseSubs { .. } => "base_subs",
            SubSyncMethod::Speech { .. } => "speech",
            SubSyncMethod::Manual { .. } => "manual",
        }
    }
}

/// One piece of a subtitle time map `out = out_start + (src − src_start)·scale`
/// (container seconds).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MapPiece {
    pub src_start: f64,
    pub src_end: f64,
    pub out_start: f64,
    pub scale: f64,
}

/// A low-confidence region of a subtitle sync (output seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubReview {
    pub start_secs: f64,
    pub end_secs: f64,
    pub message: String,
}

/// An accepted subtitle sync result (a cached analysis accepted as an op).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubSyncResult {
    /// The method that produced it (`follow`, `base_subs`, `speech`,
    /// `manual`, `pass_through`).
    pub method: String,
    /// The reference track (fit, base subtitle or speech audio).
    #[serde(default)]
    pub reference: Option<TrackId>,
    /// The time map (container seconds). Empty for pass-through.
    pub pieces: Vec<MapPiece>,
    /// Share of cue time overlapping reference activity before and after.
    #[serde(default)]
    pub confidence_before: Option<f64>,
    #[serde(default)]
    pub confidence_after: Option<f64>,
    #[serde(default)]
    pub cues: usize,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub review: Vec<SubReview>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubSync {
    pub method: SubSyncMethod,
    pub result: Option<SubSyncResult>,
    /// Explicit states of the result's unsure regions (`subs:<track>:<k>`
    /// → `confirmed` / `rejected`); cleared by a new result.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub decisions: std::collections::BTreeMap<String, String>,
    /// Hand edits on top of the sync, applied in order. Kept when the
    /// method or result changes; cleared only by `ClearSubEdits`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<SubEdit>,
}

impl SubSync {
    pub fn new(method: SubSyncMethod) -> Self {
        Self {
            method,
            result: None,
            decisions: Default::default(),
            edits: vec![],
        }
    }
}

/// One hand edit of a subtitle track's output time: inside `[from, to)`
/// (output seconds as the previous edits left them; `None` = open) `t →
/// offset + t·scale`, or the span is removed (`drop`). Ranges are placed in
/// the gaps between cues, so a cue moves whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubEdit {
    /// `shift`, `two_point`, `section`, `move_cue`, `drop_cue`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    #[serde(default)]
    pub offset: f64,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drop: bool,
    /// How many cues it moves (or drops), when made.
    #[serde(default)]
    pub cues: usize,
    /// In words ("Shift all +1.840 s").
    pub label: String,
}

fn one() -> f64 {
    1.0
}

/// A cue's text edited by hand. Keyed by the cue's number in the
/// track's file, not by its time, so a new sync or a followed audio edit
/// keeps it; while the cue is dropped (cut, dropped by hand or removed as
/// an ad) it is not written, and it is written again when the cue comes
/// back. When the file no longer has `original_raw` at `ordinal` the edit
/// is not applied (reported as stale).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueText {
    /// 0-based position of its event in the file (what the writer
    /// replaces).
    pub ordinal: usize,
    /// The event's raw text before the edit, and what it read.
    pub original_raw: String,
    pub original: String,
    /// The new raw text (the original's tags kept) and what it reads.
    pub raw: String,
    pub text: String,
}

/// A cue deleted by hand, keyed like a text edit: its number, the 0-based
/// position of its event in the file and the event's raw text and what it
/// read, so a changed file makes the deletion stale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueKey {
    pub ordinal: usize,
    pub original_raw: String,
    pub original: String,
}

/// Where the output's chapters come from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum ChapterChoice {
    #[default]
    Base,
    Source {
        source: u32,
    },
    None,
}

/// Where a cover image comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum CoverSrc {
    /// An image file (JPEG or PNG).
    File { path: std::path::PathBuf },
    /// An image attachment of the base (mkvmerge attachment id).
    Base { attachment: u32 },
    /// A frame of the base video at `at` seconds.
    Frame { at: f64 },
    /// No cover in this slot, although the base has one (the user removed
    /// the cover kept from the base by default).
    None,
}

/// One chapter of an edited list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterEntry {
    pub start: f64,
    pub name: String,
    #[serde(default = "default_chapter_lang")]
    pub lang: String,
    /// Typed by the user, never generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_uk: Option<String>,
    /// How the time was set ("snapped to an I-frame (was 0:02:58.900)").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn default_chapter_lang() -> String {
    "eng".into()
}

/// What happens to a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagAction {
    /// A source tag kept (source tags are left out by default).
    Keep,
    /// A base tag stripped (the default; kept for older projects).
    Strip,
    /// A base tag with a new value.
    Edit,
    /// A tag of our own.
    Add,
}

/// A change to the output's tags: `target` is `global` or a layout track
/// id; `name` the tag name (for a base tag with that name repeated, the
/// first is meant).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagEdit {
    pub target: String,
    pub name: String,
    pub action: TagAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// The Mux step's cover, chapter, tag and font choices.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MuxExtras {
    /// `None`: the base's own cover (`cover.*`, else `small_cover.*`) when
    /// it has one; `Some(CoverSrc::None)`: no cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<CoverSrc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_land: Option<CoverSrc>,
    /// `None`: the chosen source's chapters; `Some`: the edited list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapters: Option<Vec<ChapterEntry>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<TagEdit>,
    /// Base attachments (ids) kept although they are not fonts or covers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_attachments: Vec<u32>,
    /// Font files the user added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<std::path::PathBuf>,
    /// The scene threshold chapters are placed and checked with
    /// (`None`: 0.30).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_threshold: Option<f64>,
}

#[cfg(test)]
mod tests {
    use crate::state::{Op, ProjectState};

    use super::*;

    #[test]
    fn mks_is_a_container() {
        use std::path::Path;
        assert_eq!(
            SourceKind::of_path(Path::new("Show.S01E01.HBO.mks")),
            SourceKind::Container
        );
        assert_eq!(
            SourceKind::of_path(Path::new("x.MKS")),
            SourceKind::Container
        );
    }

    fn result(review: usize) -> SubSyncResult {
        SubSyncResult {
            method: "speech".into(),
            reference: None,
            pieces: vec![],
            confidence_before: None,
            confidence_after: Some(0.8),
            cues: 10,
            notes: vec![],
            review: (0..review)
                .map(|k| SubReview {
                    start_secs: k as f64 * 10.0,
                    end_secs: k as f64 * 10.0 + 5.0,
                    message: "few cues near speech".into(),
                })
                .collect(),
        }
    }

    /// Unsure subtitle regions take confirmed / rejected; a new sync result
    /// clears them; a project without the field still reads.
    #[test]
    fn subtitle_region_states_follow_the_result() {
        let t = "2:3".to_string();
        let st = Op::AcceptSubSync {
            track: t.clone(),
            result: result(2),
        }
        .apply(&ProjectState::default())
        .unwrap();
        let key = format!("subs:{t}:1");
        let st = Op::SetDecision {
            track: t.clone(),
            key: key.clone(),
            state: Some("confirmed".into()),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(st.sub_syncs[&t].decisions[&key], "confirmed");
        assert!(
            Op::SetDecision {
                track: t.clone(),
                key: key.clone(),
                state: Some("maybe".into()),
            }
            .apply(&st)
            .is_err()
        );
        let json = serde_json::to_string(&st.sub_syncs[&t]).unwrap();
        let old = json.replace(r#","decisions":{"subs:2:3:1":"confirmed"}"#, "");
        assert!(
            serde_json::from_str::<SubSync>(&old)
                .unwrap()
                .decisions
                .is_empty()
        );
        let st = Op::AcceptSubSync {
            track: t.clone(),
            result: result(1),
        }
        .apply(&st)
        .unwrap();
        assert!(st.sub_syncs[&t].decisions.is_empty());
    }

    /// Hand edits append, survive a new method or result, clear on
    /// request, refuse a bad scale; older projects read without them.
    #[test]
    fn subtitle_hand_edits_are_kept_until_cleared() {
        let t = "2:3".to_string();
        let edit = |scale: f64| SubEdit {
            kind: "shift".into(),
            from: None,
            to: None,
            offset: 0.5,
            scale,
            drop: false,
            cues: 10,
            label: "Shift all +0.500 s".into(),
        };
        let st = Op::SubEdit {
            track: t.clone(),
            edit: edit(1.0),
        }
        .apply(&ProjectState::default())
        .unwrap();
        let st = Op::SetSubSync {
            track: t.clone(),
            method: SubSyncMethod::Follow { fit: "1:1".into() },
        }
        .apply(&st)
        .unwrap();
        let st = Op::AcceptSubSync {
            track: t.clone(),
            result: result(0),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(st.sub_syncs[&t].edits.len(), 1);
        assert_eq!(
            st.sub_syncs[&t].method.linked_fit().map(String::as_str),
            Some("1:1")
        );
        assert!(
            Op::SubEdit {
                track: t.clone(),
                edit: edit(0.0),
            }
            .apply(&st)
            .is_err()
        );
        let json = serde_json::to_string(&st.sub_syncs[&t]).unwrap();
        assert!(json.contains("\"edits\""));
        let st = Op::ClearSubEdits { track: t.clone() }.apply(&st).unwrap();
        assert!(st.sub_syncs[&t].edits.is_empty());
        let json = serde_json::to_string(&st.sub_syncs[&t]).unwrap();
        assert!(!json.contains("edits"));
        assert!(
            serde_json::from_str::<SubSync>(&json)
                .unwrap()
                .edits
                .is_empty()
        );
    }

    /// A cue text edit is stored by cue number, survives a new method and
    /// result, goes back to the original on request (the track's map goes
    /// when empty); an empty text and a second "back" are refused; older
    /// projects read without it.
    #[test]
    fn cue_texts_are_kept_by_cue_number() {
        let t = "2:3".to_string();
        let text = CueText {
            ordinal: 4,
            original_raw: "{\\an8}Друга\\Nрядок".into(),
            original: "Друга\nрядок".into(),
            raw: "{\\an8}Друга\\Nзмінена".into(),
            text: "Друга\nзмінена".into(),
        };
        let set = |st: &ProjectState, x: Option<CueText>| {
            Op::SetCueText {
                track: t.clone(),
                cue: 2,
                text: x,
            }
            .apply(st)
        };
        let st0 = ProjectState::default();
        let st = set(&st0, Some(text.clone())).unwrap();
        let st = Op::SetSubSync {
            track: t.clone(),
            method: SubSyncMethod::Follow { fit: "1:1".into() },
        }
        .apply(&st)
        .unwrap();
        let st = Op::AcceptSubSync {
            track: t.clone(),
            result: result(0),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(st.sub_texts[&t][&2], text);
        let json = serde_json::to_string(&st).unwrap();
        let back: ProjectState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sub_texts, st.sub_texts);
        let mut empty = text.clone();
        empty.text = " ".into();
        assert!(set(&st, Some(empty)).is_err());
        let st = set(&st, None).unwrap();
        assert!(st.sub_texts.is_empty());
        assert!(set(&st, None).is_err());
        assert!(!serde_json::to_string(&st).unwrap().contains("sub_texts"));
        assert!(
            serde_json::from_str::<ProjectState>(&serde_json::to_string(&st0).unwrap())
                .unwrap()
                .sub_texts
                .is_empty()
        );
    }

    /// Deleted cues are stored by cue number, survive a new method and
    /// result, come back on request; a second delete and a restore of a cue
    /// that isn't deleted are refused; older projects read without it.
    #[test]
    fn deleted_cues_are_kept_by_cue_number() {
        let t = "2:3".to_string();
        let key = |o: usize| CueKey {
            ordinal: o,
            original_raw: format!("raw {o}"),
            original: format!("text {o}"),
        };
        let st0 = ProjectState::default();
        let st = Op::DeleteCues {
            track: t.clone(),
            cues: vec![(2, key(1)), (5, key(4))],
        }
        .apply(&st0)
        .unwrap();
        let st = Op::AcceptSubSync {
            track: t.clone(),
            result: result(0),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(st.sub_deleted[&t].len(), 2);
        assert_eq!(st.sub_deleted[&t][&5], key(4));
        let back: ProjectState =
            serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(back.sub_deleted, st.sub_deleted);
        let again = Op::DeleteCues {
            track: t.clone(),
            cues: vec![(2, key(1))],
        };
        assert!(again.apply(&st).is_err());
        let restore = |st: &ProjectState, c: Vec<usize>| {
            Op::RestoreCues {
                track: t.clone(),
                cues: c,
            }
            .apply(st)
        };
        assert!(restore(&st, vec![3]).is_err());
        let st = restore(&st, vec![2]).unwrap();
        assert_eq!(st.sub_deleted[&t].len(), 1);
        let st = restore(&st, vec![5]).unwrap();
        assert!(st.sub_deleted.is_empty());
        assert!(!serde_json::to_string(&st).unwrap().contains("sub_deleted"));
    }

    /// A new scan keeps the decisions whose finding is still there; a
    /// decision must be one of the finding's options.
    #[test]
    fn subtitle_ad_decisions_survive_a_rescan() {
        let f = |key: &str| SubAdFinding {
            id: 1,
            key: key.into(),
            kind: "link".into(),
            start: 1.0,
            end: 2.0,
            events: vec![0],
            cues: vec![1],
            text: "t.me/x".into(),
            matches: vec![],
            category: "telegram_promo".into(),
            confidence: "high".into(),
            by: "patterns".into(),
            reason: String::new(),
            suggested: "delete".into(),
            options: vec!["delete".into(), "keep".into()],
            review: false,
            credits: false,
            banner: false,
            qr: None,
            after: None,
            alt: None,
        };
        let t: TrackId = "3:0".into();
        let scan = |keys: &[&str]| SubAdsScan {
            hash: "h".into(),
            findings: keys.iter().map(|k| f(k)).collect(),
            ..Default::default()
        };
        let st = Op::SetSubAds {
            track: t.clone(),
            scan: scan(&["link@0-0", "link@5-5"]),
        }
        .apply(&ProjectState::default())
        .unwrap();
        assert_eq!(st.sub_ads[&t].state(&f("link@0-0")), "suggested");
        assert_eq!(st.sub_ads[&t].action(&f("link@0-0")), "delete");
        let dec = |k: &str, a: Option<&str>| Op::DecideSubAd {
            track: t.clone(),
            key: k.into(),
            action: a.map(str::to_string),
            by: "user".into(),
            not_ad: false,
        };
        assert!(dec("link@0-0", Some("trim")).apply(&st).is_err());
        let st = dec("link@0-0", Some("keep")).apply(&st).unwrap();
        let st = dec("link@5-5", Some("delete")).apply(&st).unwrap();
        assert_eq!(st.sub_ads[&t].state(&f("link@0-0")), "rejected");
        assert_eq!(st.sub_ads[&t].state(&f("link@5-5")), "confirmed");
        let st = Op::SetSubAds {
            track: t.clone(),
            scan: scan(&["link@0-0"]),
        }
        .apply(&st)
        .unwrap();
        assert_eq!(st.sub_ads[&t].decisions.len(), 1);
        assert_eq!(st.sub_ads[&t].action(&f("link@0-0")), "keep");
        let st = dec("link@0-0", None).apply(&st).unwrap();
        assert!(st.sub_ads[&t].decisions.is_empty());
    }
}
