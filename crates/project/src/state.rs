//! `ProjectState` and the `Op` enum.

use std::collections::BTreeMap;
use std::path::PathBuf;

use edl::{Edl, EdlOp, Residual, ReviewItem};
use serde::{Deserialize, Serialize};

use crate::error::ProjectError;
use crate::layout::*;

/// Project-wide settings (stored in history like everything else).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    /// A folder with each tool in its upstream layout, used for tool
    /// overrides.
    pub video_tools: Option<PathBuf>,
    /// Bundled `tools\` folder.
    pub tools_dir: Option<PathBuf>,
    /// AAC/AC3 bridges at joins; `None` = codec default (on for AAC).
    pub bridges: Option<bool>,
    /// Parallel patch encodes; `None` = half the cores.
    pub threads: Option<usize>,
    /// Encoder override: `qaac`, `deew`, `fake`.
    pub encoder: Option<String>,
    /// Database IDs for the release's global tags. Only IDs given
    /// here are written; nothing is looked up online.
    #[serde(default)]
    pub imdb: Option<String>,
    /// `N`, `movie/N` or `tv/N`.
    #[serde(default)]
    pub tmdb: Option<String>,
    /// `N`, `series/N` or `movies/N`.
    #[serde(default)]
    pub tvdb: Option<String>,
    /// Per-tool override paths (Settings → Tools), keyed by tool name
    /// (`ffmpeg`, `eac3to`, `libmpv`, …). They win over `video_tools` and
    /// the bundled `tools\` folder.
    #[serde(default)]
    pub tool_overrides: BTreeMap<String, PathBuf>,
    /// Original language of the work (ISO 639-2): the default fit
    /// reference and the auto-arrange order. Unset = guessed from the base.
    #[serde(default)]
    pub original_lang: Option<String>,
    /// Whisper model for speech timelines (default `medium`).
    #[serde(default)]
    pub whisper_model: Option<String>,
    /// The user said the base release is enough (step 2 done without
    /// other files).
    #[serde(default)]
    pub base_only: Option<bool>,
    /// Default release tag for the name (optional; pages/33 "if needed").
    #[serde(default)]
    pub release_tag: Option<String>,
    /// The sync tolerance, ms: the drift plan's limit, the predicted sync's
    /// and QC's final-sync limit. Absent in a project made before it: 20
    /// ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_tolerance_ms: Option<f64>,
}

impl Settings {
    /// The sync tolerance in effect, ms: the stored one, else 20 ms (a
    /// project saved without one keeps QC's old limit).
    pub fn sync_tolerance(&self) -> f64 {
        self.sync_tolerance_ms
            .filter(|x| x.is_finite())
            .unwrap_or(edl::predict::LEGACY_SYNC_TOLERANCE_MS)
    }
}

/// A timeline marker with a note (`player_mark`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: u32,
    /// Seconds on the output timeline.
    pub at_secs: f64,
    pub note: String,
}

/// One input stream: a file plus a stream selector (`jpn`, `3`, or empty
/// for the first audio stream).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamRef {
    pub path: PathBuf,
    pub stream: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sources {
    /// The base video file.
    pub base: PathBuf,
    /// Reference audio (usually a track of the base).
    pub reference: StreamRef,
    pub dub: StreamRef,
}

/// What an accepted analysis contributed (the MatchMap itself is a cached
/// artifact, not state).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    /// Artifact key of the MatchMap.
    pub matchmap_key: String,
    pub summary: String,
    pub residuals: Vec<Residual>,
    pub notes: Vec<String>,
    /// Container delay of the reference stream (the output is muxed with
    /// it).
    pub ref_container_delay_secs: f64,
    /// A small constant drift: the frame-copy and full-retime plans, the
    /// choice and the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<Box<edl::DriftPlans>>,
    /// Fills on black frames of the base: act-break pauses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pauses: Vec<ActBreakPause>,
    /// The start / end check of this dub: stretches `[start, end]` (output
    /// seconds) in the first and last 3 s where the result sounds and its
    /// reference is silent. `None`: not checked (analyses before it, or a
    /// frame-copy fit of a 44.1 kHz dub).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<Vec<[f64; 2]>>,
    /// The predicted final sync of the edit list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicted: Option<edl::SyncPrediction>,
}

/// A fill from the original that sits on black frames of the base video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActBreakPause {
    pub start_secs: f64,
    pub end_secs: f64,
    /// Black frames inside the fill, seconds.
    pub black_secs: f64,
    /// The fill's decision key (`fill@a-b`, output samples).
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProjectState {
    pub settings: Settings,
    /// Input files; their streams form the pool.
    #[serde(default)]
    pub sources: im::Vector<SourceEntry>,
    /// The base source: its video defines the output timeline.
    #[serde(default)]
    pub base: Option<u32>,
    /// Output tracks in output order (included tracks only).
    #[serde(default)]
    pub layout: im::Vector<OutputTrack>,
    /// Per fitted audio track. Behind an `Arc`: a `Fit` is about 800
    /// bytes, and `im`'s B-tree moves whole nodes of 64 values on the
    /// stack while it inserts, which took about 0.6 MB of stack in a
    /// release build and over 2 MB in a debug build (more than a tokio
    /// blocking thread has).
    #[serde(default)]
    pub fits: im::OrdMap<TrackId, std::sync::Arc<Fit>>,
    /// Per synced subtitle track (behind an `Arc` like `fits`).
    #[serde(default)]
    pub sub_syncs: im::OrdMap<TrackId, std::sync::Arc<SubSync>>,
    /// Subtitle ad detection per subtitle track.
    #[serde(default, skip_serializing_if = "im::OrdMap::is_empty")]
    pub sub_ads: im::OrdMap<TrackId, std::sync::Arc<SubAds>>,
    /// Cue texts edited by hand per subtitle track, by cue number.
    #[serde(default, skip_serializing_if = "im::OrdMap::is_empty")]
    pub sub_texts: im::OrdMap<TrackId, BTreeMap<usize, CueText>>,
    /// Cues deleted by hand per subtitle track, by cue number.
    #[serde(default, skip_serializing_if = "im::OrdMap::is_empty")]
    pub sub_deleted: im::OrdMap<TrackId, BTreeMap<usize, CueKey>>,
    #[serde(default)]
    pub chapters: ChapterChoice,
    /// Cover, edited chapters, tag edits and added fonts.
    #[serde(default, skip_serializing_if = "is_default_extras")]
    pub mux_extras: MuxExtras,
    /// Timeline markers.
    #[serde(default)]
    pub markers: im::Vector<Marker>,
    /// A legacy (single-dub) history was replayed; the sources still need
    /// probing (done by `Op::MigrateLegacy` when the project is opened).
    #[serde(default)]
    pub legacy_pending: bool,
    /// Guessed values not yet confirmed: per pool track, field → reason
    /// (`layout::suggest`). Cleared by the user's edits and by
    /// `ConfirmSuggestions`.
    #[serde(default)]
    pub suggestions: im::OrdMap<TrackId, BTreeMap<String, String>>,
    /// Check's moments: review items (`"<track>|<key>"`) the user keeps
    /// apart from their moment ("Keep it in one dub…").
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub apart: std::collections::BTreeSet<String>,
}

fn is_default_extras(e: &MuxExtras) -> bool {
    *e == MuxExtras::default()
}

impl ProjectState {
    /// Brings review items derived by older versions up to date (on every
    /// state load, so snapshots and replays agree): an outro item without
    /// `keep_silence` gets it. Defaults and choices are kept. Returns the
    /// number of items changed.
    pub fn migrate_review_options(&mut self) -> usize {
        let mut n = 0;
        let keys: Vec<TrackId> = self.fits.keys().cloned().collect();
        for k in keys {
            let Some(f) = self.fits.get_mut(&k).map(std::sync::Arc::make_mut) else {
                continue;
            };
            let rate = f.edl.as_ref().map_or(48_000, |e| e.rate);
            for r in f.review.iter_mut() {
                if r.add_missing_keep_silence(rate) {
                    n += 1;
                }
            }
        }
        n
    }

    /// Unresolved review items of every fit.
    pub fn unresolved_review(&self) -> impl Iterator<Item = &ReviewItem> {
        self.fits.values().flat_map(|f| f.unresolved_review())
    }

    /// The open suggestions of a track (field → reason).
    pub fn suggestions_of(&self, track: &str) -> BTreeMap<String, String> {
        self.suggestions.get(track).cloned().unwrap_or_default()
    }

    /// Removes suggestion `fields` of `track` (an edit by the user).
    fn clear_suggestions(&mut self, track: &str, fields: &[&str]) {
        if let Some(m) = self.suggestions.get_mut(track) {
            for f in fields {
                m.remove(*f);
            }
            if m.is_empty() {
                self.suggestions.remove(track);
            }
        }
    }

    pub fn source(&self, id: u32) -> Option<&SourceEntry> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn base_source(&self) -> Option<&SourceEntry> {
        self.base.and_then(|b| self.source(b))
    }

    /// Next free source id.
    pub fn next_source_id(&self) -> u32 {
        self.sources.iter().map(|s| s.id + 1).max().unwrap_or(0)
    }

    /// The source and (when probed and an index) the pool stream of a
    /// track id.
    pub fn pool_stream(&self, track: &str) -> Option<(&SourceEntry, Option<&PoolStream>)> {
        let (sid, st) = split_track_id(track)?;
        let src = self.source(sid)?;
        let ps = st.parse::<u32>().ok().and_then(|i| src.stream(i));
        Some((src, ps))
    }

    /// File + stream selector of a track id.
    pub fn stream_ref(&self, track: &str) -> Option<StreamRef> {
        let (sid, st) = split_track_id(track)?;
        let src = self.source(sid)?;
        Some(StreamRef {
            path: src.path.clone(),
            stream: st.to_string(),
        })
    }

    pub fn layout_index(&self, track: &str) -> Option<usize> {
        self.layout.iter().position(|t| t.track == track)
    }

    pub fn output_track(&self, track: &str) -> Option<&OutputTrack> {
        self.layout.iter().find(|t| t.track == track)
    }

    /// Fitted tracks in output order (layout `Fit` entries), then fits not
    /// in the layout.
    pub fn fit_ids(&self) -> Vec<TrackId> {
        let mut v: Vec<TrackId> = self
            .layout
            .iter()
            .filter(|t| t.treatment == Treatment::Fit && self.fits.contains_key(&t.track))
            .map(|t| t.track.clone())
            .collect();
        for k in self.fits.keys() {
            if !v.contains(k) {
                v.push(k.clone());
            }
        }
        v
    }

    /// Fits that are in the output layout.
    pub fn active_fit_ids(&self) -> Vec<TrackId> {
        self.layout
            .iter()
            .filter(|t| t.treatment == Treatment::Fit && self.fits.contains_key(&t.track))
            .map(|t| t.track.clone())
            .collect()
    }

    /// The fit an op or request without a track refers to: the only fit,
    /// else the first fitted track of the layout.
    pub fn default_fit_id(&self) -> Option<TrackId> {
        self.fit_ids().into_iter().next()
    }

    /// Resolves `track` (or the default fit).
    pub fn fit_id(&self, track: Option<&str>) -> Result<TrackId, ProjectError> {
        match track.filter(|t| !t.is_empty()) {
            Some(t) if self.fits.contains_key(t) => Ok(t.to_string()),
            Some(t) => Err(ProjectError::Op(format!("track {t} is not a fitted track"))),
            None => self
                .default_fit_id()
                .ok_or_else(|| ProjectError::Op("no fitted track yet".into())),
        }
    }

    /// The EDL of a fit (`None` = the default fit).
    pub fn edl(&self, track: Option<&str>) -> Option<&Edl> {
        self.fit(track).ok().and_then(|(_, f)| f.edl.as_ref())
    }

    pub fn fit(&self, track: Option<&str>) -> Result<(TrackId, &Fit), ProjectError> {
        let id = self.fit_id(track)?;
        let f = &self.fits[&id];
        Ok((id, f))
    }

    /// The base / reference / dub view of one fit (what the single-dub
    /// pipeline works on).
    pub fn fit_sources(&self, track: &str) -> Option<Sources> {
        let fit = self.fits.get(track)?;
        let base = self
            .base_source()
            .map(|s| s.path.clone())
            .or_else(|| self.stream_ref(&fit.reference).map(|r| r.path))?;
        Some(Sources {
            base,
            reference: self.stream_ref(&fit.reference)?,
            dub: self.stream_ref(track)?,
        })
    }

    /// The default reference for a new fit: the base's original-language
    /// audio. Without a language hint, the first base audio track that is
    /// neither Ukrainian nor English, else English, else the first one.
    pub fn default_reference(&self, original_lang: Option<&str>) -> Option<TrackId> {
        let base = self.base_source()?;
        let audio: Vec<&PoolStream> = base
            .streams
            .iter()
            .flatten()
            .filter(|s| s.kind == StreamKind::Audio && !s.commentary)
            .collect();
        let pick = original_lang
            .and_then(|o| audio.iter().find(|s| s.lang == o))
            .or_else(|| audio.iter().find(|s| s.lang != "ukr" && s.lang != "eng"))
            .or_else(|| audio.iter().find(|s| s.lang == "eng"))
            .or_else(|| audio.first());
        pick.map(|s| track_id(base.id, s.index))
    }

    fn fit_mut(&mut self, track: &Option<TrackId>) -> Result<&mut Fit, ProjectError> {
        let id = self.fit_id(track.as_deref())?;
        Ok(std::sync::Arc::make_mut(
            self.fits.get_mut(&id).expect("resolved"),
        ))
    }

    /// Makes sure a Fit / SubSync exists for a layout entry's treatment.
    fn ensure_work(
        &mut self,
        t: &OutputTrack,
        reference: Option<&TrackId>,
    ) -> Result<(), ProjectError> {
        match &t.treatment {
            Treatment::Fit => {
                if let Some(r) = reference
                    && r == &t.track
                {
                    return Err(ProjectError::Op(format!(
                        "track {} cannot be its own reference",
                        t.track
                    )));
                }
                if !self.fits.contains_key(&t.track) {
                    let r = reference
                        .cloned()
                        .or_else(|| self.default_reference(None))
                        .ok_or_else(|| {
                            ProjectError::Op(format!(
                                "no reference for fitted track {} (the base has no audio)",
                                t.track
                            ))
                        })?;
                    self.fits.insert(t.track.clone(), Fit::new(r).into());
                } else if let Some(r) = reference {
                    let f = self.fits.get_mut(&t.track).expect("exists");
                    if &f.reference != r {
                        *f = Fit::new(r.clone()).into();
                    }
                }
            }
            Treatment::SubSync => {
                if !self.sub_syncs.contains_key(&t.track) {
                    self.sub_syncs
                        .insert(t.track.clone(), SubSync::new(SubSyncMethod::Auto).into());
                }
            }
            Treatment::PassThrough | Treatment::Derived { .. } => {}
        }
        Ok(())
    }

    fn check_pool(&self, t: &OutputTrack) -> Result<(), ProjectError> {
        if matches!(t.treatment, Treatment::Derived { .. }) {
            return Ok(());
        }
        let (src, ps) = self
            .pool_stream(&t.track)
            .ok_or_else(|| ProjectError::Op(format!("no pool track {}", t.track)))?;
        if src.streams.is_some() && ps.is_none() {
            return Err(ProjectError::Op(format!(
                "{} has no stream {}",
                src.file_name(),
                t.track
            )));
        }
        Ok(())
    }

    /// Legacy `SetSources` → sources + one fitted track (+ pending
    /// migration).
    fn apply_legacy_sources(&mut self, s: &Sources) {
        let mut sources = im::Vector::new();
        let id_of = |p: &std::path::Path, sources: &mut im::Vector<SourceEntry>| -> u32 {
            if let Some(e) = sources.iter().find(|e: &&SourceEntry| e.path == p) {
                return e.id;
            }
            let id = sources.len() as u32;
            sources.push_back(SourceEntry {
                id,
                path: p.to_owned(),
                kind: SourceKind::of_path(p),
                streams: None,
                attachments: vec![],
                chapters: 0,
                duration_secs: None,
            });
            id
        };
        let b = id_of(&s.base, &mut sources);
        let r = id_of(&s.reference.path, &mut sources);
        let d = id_of(&s.dub.path, &mut sources);
        let reference = format!("{r}:{}", s.reference.stream);
        let dub = format!("{d}:{}", s.dub.stream);
        self.sources = sources;
        self.base = Some(b);
        self.fits = im::OrdMap::new();
        self.fits.insert(dub.clone(), Fit::new(reference).into());
        self.sub_syncs = im::OrdMap::new();
        self.layout = im::Vector::new();
        self.layout.push_back(OutputTrack::new(
            dub,
            Treatment::Fit,
            StreamKind::Audio,
            "ukr",
        ));
        self.chapters = ChapterChoice::Base;
        self.legacy_pending = true;
    }
}

/// Who made a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Mcp,
    Auto,
}

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Actor::User => "user",
            Actor::Mcp => "mcp",
            Actor::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Actor::User),
            "mcp" => Some(Actor::Mcp),
            "auto" => Some(Actor::Auto),
            _ => None,
        }
    }
}

/// A deterministic state transition. Replaying ops reproduces the state.
///
/// Fit ops (`AcceptAnalysis`, `ResolveReview`, `Edit`) carry the fitted
/// track they apply to; `None` (every op written by schema 2) means the
/// project's default fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum Op {
    /// The root node.
    Init,
    SetSettings {
        settings: Settings,
    },
    /// Legacy (schema ≤ 2) single-dub import: replayed into sources + one
    /// fitted track, then migrated on open (`MigrateLegacy`).
    SetSources {
        sources: Sources,
    },
    /// Accepts an analysis: the derived EDL (with gains and boundary
    /// placement already estimated) and its review items.
    AcceptAnalysis {
        analysis: Analysis,
        edl: Edl,
        review: Vec<ReviewItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
    },
    ResolveReview {
        item: u32,
        option: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
    },
    Edit {
        edit: EdlOp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
    },
    /// Adds a timeline marker with the next free id.
    AddMarker {
        at_secs: f64,
        note: String,
    },
    RemoveMarker {
        id: u32,
    },
    /// Several ops as one history node (e.g. an MCP batch).
    Batch {
        ops: Vec<Op>,
    },
    // ---------------------------------------------------------- pool
    /// Adds a probed source to the pool (the first one becomes the base).
    AddSource {
        source: SourceEntry,
    },
    /// Removes a source, its layout tracks, fits and subtitle syncs.
    RemoveSource {
        id: u32,
    },
    /// A moved source found again: its new path. Its tracks, fits and
    /// decisions stay.
    RelinkSource {
        id: u32,
        path: PathBuf,
    },
    /// Records a pool audio stream's bitrate measured from its demuxed
    /// stream (the file has no bitrate tag).
    SetStreamBitrate {
        track: TrackId,
        bitrate_kbps: u32,
    },
    SetBase {
        id: u32,
    },
    /// The probe-on-open migration of a legacy project: probed sources,
    /// track-id renames (selector → stream index) and the base tracks added
    /// as pass-through.
    MigrateLegacy {
        sources: Vec<SourceEntry>,
        renames: Vec<(TrackId, TrackId)>,
        add: Vec<OutputTrack>,
    },
    // ---------------------------------------------------------- layout
    /// Ticks a pool track (at `at`, default the end). A fitted track gets a
    /// fit against `reference` (default: the base's original audio).
    IncludeTrack {
        entry: OutputTrack,
        #[serde(default)]
        at: Option<usize>,
        #[serde(default)]
        reference: Option<TrackId>,
    },
    /// Unticks (strips) a track. Its fit work is kept.
    ExcludeTrack {
        track: TrackId,
    },
    MoveTrack {
        track: TrackId,
        to: usize,
    },
    /// Replaces the whole layout (auto-arrange, drag reorder).
    SetLayout {
        layout: Vec<OutputTrack>,
    },
    SetTrackProps {
        track: TrackId,
        props: TrackProps,
    },
    SetTreatment {
        track: TrackId,
        treatment: Treatment,
    },
    /// Changes a fit's reference (drops its analysis and EDL).
    SetReference {
        track: TrackId,
        reference: TrackId,
    },
    SetChapters {
        chapters: ChapterChoice,
    },
    /// Replaces the Mux step's cover / chapters / tags / fonts choices.
    SetMuxExtras {
        extras: MuxExtras,
    },
    /// Chooses a subtitle sync method (drops the previous result).
    SetSubSync {
        track: TrackId,
        method: SubSyncMethod,
    },
    /// Accepts a subtitle sync result.
    AcceptSubSync {
        track: TrackId,
        result: SubSyncResult,
    },
    /// Appends a hand edit to a subtitle track.
    SubEdit {
        track: TrackId,
        edit: SubEdit,
    },
    /// Removes a subtitle track's hand edits.
    ClearSubEdits {
        track: TrackId,
    },
    /// Sets the text of one cue; `None` brings back its original text.
    SetCueText {
        track: TrackId,
        cue: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<CueText>,
    },
    /// Deletes cues of a subtitle track, keyed by cue number.
    DeleteCues {
        track: TrackId,
        cues: Vec<(usize, CueKey)>,
    },
    /// Brings deleted cues back.
    RestoreCues {
        track: TrackId,
        cues: Vec<usize>,
    },
    // ---------------------------------------------------------- ads
    /// Stores an ad detection result and appends its review items (kind
    /// `ad`, ids continuing). Earlier ad review items are removed first
    /// (their `keep` restored). Each new item's option in effect (its
    /// `resolved`, else its default) is spliced into the EDL; `resolved`
    /// marks decisions that need no review.
    SetAds {
        ads: AdsState,
        review: Vec<ReviewItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
    },
    /// Stores a subtitle track's ad scan. Decisions whose finding key is
    /// still found are kept.
    SetSubAds {
        track: TrackId,
        scan: SubAdsScan,
    },
    /// Decides a subtitle ad finding (`delete`, `trim`, `keep`; `None`
    /// returns it to its suggestion).
    DecideSubAd {
        track: TrackId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        by: String,
        /// With `keep`: not an ad at all.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        not_ad: bool,
    },
    // ---------------------------------------------------------- suggestions
    /// Records guessed values (merged per track and field).
    SetSuggestions {
        suggestions: Vec<Suggestion>,
    },
    /// Confirms suggestions: of the given tracks, or of every track; only
    /// the given fields when `fields` is set.
    ConfirmSuggestions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<TrackId>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fields: Option<Vec<String>>,
    },
    /// Relabels an ad candidate (category / action by Claude or the user).
    /// Resolving its review item is a separate `ResolveReview`.
    LabelAd {
        id: u32,
        category: String,
        action: String,
        by: String,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<TrackId>,
    },
    // ---------------------------------------------------------- decisions
    /// Sets (or clears, with `None`) the explicit state of one editor
    /// decision of a fit (`confirmed` or `rejected`).
    SetDecision {
        track: TrackId,
        key: String,
        #[serde(default)]
        state: Option<String>,
    },
    // ---------------------------------------------------------- sync by hand
    /// Replaces a fit's sync points and its list of hand sync changes;
    /// recorded in one batch with the edits it made.
    SetSync {
        track: TrackId,
        points: Vec<crate::layout::SyncPoint>,
        edits: Vec<crate::layout::SyncEdit>,
    },
    /// Keeps a review item apart from its Check moment, or groups it again
    /// ("Keep it in one dub…"); `item` is `"<track>|<key>"`.
    SetApart {
        item: String,
        apart: bool,
    },
    /// The predicted final sync of a fit and its `sync_step` review items:
    /// the open ones are replaced, resolved ones stay. `predicted: None`
    /// keeps the stored prediction.
    SetSyncSteps {
        track: TrackId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        predicted: Option<edl::SyncPrediction>,
        items: Vec<ReviewItem>,
    },
    /// Why a review item was resolved as it was (`review_accept {reason}`).
    SetReviewReason {
        track: TrackId,
        item: u32,
        reason: Option<String>,
    },
    /// Stores a QC keep with its reason on a fit, replacing one of the same
    /// check and range; `remove` takes it back.
    SetQcKeep {
        track: TrackId,
        keep: crate::layout::QcKeep,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove: bool,
    },
}

/// Decision states a user can set.
pub const DECISION_STATES: &[&str] = &["confirmed", "rejected"];

impl Op {
    pub fn summary(&self) -> String {
        let on = |t: &Option<TrackId>| t.as_ref().map(|t| format!(" [{t}]")).unwrap_or_default();
        match self {
            Op::Init => "init".into(),
            Op::SetSettings { .. } => "set settings".into(),
            Op::SetSources { sources } => format!(
                "set sources: ref {}#{} dub {}#{}",
                file_name(&sources.reference.path),
                sources.reference.stream,
                file_name(&sources.dub.path),
                sources.dub.stream
            ),
            Op::AcceptAnalysis {
                edl, review, track, ..
            } => format!(
                "accept analysis{}: {} items, {} review",
                on(track),
                edl.items.len(),
                review.len()
            ),
            Op::ResolveReview {
                item,
                option,
                track,
            } => format!("resolve review{} #{item}: {option}", on(track)),
            Op::Edit { edit, track } => format!(
                "edit{}: {}",
                on(track),
                serde_json::to_string(edit).unwrap_or_default()
            ),
            Op::AddMarker { at_secs, note } => format!("marker at {at_secs:.3} s: {note}"),
            Op::RemoveMarker { id } => format!("remove marker #{id}"),
            Op::Batch { ops } => format!("batch of {}", ops.len()),
            Op::AddSource { source } => {
                format!("add source #{} {}", source.id, file_name(&source.path))
            }
            Op::RemoveSource { id } => format!("remove source #{id}"),
            Op::RelinkSource { id, path } => {
                format!("relink source #{id} to {}", file_name(path))
            }
            Op::SetStreamBitrate {
                track,
                bitrate_kbps,
            } => format!("bitrate of {track} = {bitrate_kbps} kbps (measured)"),
            Op::SetBase { id } => format!("base = source #{id}"),
            Op::MigrateLegacy { sources, add, .. } => format!(
                "migrate legacy project: {} source(s) probed, {} base track(s) added",
                sources.len(),
                add.len()
            ),
            Op::IncludeTrack { entry, .. } => format!(
                "include {} ({}, {})",
                entry.track,
                entry.treatment.name(),
                entry.lang
            ),
            Op::ExcludeTrack { track } => format!("strip {track}"),
            Op::MoveTrack { track, to } => format!("move {track} to #{to}"),
            Op::SetLayout { layout } => format!("set layout ({} tracks)", layout.len()),
            Op::SetTrackProps { track, .. } => format!("track {track} properties"),
            Op::SetTreatment { track, treatment } => {
                format!("track {track} treatment: {}", treatment.name())
            }
            Op::SetReference { track, reference } => {
                format!("track {track} reference: {reference}")
            }
            Op::SetChapters { chapters } => format!("chapters: {chapters:?}"),
            Op::SetMuxExtras { .. } => "cover, chapters, tags and fonts".into(),
            Op::SetSubSync { track, method } => {
                format!("subtitles {track} sync method: {}", method.name())
            }
            Op::AcceptSubSync { track, result } => format!(
                "accept subtitle sync {track}: {} ({} piece(s))",
                result.method,
                result.pieces.len()
            ),
            Op::SubEdit { track, edit } => format!("subtitles {track}: {}", edit.label),
            Op::ClearSubEdits { track } => format!("subtitles {track}: hand edits removed"),
            Op::SetCueText { track, cue, text } => match text {
                Some(_) => format!("subtitles {track}: cue {cue} text edited"),
                None => format!("subtitles {track}: cue {cue} back to its original text"),
            },
            Op::DeleteCues { track, cues } => {
                format!("subtitles {track}: {} cue(s) deleted", cues.len())
            }
            Op::RestoreCues { track, cues } => {
                format!("subtitles {track}: {} cue(s) restored", cues.len())
            }
            Op::SetSuggestions { suggestions } => {
                format!("{} suggestion(s)", suggestions.len())
            }
            Op::ConfirmSuggestions { tracks, .. } => match tracks {
                Some(t) => format!("confirm suggestions of {}", t.join(", ")),
                None => "confirm all suggestions".into(),
            },
            Op::SetAds { ads, review, track } => format!(
                "ads{}: {} candidate(s), {} review item(s)",
                on(track),
                ads.candidates.len(),
                review.len()
            ),
            Op::LabelAd {
                id,
                category,
                action,
                by,
                track,
                ..
            } => format!("label ad{} #{id}: {category} → {action} ({by})", on(track)),
            Op::SetSubAds { track, scan } => {
                format!("subtitle ads {track}: {} finding(s)", scan.findings.len())
            }
            Op::DecideSubAd {
                track,
                key,
                action,
                by,
                ..
            } => format!(
                "subtitle ad {track} {key}: {} ({by})",
                action.as_deref().unwrap_or("back to the suggestion")
            ),
            Op::SetDecision { track, key, state } => format!(
                "decision [{track}] {key}: {}",
                state.as_deref().unwrap_or("cleared")
            ),
            Op::SetSync {
                track,
                points,
                edits,
            } => format!(
                "sync by hand [{track}]: {} point(s), {} change(s)",
                points.len(),
                edits.len()
            ),
            Op::SetSyncSteps { track, items, .. } => {
                format!("predicted sync [{track}]: {} sync step(s)", items.len())
            }
            Op::SetReviewReason { track, item, .. } => {
                format!("review #{item} [{track}]: reason")
            }
            Op::SetApart { item, apart } => format!(
                "{item}: {}",
                if *apart {
                    "kept apart"
                } else {
                    "back in its moment"
                }
            ),
            Op::SetQcKeep {
                track,
                keep,
                remove,
            } => format!(
                "qc keep [{track}] {} {}–{}: {}",
                keep.check,
                keep.start,
                keep.end,
                if *remove { "taken back" } else { "kept" }
            ),
        }
    }

    pub fn apply(&self, s: &ProjectState) -> Result<ProjectState, ProjectError> {
        let mut s = s.clone();
        match self {
            Op::Init => {}
            Op::SetSettings { settings } => s.settings = settings.clone(),
            Op::SetSources { sources } => s.apply_legacy_sources(sources),
            Op::AcceptAnalysis {
                analysis,
                edl,
                review,
                track,
            } => {
                let f = s.fit_mut(track)?;
                f.analysis = Some(analysis.clone());
                f.edl = Some(edl.clone());
                f.suggested = Some(edl.clone());
                f.decisions = im::OrdMap::new();
                // A new derivation replaces the hand offsets, boundaries and
                // ranges found again; sync points stay and were honoured.
                f.sync_edits.retain(|e| e.kind == "point");
                f.review = review
                    .iter()
                    .cloned()
                    .map(|mut r| {
                        r.add_missing_keep_silence(edl.rate);
                        r
                    })
                    .collect();
            }
            Op::ResolveReview {
                item,
                option,
                track,
            } => {
                let f = s.fit_mut(track)?;
                let idx = f
                    .review
                    .iter()
                    .position(|r| r.id == *item)
                    .ok_or_else(|| ProjectError::Op(format!("no review item {item}")))?;
                let edl = f
                    .edl
                    .as_mut()
                    .ok_or_else(|| ProjectError::Op("no EDL yet".into()))?;
                let r = f.review.get_mut(idx).expect("found by position");
                edl::ops::resolve_review(edl, r, option)?;
                r.resolved = Some(option.clone());
            }
            Op::Edit { edit, track } => {
                let edl = s
                    .fit_mut(track)?
                    .edl
                    .as_mut()
                    .ok_or_else(|| ProjectError::Op("no EDL yet".into()))?;
                edit.apply(edl)?;
            }
            Op::AddMarker { at_secs, note } => {
                if !at_secs.is_finite() || *at_secs < 0.0 {
                    return Err(ProjectError::Op(format!("bad marker time {at_secs}")));
                }
                let id = s.markers.iter().map(|m| m.id).max().unwrap_or(0) + 1;
                s.markers.push_back(Marker {
                    id,
                    at_secs: *at_secs,
                    note: note.clone(),
                });
            }
            Op::RemoveMarker { id } => {
                let i = s
                    .markers
                    .iter()
                    .position(|m| m.id == *id)
                    .ok_or_else(|| ProjectError::Op(format!("no marker {id}")))?;
                s.markers.remove(i);
            }
            Op::Batch { ops } => {
                for op in ops {
                    s = op.apply(&s)?;
                }
            }
            Op::AddSource { source } => {
                if s.source(source.id).is_some() {
                    return Err(ProjectError::Op(format!(
                        "source id {} is taken",
                        source.id
                    )));
                }
                s.sources.push_back(source.clone());
                if s.base.is_none() {
                    s.base = Some(source.id);
                }
            }
            Op::SetStreamBitrate {
                track,
                bitrate_kbps,
            } => {
                let (sid, idx) = split_track_id(track)
                    .ok_or_else(|| ProjectError::Op(format!("bad track id {track}")))?;
                let idx: u32 = idx
                    .parse()
                    .map_err(|_| ProjectError::Op(format!("bad track id {track}")))?;
                let src = s
                    .sources
                    .iter_mut()
                    .find(|x| x.id == sid)
                    .ok_or_else(|| ProjectError::Op(format!("no source {sid}")))?;
                let p = src
                    .streams
                    .iter_mut()
                    .flatten()
                    .find(|p| p.index == idx)
                    .ok_or_else(|| ProjectError::Op(format!("no pool track {track}")))?;
                p.bitrate_kbps = Some(*bitrate_kbps);
            }
            Op::RelinkSource { id, path } => {
                let src = s
                    .sources
                    .iter_mut()
                    .find(|x| x.id == *id)
                    .ok_or_else(|| ProjectError::Op(format!("no source {id}")))?;
                src.path = path.clone();
            }
            Op::RemoveSource { id } => remove_source(&mut s, *id)?,
            Op::SetBase { id } => {
                s.source(*id)
                    .ok_or_else(|| ProjectError::Op(format!("no source {id}")))?;
                s.base = Some(*id);
            }
            Op::MigrateLegacy {
                sources,
                renames,
                add,
            } => migrate_legacy(&mut s, sources, renames, add)?,
            Op::IncludeTrack {
                entry,
                at,
                reference,
            } => {
                if s.layout_index(&entry.track).is_some() {
                    return Err(ProjectError::Op(format!(
                        "track {} is already in the layout",
                        entry.track
                    )));
                }
                s.check_pool(entry)?;
                s.ensure_work(entry, reference.as_ref())?;
                let i = at.unwrap_or(s.layout.len()).min(s.layout.len());
                s.layout.insert(i, entry.clone());
                s.clear_suggestions(&entry.track, &[suggest::ROLE]);
            }
            Op::ExcludeTrack { track } => {
                let i = s.layout_index(track).ok_or_else(|| {
                    ProjectError::Op(format!("track {track} is not in the layout"))
                })?;
                s.layout.remove(i);
                s.clear_suggestions(track, &[suggest::ROLE]);
                // Derived tracks go with their source track.
                s.layout.retain(
                    |t| !matches!(&t.treatment, Treatment::Derived { from, .. } if from == track),
                );
            }
            Op::MoveTrack { track, to } => {
                let i = s.layout_index(track).ok_or_else(|| {
                    ProjectError::Op(format!("track {track} is not in the layout"))
                })?;
                let t = s.layout.remove(i);
                let to = (*to).min(s.layout.len());
                s.layout.insert(to, t);
            }
            Op::SetLayout { layout } => {
                let mut seen = std::collections::BTreeSet::new();
                for t in layout {
                    if !seen.insert(t.track.clone()) {
                        return Err(ProjectError::Op(format!(
                            "track {} twice in the layout",
                            t.track
                        )));
                    }
                    s.check_pool(t)?;
                    s.ensure_work(t, None)?;
                }
                s.layout = layout.iter().cloned().collect();
            }
            Op::SetTrackProps { track, props } => {
                let i = s.layout_index(track).ok_or_else(|| {
                    ProjectError::Op(format!("track {track} is not in the layout"))
                })?;
                let mut t = s.layout[i].clone();
                props.apply(&mut t);
                s.layout.set(i, t);
                s.clear_suggestions(track, &props.suggestion_fields());
            }
            Op::SetTreatment { track, treatment } => {
                let i = s.layout_index(track).ok_or_else(|| {
                    ProjectError::Op(format!("track {track} is not in the layout"))
                })?;
                let mut t = s.layout[i].clone();
                t.treatment = treatment.clone();
                s.ensure_work(&t, None)?;
                s.layout.set(i, t);
                s.clear_suggestions(track, &[suggest::ROLE]);
            }
            Op::SetReference { track, reference } => {
                if track == reference {
                    return Err(ProjectError::Op(format!(
                        "track {track} cannot be its own reference"
                    )));
                }
                s.pool_stream(reference)
                    .ok_or_else(|| ProjectError::Op(format!("no pool track {reference}")))?;
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("track {track} is not fitted")))?;
                let points = std::mem::take(&mut f.sync_points);
                let edits: Vec<_> = f
                    .sync_edits
                    .iter()
                    .filter(|e| e.kind == "point")
                    .cloned()
                    .collect();
                *f = Fit::new(reference.clone());
                // Sync points pin base time to file time, whatever the
                // reference.
                f.sync_points = points;
                f.sync_edits = edits;
                s.clear_suggestions(track, &[suggest::REFERENCE]);
            }
            Op::SetChapters { chapters } => {
                if let ChapterChoice::Source { source } = chapters {
                    s.source(*source)
                        .ok_or_else(|| ProjectError::Op(format!("no source {source}")))?;
                }
                s.chapters = chapters.clone();
            }
            Op::SetMuxExtras { extras } => {
                s.mux_extras = extras.clone();
            }
            Op::SetSubSync { track, method } => {
                // Hand edits stay: they are the user's work.
                let edits = s
                    .sub_syncs
                    .get(track)
                    .map(|x| x.edits.clone())
                    .unwrap_or_default();
                s.sub_syncs.insert(
                    track.clone(),
                    SubSync {
                        edits,
                        ..SubSync::new(method.clone())
                    }
                    .into(),
                );
            }
            Op::SubEdit { track, edit } => {
                if s.output_track(track)
                    .is_some_and(|t| t.treatment == Treatment::PassThrough)
                {
                    return Err(ProjectError::Op(format!(
                        "{track} is kept as is: make it a synced track before editing its timing"
                    )));
                }
                if !(edit.scale > 0.0 && edit.scale.is_finite() && edit.offset.is_finite()) {
                    return Err(ProjectError::Op(format!(
                        "subtitle edit with scale {} / offset {}",
                        edit.scale, edit.offset
                    )));
                }
                std::sync::Arc::make_mut(
                    s.sub_syncs
                        .entry(track.clone())
                        .or_insert_with(|| SubSync::new(SubSyncMethod::Auto).into()),
                )
                .edits
                .push(edit.clone());
            }
            Op::ClearSubEdits { track } => {
                if let Some(x) = s.sub_syncs.get_mut(track) {
                    std::sync::Arc::make_mut(x).edits.clear();
                }
            }
            Op::SetCueText { track, cue, text } => {
                let mut m = s.sub_texts.get(track).cloned().unwrap_or_default();
                match text {
                    Some(t) => {
                        if t.text.trim().is_empty() {
                            return Err(ProjectError::Op(format!(
                                "cue {cue} of {track}: an empty text"
                            )));
                        }
                        m.insert(*cue, t.clone());
                    }
                    None => {
                        if m.remove(cue).is_none() {
                            return Err(ProjectError::Op(format!(
                                "cue {cue} of {track} has its original text"
                            )));
                        }
                    }
                }
                if m.is_empty() {
                    s.sub_texts.remove(track);
                } else {
                    s.sub_texts.insert(track.clone(), m);
                }
            }
            Op::DeleteCues { track, cues } => {
                if cues.is_empty() {
                    return Err(ProjectError::Op(format!("{track}: no cue to delete")));
                }
                let mut m = s.sub_deleted.get(track).cloned().unwrap_or_default();
                for (n, k) in cues {
                    if m.insert(*n, k.clone()).is_some() {
                        return Err(ProjectError::Op(format!(
                            "cue {n} of {track} is already deleted"
                        )));
                    }
                }
                s.sub_deleted.insert(track.clone(), m);
            }
            Op::RestoreCues { track, cues } => {
                let mut m = s.sub_deleted.get(track).cloned().unwrap_or_default();
                if cues.is_empty() {
                    return Err(ProjectError::Op(format!("{track}: no cue to restore")));
                }
                for n in cues {
                    if m.remove(n).is_none() {
                        return Err(ProjectError::Op(format!(
                            "cue {n} of {track} is not deleted"
                        )));
                    }
                }
                if m.is_empty() {
                    s.sub_deleted.remove(track);
                } else {
                    s.sub_deleted.insert(track.clone(), m);
                }
            }
            Op::SetSubAds { track, scan } => {
                let mut e = s.sub_ads.get(track).cloned().unwrap_or_default();
                let e_mut = std::sync::Arc::make_mut(&mut e);
                e_mut
                    .decisions
                    .retain(|k, _| scan.findings.iter().any(|f| &f.key == k));
                e_mut.scan = scan.clone();
                s.sub_ads.insert(track.clone(), e);
            }
            Op::DecideSubAd {
                track,
                key,
                action,
                by,
                not_ad,
            } => {
                let e = s
                    .sub_ads
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no subtitle ad scan of {track}")))?;
                let f = e
                    .scan
                    .findings
                    .iter()
                    .find(|f| &f.key == key)
                    .ok_or_else(|| ProjectError::Op(format!("no subtitle ad finding {key}")))?;
                match action {
                    Some(a) if f.options.contains(a) => {
                        e.decisions.insert(
                            key.clone(),
                            SubAdDecision {
                                action: a.clone(),
                                by: by.clone(),
                                not_ad: *not_ad && a == "keep",
                            },
                        );
                    }
                    Some(a) => {
                        return Err(ProjectError::Op(format!(
                            "subtitle ad action '{a}': use {}",
                            f.options.join(", ")
                        )));
                    }
                    None => {
                        e.decisions.remove(key);
                    }
                }
            }
            Op::SetAds { ads, review, track } => set_ads(&mut s, ads, review, track)?,
            Op::LabelAd {
                id,
                category,
                action,
                by,
                reason,
                track,
            } => {
                let f = s.fit_mut(track)?;
                let ads = f
                    .ads
                    .as_mut()
                    .ok_or_else(|| ProjectError::Op("no ad detection yet".into()))?;
                let c = ads
                    .candidates
                    .iter_mut()
                    .find(|c| c.id == *id)
                    .ok_or_else(|| ProjectError::Op(format!("no ad candidate {id}")))?;
                if !matches!(action.as_str(), "cut" | "mute" | "keep") {
                    return Err(ProjectError::Op(format!(
                        "ad action '{action}': use cut, mute or keep"
                    )));
                }
                c.category = category.clone();
                c.action = action.clone();
                c.by = by.clone();
                c.review = false;
                if let Some(r) = reason {
                    c.reason = r.clone();
                }
            }
            Op::SetDecision { track, key, state } if key.starts_with("subs:") => {
                let e = s
                    .sub_syncs
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no synced subtitle track {track}")))?;
                match state {
                    Some(st) if DECISION_STATES.contains(&st.as_str()) => {
                        e.decisions.insert(key.clone(), st.clone());
                    }
                    Some(st) => {
                        return Err(ProjectError::Op(format!(
                            "decision state '{st}': use confirmed or rejected"
                        )));
                    }
                    None => {
                        e.decisions.remove(key);
                    }
                }
            }
            Op::SetDecision { track, key, state } => {
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no fitted track {track}")))?;
                match state {
                    Some(st) if DECISION_STATES.contains(&st.as_str()) => {
                        f.decisions.insert(key.clone(), st.clone());
                    }
                    Some(st) => {
                        return Err(ProjectError::Op(format!(
                            "decision state '{st}': use confirmed or rejected"
                        )));
                    }
                    None => {
                        f.decisions.remove(key);
                    }
                }
            }
            Op::SetSync {
                track,
                points,
                edits,
            } => {
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no fitted track {track}")))?;
                f.sync_points = points.clone();
                f.sync_edits = edits.clone();
            }
            Op::SetSyncSteps {
                track,
                predicted,
                items,
            } => {
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no fitted track {track}")))?;
                if let Some(p) = predicted {
                    let a = f
                        .analysis
                        .as_mut()
                        .ok_or_else(|| ProjectError::Op(format!("{track} is not analysed")))?;
                    a.predicted = Some(p.clone());
                }
                f.review
                    .retain(|r| r.kind != edl::ReviewKind::SyncStep || r.resolved.is_some());
                for it in items {
                    if f.review.iter().any(|r| r.id == it.id) {
                        return Err(ProjectError::Op(format!(
                            "review item {} exists already",
                            it.id
                        )));
                    }
                    f.review.push_back(it.clone());
                }
            }
            Op::SetReviewReason {
                track,
                item,
                reason,
            } => {
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no fitted track {track}")))?;
                let idx = f
                    .review
                    .iter()
                    .position(|r| r.id == *item)
                    .ok_or_else(|| ProjectError::Op(format!("no review item {item}")))?;
                let mut r = f.review[idx].clone();
                r.reason = reason.clone();
                f.review.set(idx, r);
            }
            Op::SetQcKeep {
                track,
                keep,
                remove,
            } => {
                let f = s
                    .fits
                    .get_mut(track)
                    .map(std::sync::Arc::make_mut)
                    .ok_or_else(|| ProjectError::Op(format!("no fitted track {track}")))?;
                let same = |k: &crate::layout::QcKeep| {
                    k.check == keep.check && k.start == keep.start && k.end == keep.end
                };
                let had = f.qc_keeps.iter().any(same);
                f.qc_keeps.retain(|k| !same(k));
                if *remove {
                    if !had {
                        return Err(ProjectError::Op(format!(
                            "no QC keep of {} at {}–{}",
                            keep.check, keep.start, keep.end
                        )));
                    }
                } else {
                    f.qc_keeps.push(keep.clone());
                }
            }
            Op::SetApart { item, apart } => {
                if *apart {
                    s.apart.insert(item.clone());
                } else {
                    s.apart.remove(item);
                }
            }
            Op::SetSuggestions { suggestions } => {
                for x in suggestions {
                    if !suggest::FIELDS.contains(&x.field.as_str()) {
                        return Err(ProjectError::Op(format!(
                            "unknown suggestion field '{}'",
                            x.field
                        )));
                    }
                    s.suggestions
                        .entry(x.track.clone())
                        .or_default()
                        .insert(x.field.clone(), x.reason.clone());
                }
            }
            Op::ConfirmSuggestions { tracks, fields } => {
                confirm_suggestions(&mut s, tracks.as_deref(), fields.as_deref());
            }
            Op::AcceptSubSync { track, result } => {
                let e = std::sync::Arc::make_mut(
                    s.sub_syncs
                        .entry(track.clone())
                        .or_insert_with(|| SubSync::new(SubSyncMethod::Auto).into()),
                );
                e.result = Some(result.clone());
                e.decisions.clear();
            }
        }
        Ok(s)
    }
}

/// `Op::RemoveSource`: drops the source with its tracks, fits, subtitle
/// syncs and suggestions, and moves the base and chapters off it.
fn remove_source(s: &mut ProjectState, id: u32) -> Result<(), ProjectError> {
    let i = s
        .sources
        .iter()
        .position(|x| x.id == id)
        .ok_or_else(|| ProjectError::Op(format!("no source {id}")))?;
    s.sources.remove(i);
    let of = |t: &str| split_track_id(t).is_some_and(|(sid, _)| sid == id);
    s.layout.retain(|t| {
        !of(&t.track) && !matches!(&t.treatment, Treatment::Derived { from, .. } if of(from))
    });
    s.suggestions = s
        .suggestions
        .iter()
        .filter(|(k, _)| !of(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    s.fits = s
        .fits
        .iter()
        .filter(|(k, f)| !of(k) && !of(&f.reference))
        .map(|(k, f)| (k.clone(), f.clone()))
        .collect();
    s.sub_syncs = s
        .sub_syncs
        .iter()
        .filter(|(k, _)| !of(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let dangling: Vec<TrackId> = s
        .layout
        .iter()
        .filter(|t| t.treatment == Treatment::Fit && !s.fits.contains_key(&t.track))
        .map(|t| t.track.clone())
        .collect();
    for t in dangling {
        // The fit's reference was in the removed source: start over
        // against the default reference.
        if let Some(r) = s.default_reference(None) {
            s.fits.insert(t, Fit::new(r).into());
        }
    }
    s.layout
        .retain(|t| t.treatment != Treatment::Fit || s.fits.contains_key(&t.track));
    if s.base == Some(id) {
        s.base = s.sources.front().map(|x| x.id);
    }
    if s.chapters == (ChapterChoice::Source { source: id }) {
        s.chapters = ChapterChoice::Base;
    }
    Ok(())
}

/// `Op::MigrateLegacy`: stores the probed sources, renames legacy track ids
/// and adds the base tracks.
fn migrate_legacy(
    s: &mut ProjectState,
    sources: &[SourceEntry],
    renames: &[(TrackId, TrackId)],
    add: &[OutputTrack],
) -> Result<(), ProjectError> {
    for src in sources {
        match s.sources.iter().position(|x| x.id == src.id) {
            Some(i) => {
                s.sources.set(i, src.clone());
            }
            None => s.sources.push_back(src.clone()),
        }
    }
    let rn = |t: &str| {
        renames
            .iter()
            .find(|(a, _)| a == t)
            .map_or_else(|| t.to_string(), |(_, b)| b.clone())
    };
    let fits: Vec<(TrackId, std::sync::Arc<Fit>)> = s
        .fits
        .iter()
        .map(|(k, f)| {
            let mut f = f.clone();
            std::sync::Arc::make_mut(&mut f).reference = rn(&f.reference);
            (rn(k), f)
        })
        .collect();
    s.fits = fits.into_iter().collect();
    let subs: Vec<(TrackId, std::sync::Arc<SubSync>)> = s
        .sub_syncs
        .iter()
        .map(|(k, v)| (rn(k), v.clone()))
        .collect();
    s.sub_syncs = subs.into_iter().collect();
    for t in s.layout.iter_mut() {
        t.track = rn(&t.track);
    }
    for t in add {
        if s.layout_index(&t.track).is_none() {
            s.ensure_work(t, None)?;
            s.layout.push_back(t.clone());
        }
    }
    s.legacy_pending = false;
    Ok(())
}

/// `Op::SetAds`: replaces a fit's ad detection and its ad review items,
/// re-applying each item's option in effect to the EDL.
fn set_ads(
    s: &mut ProjectState,
    ads: &AdsState,
    review: &[ReviewItem],
    track: &Option<TrackId>,
) -> Result<(), ProjectError> {
    let f = s.fit_mut(track)?;
    let edl = f
        .edl
        .as_mut()
        .ok_or_else(|| ProjectError::Op("no EDL yet".into()))?;
    // Drop the previous ad items, restoring `keep` where another option
    // is in effect.
    for r in f.review.iter().filter(|r| r.kind == edl::ReviewKind::Ad) {
        let eff = r.resolved.as_deref().unwrap_or(&r.default_option);
        if eff != "keep" && r.option("keep").is_some() {
            let mut forced = r.clone();
            forced.resolved = Some(eff.to_string());
            edl::ops::resolve_review(edl, &forced, "keep")?;
        }
    }
    f.review.retain(|r| r.kind != edl::ReviewKind::Ad);
    let first = f.review.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    let mut ids = std::collections::BTreeMap::new();
    for (next, r) in (first..).zip(review) {
        // The option in effect: the resolution, else the default.
        let eff = r.resolved.as_deref().unwrap_or(&r.default_option);
        if eff != "keep" {
            let mut forced = r.clone();
            forced.resolved = Some("keep".into());
            edl::ops::resolve_review(edl, &forced, eff)?;
        }
        ids.insert(r.id, next);
        let mut r = r.clone();
        r.id = next;
        f.review.push_back(r);
    }
    let mut ads = ads.clone();
    for c in &mut ads.candidates {
        c.review_item = c.review_item.and_then(|i| ids.get(&i).copied());
    }
    f.ads = Some(ads);
    f.suggested = f.edl.clone();
    Ok(())
}

/// `Op::ConfirmSuggestions`: clears the suggestion marks of `tracks` (all
/// when None), for `fields` (all when None).
fn confirm_suggestions(
    s: &mut ProjectState,
    tracks: Option<&[TrackId]>,
    fields: Option<&[String]>,
) {
    let all: Vec<TrackId> = match tracks {
        Some(t) => t.to_vec(),
        None => {
            let mut v: Vec<TrackId> = s.suggestions.keys().cloned().collect();
            v.extend(
                s.layout
                    .iter()
                    .filter(|t| t.lang_suggested)
                    .map(|t| t.track.clone()),
            );
            v
        }
    };
    let lang = fields.is_none_or(|f| f.iter().any(|x| x == suggest::LANG));
    for t in &all {
        match fields {
            None => {
                s.suggestions.remove(t);
            }
            Some(f) => {
                let f: Vec<&str> = f.iter().map(String::as_str).collect();
                s.clear_suggestions(t, &f);
            }
        }
        if !lang {
            continue;
        }
        if let Some(i) = s.layout_index(t)
            && s.layout[i].lang_suggested
            && let Some(e) = s.layout.get_mut(i)
        {
            e.lang_suggested = false;
        }
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project made before the sync tolerance reads 20 ms and writes
    /// nothing for it; a stored one is used as it is.
    #[test]
    fn sync_tolerance_of_old_and_new_projects() {
        let old: Settings = serde_json::from_str(
            r#"{"video_tools":null,"tools_dir":null,"bridges":null,"threads":null,"encoder":null}"#,
        )
        .unwrap();
        assert_eq!(old.sync_tolerance(), 20.0);
        assert!(
            !serde_json::to_string(&old)
                .unwrap()
                .contains("sync_tolerance")
        );
        let new = Settings {
            sync_tolerance_ms: Some(40.0),
            ..Default::default()
        };
        assert_eq!(new.sync_tolerance(), 40.0);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(back.sync_tolerance(), 40.0);
    }
}
