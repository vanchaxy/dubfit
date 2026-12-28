//! The timeline editor on the [`Api`]: the timeline of every fitted and
//! kept track with its regions, peaks and spectrogram columns of any lane,
//! edits by time with their cost first, and decision confirm / reject /
//! next.
//!
//! The lanes' PCM (48 kHz previews, cached on disk by the prober) and
//! their peak pyramids are prepared in the background on the first
//! `editor_timeline` and kept in memory (`EditorCache`); `editor_peaks`
//! and `editor_spectrogram` only read that cache, so drawing never waits
//! on a decode.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use edl::{Edl, EdlItem, Mode};
use patch::{FilePcm, PcmSource};
use pcm::{PeakPyramid, Purpose};
use project::{Actor, Op, StreamKind, Treatment};
use render::RenderSettings;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Api, ApiError, ApiResult, Caller, lock};
use crate::editor::{self as ed, EditReq, FitInput, Region};
use crate::pipeline::{Session, take_pcm};
use crate::roles::track_name;
use crate::types::EpReq;

/// The audio behind one lane.
#[derive(Clone)]
pub enum LaneAudio {
    /// A decoded track; lane second `t` plays stream second `t + shift`.
    Pcm {
        pcm: Arc<FilePcm>,
        peaks: Arc<PeakPyramid>,
        shift: f64,
    },
    /// A fit's result: the edit list over its dub and reference.
    Result {
        fit: String,
        dub: Arc<FilePcm>,
        dub_peaks: Arc<PeakPyramid>,
        reference: Arc<FilePcm>,
        ref_peaks: Arc<PeakPyramid>,
    },
}

/// What the render planner needs for a fit's cost.
#[derive(Clone)]
struct FitMeta {
    dub_units: i64,
    settings: RenderSettings,
}

/// The editor's in-memory cache (one project at a time).
#[derive(Default)]
pub(crate) struct EditorCache {
    project: Option<PathBuf>,
    lanes: HashMap<String, LaneAudio>,
    /// Lane id → `preparing`, `ready` or `failed: …`.
    status: HashMap<String, String>,
    /// What each prepared fit was loaded with (`prepared_key`): its
    /// reference, its edit list's mode and rate.
    fit_ref: HashMap<String, String>,
    meta: HashMap<String, FitMeta>,
    /// Current edit lists (refreshed by every `editor_timeline`).
    edls: HashMap<String, Arc<Edl>>,
    /// Subtitle cues per track with their text (source container time);
    /// mapped on every `editor_timeline`, so a fit edit moves the
    /// subtitles that follow it.
    cues: HashMap<String, Vec<subs::TextCue>>,
    preparing: bool,
    /// An option preview: the fit and its temporary edit list, played and
    /// drawn as lane `pre:<fit>`; never written to the project.
    preview: Option<(String, Arc<Edl>)>,
    /// Strong anchors per MatchMap key, as `[dub s, ref s]`.
    anchors: HashMap<String, Arc<Vec<[f64; 2]>>>,
}

/// `app_review_preview`: preview option `option` of review item `item`
/// (none = end the preview).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReviewPreviewReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    pub item: u32,
    #[serde(default)]
    pub option: Option<String>,
}

/// Lanes the player can play (the desktop app's mixer).
#[derive(Clone)]
pub struct PlayLane {
    pub id: String,
    pub audio: LaneAudio,
    /// The current edit list of a Result lane.
    pub edl: Option<Arc<Edl>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LaneInfo {
    /// `ref:<track>`, `src:<fit>`, `res:<fit>`, `enc:<fit>`,
    /// `keep:<track>`, `subs:<track>`, `qc`.
    pub id: String,
    /// Lanes of one fit share its group (the fit's track id).
    pub group: String,
    pub kind: String,
    pub name: String,
    pub sub: Option<String>,
    pub role: String,
    pub caption: String,
    /// `ready`, `preparing`, `none` (no audio) or `failed`.
    pub audio: String,
    pub collapsed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<Value>,
    /// A subtitle lane: the fitted audio it follows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
    /// A Result lane: how many subtitle tracks follow it.
    #[serde(skip_serializing_if = "is_zero")]
    pub followers: usize,
    /// A subtitle lane: its sync method, hand edits and flagged cues.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subs: Option<Value>,
    /// An audio lane: its track's rate, codec frame and codec.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub grid: Option<AudioGrid>,
}

/// The audio grid of a lane: the track's sample rate, its codec frame in
/// samples and seconds (the edit grid of a fit: edits snap to it), and the
/// codec (ffprobe name). A fit's lanes carry its edit list's grid (a sample
/// in a speed or whole-track re-encoded fit); a base or kept lane its
/// probed codec's frame (1 sample when the codec has no fixed frame).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioGrid {
    pub rate: u32,
    pub frame_samples: u32,
    pub frame_secs: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
}

/// Samples per access unit of a codec (ffprobe name); 1 without a fixed one.
pub fn codec_frame_samples(codec: &str) -> u32 {
    match codec.to_ascii_lowercase().as_str() {
        "aac" => 1024,
        "ac3" | "eac3" => 1536,
        "dts" => 512,
        "opus" => 960,
        "mp3" | "mp2" => 1152,
        "vorbis" => 1024,
        _ => 1,
    }
}

impl AudioGrid {
    fn new(rate: u32, frame_samples: u32, codec: Option<String>) -> Self {
        let frame_samples = frame_samples.max(1);
        Self {
            rate,
            frame_samples,
            frame_secs: frame_samples as f64 / rate.max(1) as f64,
            codec,
        }
    }

    /// A fit's grid: its edit list's frame in same-fps mode, else a sample.
    pub fn of_edl(edl: &Edl, codec: Option<String>) -> Self {
        let n = if edl.mode == Mode::SameFps {
            edl.frame_samples
        } else {
            1
        };
        Self::new(edl.rate, n, codec)
    }

    /// A probed track's grid (base and kept lanes).
    pub fn of_track(st: &project::ProjectState, track: &str) -> Option<Self> {
        let (_, p) = st.pool_stream(track)?;
        let p = p?;
        let rate = p.sample_rate?;
        Some(Self::new(
            rate,
            codec_frame_samples(&p.codec),
            Some(p.codec.clone()),
        ))
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct FitBudget {
    pub track: String,
    pub name: String,
    /// `None` until the planner's inputs are ready.
    pub reencoded_secs: Option<f64>,
    pub percent: Option<f64>,
    pub whole_track: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditorTimeline {
    pub head: i64,
    pub duration_secs: f64,
    /// Edit grid of the default fit (snapping), seconds.
    pub frame_secs: f64,
    pub video: Option<Value>,
    pub lanes: Vec<LaneInfo>,
    pub regions: Vec<Region>,
    pub open: u32,
    pub states: BTreeMap<String, usize>,
    pub budgets: Vec<FitBudget>,
    pub markers: Vec<project::Marker>,
    /// The output's chapters as they will be muxed.
    #[serde(default)]
    pub chapters: Vec<mux::chapters::Chapter>,
    /// Some lanes are still being prepared (poll again).
    pub preparing: bool,
    /// Per fit: its Dub items on the output, Source-lane and file axes.
    pub maps: BTreeMap<String, Vec<ed::MapPiece>>,
    /// Per fit: the strong sync anchors as `[source lane s, output s]`
    /// (the "match anchors" layer).
    pub anchors: BTreeMap<String, Vec<[f64; 2]>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct EditorReq {
    #[serde(default)]
    pub ep: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct PeaksReq {
    /// Lane ids from `editor_timeline`.
    pub lanes: Vec<String>,
    /// Output seconds.
    pub start: f64,
    pub end: f64,
    /// Columns (pixels), 1–8192.
    pub columns: usize,
    /// Vertical zoom of the view, 1–32 (default 1): applied before the
    /// 8-bit quantisation; a view setting, the audio is unchanged.
    #[serde(default)]
    pub gain: Option<f32>,
    /// `lin` (default) or `db`: the level on a −60…0 dBFS scale.
    #[serde(default)]
    pub scale: Option<ed::PeakScale>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SpectroReq {
    pub lane: String,
    pub start: f64,
    pub end: f64,
    /// Columns, 1–4096.
    pub columns: usize,
    /// Frequency bands, 8–256 (default 64).
    #[serde(default)]
    pub bins: Option<usize>,
}

/// A dub lane's spectrogram paired with its base's on one grid.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SpectroPairReq {
    /// A dub's lane: `res:<fit>`, `src:<fit>` or `pre:<fit>`.
    pub lane: String,
    pub start: f64,
    pub end: f64,
    /// Columns, 1–4096.
    pub columns: usize,
    /// Frequency bands, 8–256 (default 64).
    #[serde(default, alias = "rows")]
    pub bins: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct DecisionReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track.
    pub track: String,
    /// Decision key from `editor_timeline` / `decisions_list`.
    pub key: String,
    /// `confirmed`, `rejected`, `suggested` (clears an explicit state) or
    /// `automatic` (back to what the analysis made there: its edit list
    /// over the decision's range, or a review item's default option).
    pub state: String,
    /// The same state for these edit-list decisions of other fits too, in
    /// one history node. Review items take `review_accept` with `more`;
    /// subtitle decisions are set one at a time.
    #[serde(default)]
    pub more: Option<Vec<DecisionRef>>,
}

/// A decision of a fit.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DecisionRef {
    pub track: String,
    pub key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct DecisionNextReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// From this output second.
    #[serde(default)]
    pub after: f64,
    /// The previous one instead.
    #[serde(default)]
    pub back: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct DecisionsConfirmReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Only this fitted track (default: all).
    #[serde(default)]
    pub track: Option<String>,
    /// Also resolve the decisions that need a choice with their
    /// recommended option (default: true).
    #[serde(default)]
    pub include_needs: Option<bool>,
}

fn status_word(c: &EditorCache, id: &str) -> String {
    match c.status.get(id).map(String::as_str) {
        Some(s) if s.starts_with("failed") => "failed".into(),
        Some(s) => s.to_string(),
        None => "preparing".into(),
    }
}

/// The (cached) peak pyramid of a decoded file.
fn pyramid_of(s: &Session, f: &pcm::PcmFile) -> anyhow::Result<Arc<PeakPyramid>> {
    let stem = f
        .path()
        .file_stem()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (p, _) =
        s.cache
            .get_or_produce::<_, pcm::PcmError>("peaks", &format!("{stem}.peaks"), |tmp| {
                PeakPyramid::build(f).write(tmp)
            })?;
    Ok(Arc::new(PeakPyramid::read(&p)?))
}

/// What a fit's prepared lanes depend on besides the fit itself: the
/// reference, the edit list's mode (a retimed fit plays the decoded dub,
/// the others the dub modelled on whole frames) and its rate. A
/// re-analysis that changes any of them prepares the fit's lanes again,
/// so the player never keeps the result audio of the old mode.
fn prepared_key(reference: &str, edl: &Edl) -> String {
    let mode = match edl.mode {
        Mode::SameFps => "same-fps",
        Mode::Retime { .. } => "retime",
        Mode::Variable => "variable",
    };
    format!("{reference}|{mode}|{}", edl.rate)
}

/// Loads every lane's audio not in the cache yet (a background thread).
fn prepare(path: PathBuf, cache: Arc<Mutex<EditorCache>>) {
    let run = || -> anyhow::Result<()> {
        let s0 = Session::open(&path)?;
        let st = s0.project.state().clone();
        drop(s0);
        // One mapping and one peak pyramid per reference file, shared by
        // every fit matched against it (else eight fits on two base tracks
        // load eight copies).
        let mut refs: HashMap<(PathBuf, i64), (Arc<FilePcm>, Arc<PeakPyramid>)> = HashMap::new();
        for fit in st.active_fit_ids() {
            let reference = st.fits[&fit].reference.clone();
            let ids = [
                format!("src:{fit}"),
                format!("res:{fit}"),
                format!("ref:{reference}"),
            ];
            let Some(key) = st.fits[&fit]
                .edl
                .as_ref()
                .map(|e| prepared_key(&reference, e))
            else {
                continue;
            };
            let fresh = {
                let c = lock(&cache);
                c.fit_ref.get(&fit) == Some(&key) && ids.iter().all(|i| c.lanes.contains_key(i))
            };
            if fresh {
                continue;
            }
            let r = (|| -> anyhow::Result<()> {
                let mut s = Session::open(&path)?;
                s.select_fit(Some(&fit))?;
                let edl = s.edl()?.clone();
                let key = prepared_key(&reference, &edl);
                let (mut rt, mut dt) = s.load_tracks()?;
                // Lane audio is read in small windows (player, waveforms,
                // spectrograms): each read releases its pages again, so a
                // long session doesn't keep the decoded audio resident.
                let reference_pcm = take_pcm(&mut rt)?.streaming();
                let dub = if matches!(edl.mode, Mode::Retime { .. }) {
                    take_pcm(&mut dt)?
                } else {
                    s.model_dub_pcm(&edl, &mut dt)?
                }
                .streaming();
                let rkey = (reference_pcm.file.path().to_path_buf(), reference_pcm.lead);
                let (reference_pcm, rp) = match refs.get(&rkey) {
                    Some((p, k)) => (p.clone(), k.clone()),
                    None => {
                        let rp = pyramid_of(&s, &reference_pcm.file)?;
                        let p = Arc::new(reference_pcm);
                        refs.insert(rkey, (p.clone(), rp.clone()));
                        (p, rp)
                    }
                };
                let dp = pyramid_of(&s, &dub.file)?;
                let meta = if edl.mode == Mode::SameFps {
                    s.dub_stream().ok().map(|d| FitMeta {
                        dub_units: d.index.units.len() as i64,
                        settings: s.render_settings(d.index.codec, &s.saved_force_bridges()),
                    })
                } else {
                    None
                };
                let dub = Arc::new(dub);
                let mut c = lock(&cache);
                c.lanes.insert(
                    format!("ref:{reference}"),
                    LaneAudio::Pcm {
                        pcm: reference_pcm.clone(),
                        peaks: rp.clone(),
                        shift: 0.0,
                    },
                );
                c.lanes.insert(
                    format!("src:{fit}"),
                    LaneAudio::Pcm {
                        pcm: dub.clone(),
                        peaks: dp.clone(),
                        shift: ed::first_offset(&edl) / edl.rate as f64,
                    },
                );
                c.lanes.insert(
                    format!("res:{fit}"),
                    LaneAudio::Result {
                        fit: fit.clone(),
                        dub,
                        dub_peaks: dp,
                        reference: reference_pcm,
                        ref_peaks: rp,
                    },
                );
                match meta {
                    Some(m) => c.meta.insert(fit.clone(), m),
                    None => c.meta.remove(&fit),
                };
                c.fit_ref.insert(fit.clone(), key);
                for i in &ids {
                    c.status.insert(i.clone(), "ready".into());
                }
                Ok(())
            })();
            if let Err(e) = r {
                let mut c = lock(&cache);
                for i in &ids {
                    c.status.insert(i.clone(), format!("failed: {e:#}"));
                }
            }
        }
        // Kept audio and references that are not fit references yet.
        let s = Session::open(&path)?;
        let prober = s.prober();
        for t in keep_tracks(&st) {
            let id = format!("keep:{t}");
            if lock(&cache).lanes.contains_key(&id) {
                continue;
            }
            let r = (|| -> anyhow::Result<()> {
                let (src, ps) = st
                    .pool_stream(&t)
                    .ok_or_else(|| anyhow::anyhow!("no track {t}"))?;
                let ps = ps.ok_or_else(|| anyhow::anyhow!("track {t} not probed"))?;
                let source = prober.probe(&src.path)?;
                let pcm = prober.decode(&source, ps.index, Purpose::Preview)?.open()?;
                let peaks = pyramid_of(&s, &pcm)?;
                let mut c = lock(&cache);
                c.lanes.insert(
                    id.clone(),
                    LaneAudio::Pcm {
                        pcm: Arc::new(FilePcm::new(pcm, 0).streaming()),
                        peaks,
                        shift: 0.0,
                    },
                );
                c.status.insert(id.clone(), "ready".into());
                Ok(())
            })();
            if let Err(e) = r {
                lock(&cache).status.insert(id, format!("failed: {e:#}"));
            }
        }
        // Subtitle cues with their text (mapped by `editor_timeline`).
        for t in st.layout.iter().filter(|t| t.kind == StreamKind::Subtitles) {
            if lock(&cache).cues.contains_key(&t.track) {
                continue;
            }
            // Unreadable cues: an empty lane, not a retry forever.
            let raw = s.track_text_cues(&t.track).unwrap_or_default();
            lock(&cache).cues.insert(t.track.clone(), raw);
        }
        Ok(())
    };
    let r = run();
    let mut c = lock(&cache);
    if let Err(e) = r {
        c.status.insert("all".into(), format!("failed: {e:#}"));
    }
    c.preparing = false;
}

/// Audio tracks in the output that are not fits (kept as is).
fn keep_tracks(st: &project::ProjectState) -> Vec<String> {
    let refs: Vec<&String> = st.fits.values().map(|f| &f.reference).collect();
    st.layout
        .iter()
        .filter(|t| {
            t.kind == StreamKind::Audio
                && matches!(t.treatment, Treatment::PassThrough)
                && !refs.contains(&&t.track)
        })
        .map(|t| t.track.clone())
        .collect()
}

/// Min/max columns of a lane for `[start, end)` output seconds.
fn lane_peaks(
    a: &LaneAudio,
    edl: Option<&Edl>,
    start: f64,
    end: f64,
    cols: usize,
) -> Vec<[f32; 2]> {
    let span = (end - start).max(1e-6);
    match a {
        LaneAudio::Pcm { pcm, peaks, shift } => {
            let rate = pcm.file.sample_rate() as f64;
            let s0 = (start + shift) * rate - pcm.lead as f64;
            ed::column_peaks(peaks, &pcm.file, s0, span * rate / cols as f64, cols, 1.0)
        }
        LaneAudio::Result {
            dub,
            dub_peaks,
            reference,
            ref_peaks,
            ..
        } => {
            let Some(edl) = edl else {
                return vec![[0.0; 2]; cols];
            };
            let er = edl.rate as f64;
            let w = span / cols as f64;
            (0..cols)
                .map(|c| {
                    let (t0, t1) = (start + c as f64 * w, start + (c + 1) as f64 * w);
                    let (a, b) = ((t0 * er).floor() as i64, (t1 * er).ceil() as i64);
                    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                    for it in edl.items.iter() {
                        let (x, y) = (it.out_start().max(a), it.out_end().min(b));
                        if y <= x {
                            continue;
                        }
                        let col = match it {
                            EdlItem::Dub { .. } => {
                                let r = dub.file.sample_rate() as f64;
                                let p0 = it.dub_pos(x).unwrap_or(0.0) / er * r - dub.lead as f64;
                                let p1 = it.dub_pos(y).unwrap_or(0.0) / er * r - dub.lead as f64;
                                ed::column_peaks(
                                    dub_peaks,
                                    &dub.file,
                                    p0,
                                    (p1 - p0).max(1.0),
                                    1,
                                    1.0,
                                )
                            }
                            EdlItem::Fill { gain, .. } | EdlItem::Mute { gain, .. } => {
                                let r = reference.file.sample_rate() as f64;
                                let o = it.ref_offset().unwrap_or(0) as f64;
                                let p0 = (x as f64 + o) / er * r - reference.lead as f64;
                                let p1 = (y as f64 + o) / er * r - reference.lead as f64;
                                ed::column_peaks(
                                    ref_peaks,
                                    &reference.file,
                                    p0,
                                    (p1 - p0).max(1.0),
                                    1,
                                    gain.linear(0, 0.5),
                                )
                            }
                            EdlItem::Silence { .. } => vec![[0.0, 0.0]],
                        };
                        lo = lo.min(col[0][0]);
                        hi = hi.max(col[0][1]);
                    }
                    if lo <= hi { [lo, hi] } else { [0.0, 0.0] }
                })
                .collect()
        }
    }
}

/// The file of a lane a window was read from: the lane's own audio, or a
/// Result lane's dub or reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaneFile {
    Own,
    Dub,
    Reference,
}

/// A mono window of `n` samples of a lane around output second `t`, its
/// rate, and the file and decoded frame it started at (`None` for silence).
fn lane_window_from(
    a: &LaneAudio,
    edl: Option<&Edl>,
    t: f64,
    n: usize,
) -> (Vec<f32>, u32, Option<(LaneFile, i64)>) {
    let read = |p: &FilePcm, secs: f64, gain: f32, which: LaneFile| {
        let r = p.file.sample_rate();
        let start = (secs * r as f64).round() as i64 - n as i64 / 2;
        let v = p.read(start, n);
        let m = ed::mono(&v, p.channels());
        (
            m.into_iter().map(|x| x * gain).collect(),
            r,
            Some((which, start - p.lead)),
        )
    };
    match a {
        LaneAudio::Pcm { pcm, shift, .. } => read(pcm, t + shift, 1.0, LaneFile::Own),
        LaneAudio::Result { dub, reference, .. } => match edl.and_then(|e| ed::result_src(e, t)) {
            Some((ed::ResultSrc::Dub { secs, .. }, _)) => read(dub, secs, 1.0, LaneFile::Dub),
            Some((ed::ResultSrc::Ref { secs, gain }, _)) => {
                read(reference, secs, gain, LaneFile::Reference)
            }
            _ => (vec![0.0; n], reference.file.sample_rate(), None),
        },
    }
}

/// After a spectrogram view: the pages of each file it read over the frames
/// `lo..hi`, widened by the read-ahead, leave the working set.
fn release_spans(a: &LaneAudio, spans: &[(LaneFile, i64, i64)]) {
    for &(which, lo, hi) in spans {
        let p = match (a, which) {
            (LaneAudio::Pcm { pcm, .. }, LaneFile::Own) => pcm,
            (LaneAudio::Result { dub, .. }, LaneFile::Dub) => dub,
            (LaneAudio::Result { reference, .. }, LaneFile::Reference) => reference,
            _ => continue,
        };
        release_file(p, lo, hi);
    }
}

/// Releases the decoded frames `lo..hi` of one file, widened by the
/// read-ahead.
fn release_file(p: &FilePcm, lo: i64, hi: i64) {
    /// The read-ahead around small reads of a mapped file.
    const READ_AHEAD: u64 = 1 << 20;
    let lo = lo.max(0) as u64;
    let hi = hi.max(0) as u64;
    if hi > lo {
        p.file.release_span(lo, hi - lo, READ_AHEAD);
    }
}

/// The planner's regions of a fit: re-encoded pieces (lane `enc:`) and
/// joins (on the Result lane); returns them with the number of pieces.
fn plan_regions(f: &str, edl: &Edl, plan: Option<&render::Plan>) -> (Vec<Region>, usize) {
    let mut fr = Vec::new();
    let rate = edl.rate as f64;
    let fsecs = edl.frame_samples as f64 / rate;
    let mut pieces = 0;
    if let Some(p) = plan {
        for u in &p.units {
            if let render::Unit::Patch { out, reasons } = u {
                pieces += 1;
                let why = reasons
                    .iter()
                    .map(|w| match w.as_str() {
                        "fill" => "fill from original",
                        "mute" => "original bed",
                        "speed" => "speed change",
                        "bridge" | "forced-bridge" => "smoothed join",
                        "silence-edge" => "silence edge",
                        "off-grid" => "edit off the frame grid",
                        _ => "edit",
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let (a, b) = (out.start as f64 * fsecs, out.end as f64 * fsecs);
                fr.push(Region {
                    id: format!("{f}:enc:{}", out.start),
                    lane: format!("enc:{f}"),
                    kind: "reencoded".into(),
                    start: a,
                    end: b,
                    label: format!("re-encoded {} · {why}", ed::secs_words(b - a)),
                    state: None,
                    key: None,
                    fit: Some(f.to_string()),
                    review: None,
                    badge: None,
                    editable: false,
                    detail: json!({ "reasons": reasons }),
                });
            }
        }
        for j in &p.joins {
            let t = j.out_frame as f64 * fsecs;
            fr.push(Region {
                id: format!("{f}:join:{}", j.out_frame),
                lane: format!("res:{f}"),
                kind: "join".into(),
                start: t,
                end: t,
                label: if j.kind.contains("patch") {
                    "join · re-encoded side".into()
                } else {
                    "join · copied on both sides".into()
                },
                state: None,
                key: None,
                fit: Some(f.to_string()),
                review: None,
                badge: None,
                editable: false,
                detail: json!({ "kind": j.kind }),
            });
        }
    }
    (fr, pieces)
}

fn budget_of(edl: &Edl, meta: Option<&FitMeta>) -> (Option<render::Plan>, bool) {
    if edl.mode != Mode::SameFps {
        return (None, true);
    }
    let Some(m) = meta else {
        return (None, false);
    };
    (render::plan(edl, m.dub_units, &m.settings, 0.0).ok(), false)
}

impl Api {
    fn editor_cache(&self) -> ApiResult<Arc<Mutex<EditorCache>>> {
        let path = self.path()?;
        let c = self.inner.editor.clone();
        {
            let mut g = lock(&c);
            if g.project.as_ref() != Some(&path) {
                *g = EditorCache {
                    project: Some(path),
                    ..Default::default()
                };
            }
        }
        Ok(c)
    }

    fn start_prepare(&self, cache: &Arc<Mutex<EditorCache>>) -> ApiResult<()> {
        let path = self.path()?;
        let mut g = lock(cache);
        if g.preparing {
            return Ok(());
        }
        g.preparing = true;
        drop(g);
        let c = cache.clone();
        std::thread::Builder::new()
            .name("editor-prepare".into())
            .spawn(move || prepare(path, c))
            .map_err(|e| ApiError::Failed(e.to_string()))?;
        Ok(())
    }

    /// Every lane (named as in Track roles), every region with its
    /// decision state, the budgets, markers and the base video's timing.
    /// Starts preparing the lanes' audio in the background.
    pub fn editor_timeline(&self, r: &EditorReq) -> ApiResult<EditorTimeline> {
        let path = self.ep_path(&r.ep)?;
        let s = Session::open(&path)?;
        let st = s.project.state().clone();
        let cache = self.editor_cache()?;
        let mut lanes = Vec::new();
        let mut regions = Vec::new();
        let mut budgets = Vec::new();
        let mut duration: f64 = 0.0;
        let mut frame_secs = 0.0;
        let mut seen_ref = Vec::new();
        let base_tag = |t: &str| {
            let n = track_name(&st, t);
            match project::split_track_id(t) {
                Some((sid, _)) if st.base == Some(sid) => format!("{n} — base"),
                _ => n,
            }
        };
        let mut need_prepare = false;
        let fits = st.active_fit_ids();
        // Reference lanes first.
        for f in &fits {
            let rf = &st.fits[f].reference;
            if seen_ref.contains(rf) {
                continue;
            }
            seen_ref.push(rf.clone());
            let id = format!("ref:{rf}");
            let c = lock(&cache);
            let audio = status_word(&c, &id);
            need_prepare |= !c.lanes.contains_key(&id) && !c.status.contains_key(&id);
            lanes.push(LaneInfo {
                id,
                group: rf.clone(),
                kind: "reference".into(),
                name: base_tag(rf),
                sub: None,
                role: "SYNC REFERENCE".into(),
                caption: format!(
                    "{} fitted to this",
                    fits.iter().filter(|x| &st.fits[*x].reference == rf).count()
                ),
                audio,
                collapsed: false,
                fit: None,
                cues: vec![],
                follows: None,
                followers: 0,
                subs: None,
                grid: AudioGrid::of_track(&st, rf),
            });
        }
        let mut subs_follow: HashMap<String, String> = HashMap::new();
        for f in &fits {
            let fit = &st.fits[f];
            let name = track_name(&st, f);
            let Some(edl) = fit.edl.as_ref() else {
                lanes.push(LaneInfo {
                    id: format!("res:{f}"),
                    group: f.clone(),
                    kind: "result".into(),
                    name: name.clone(),
                    sub: Some("Result".into()),
                    role: "FIT".into(),
                    caption: "Not synced yet — run Sync".into(),
                    audio: "none".into(),
                    collapsed: false,
                    fit: Some(f.clone()),
                    cues: vec![],
                    follows: None,
                    followers: 0,
                    subs: None,
                    grid: None,
                });
                continue;
            };
            if frame_secs == 0.0 {
                frame_secs = if edl.mode == Mode::SameFps {
                    edl.frame_samples as f64 / edl.rate as f64
                } else {
                    1.0 / edl.rate as f64
                };
            }
            duration = duration.max(edl.secs(edl.out_len()));
            let fgrid = AudioGrid::of_edl(
                edl,
                st.pool_stream(f)
                    .and_then(|(_, p)| p)
                    .map(|p| p.codec.clone()),
            );
            let res_id = format!("res:{f}");
            let mut c = lock(&cache);
            c.edls.insert(f.clone(), Arc::new(edl.clone()));
            let failed = c
                .status
                .get(&res_id)
                .is_some_and(|x| x.starts_with("failed"));
            let key = prepared_key(&fit.reference, edl);
            let stale =
                c.lanes.contains_key(&res_id) && c.fit_ref.get(f).is_some_and(|k| *k != key);
            if stale && !failed {
                // Prepared with another reference, mode or rate: the lanes
                // load again, and their status says so until then (the
                // player reloads when they are ready again).
                for id in [format!("src:{f}"), res_id.clone()] {
                    c.status.insert(id, "preparing".into());
                }
            }
            need_prepare |= !failed && (!c.lanes.contains_key(&res_id) || stale);
            let meta = c.meta.get(f).cloned();
            let audio = status_word(&c, &res_id);
            drop(c);
            let review: Vec<_> = fit.review.iter().cloned().collect();
            let mut fr = ed::fit_regions(&FitInput {
                track: f,
                name: &name,
                edl,
                suggested: fit.suggested.as_ref(),
                states: &fit.decisions,
                review: &review,
                ads: fit.ads.as_ref(),
                pauses: fit.analysis.as_ref().map_or(&[][..], |a| &a.pauses),
            });
            // Budget, re-encoded pieces and joins from the planner.
            let (plan, whole) = budget_of(edl, meta.as_ref());
            let (plan_regs, pieces) = plan_regions(f, edl, plan.as_ref());
            fr.extend(plan_regs);
            let (re_secs, pct, btext) = match (&plan, whole) {
                (_, true) => (None, None, "re-encoded once (whole track)".to_string()),
                (Some(p), _) if p.budget.reencoded_frames == 0 => {
                    (Some(0.0), Some(0.0), "nothing re-encoded".into())
                }
                (Some(p), _) => (
                    Some(p.budget.reencoded_secs),
                    Some(p.budget.percent),
                    format!(
                        "{} re-encoded ({:.2} %)",
                        ed::secs_words(p.budget.reencoded_secs),
                        p.budget.percent
                    ),
                ),
                (None, _) => (None, None, "re-encoded: measuring…".into()),
            };
            budgets.push(FitBudget {
                track: f.clone(),
                name: name.clone(),
                reencoded_secs: re_secs,
                percent: pct,
                whole_track: whole,
                text: btext.clone(),
            });
            // The group caption: offsets, edits, confidence, cost.
            let offs: Vec<f64> = fr
                .iter()
                .filter(|x| x.kind == "matched")
                .filter_map(|x| x.detail["offset_secs"].as_f64())
                .collect();
            let count = |k: &str| {
                fr.iter()
                    .filter(|x| x.kind == k && x.state.as_deref() != Some(ed::REJECTED))
                    .count()
            };
            let mut parts = Vec::new();
            match offs.as_slice() {
                [] => {}
                [o] => parts.push(format!(
                    "Offset {}{:.2} s",
                    if *o >= 0.0 { "+" } else { "−" },
                    o.abs()
                )),
                v => parts.push(format!("{} sections", v.len())),
            }
            parts.push(if edl.has_speed_items() || edl.mode != Mode::SameFps {
                "speed changes".into()
            } else {
                "same speed".into()
            });
            for (k, w) in [
                ("cut", "cut"),
                ("fill", "fill"),
                ("mute", "promo muted"),
                ("silence", "silence"),
            ] {
                let n = count(k);
                if n > 0 {
                    parts.push(format!("{n} {w}"));
                }
            }
            parts.push(btext);
            for (id, kind, sub, collapsed) in [
                (format!("src:{f}"), "source", "Source as delivered", false),
                (
                    format!("res:{f}"),
                    "result",
                    "Result — goes to the release",
                    false,
                ),
                (format!("enc:{f}"), "reencoded", "Re-encoded pieces", true),
            ] {
                lanes.push(LaneInfo {
                    id,
                    group: f.clone(),
                    kind: kind.into(),
                    name: name.clone(),
                    sub: Some(if kind == "reencoded" {
                        format!("{sub} · {pieces}")
                    } else {
                        sub.into()
                    }),
                    role: "FIT".into(),
                    caption: parts.join(", "),
                    audio: if kind == "reencoded" {
                        "none".into()
                    } else {
                        audio.clone()
                    },
                    collapsed,
                    fit: Some(f.clone()),
                    cues: vec![],
                    follows: None,
                    followers: 0,
                    subs: None,
                    grid: Some(fgrid.clone()),
                });
            }
            // Subtitles following this fit get ghosts while it has open
            // decisions.
            let open = fr.iter().any(ed::is_open);
            subs_follow.insert(f.clone(), if open { "open".into() } else { "done".into() });
            regions.extend(fr);
        }
        for t in keep_tracks(&st) {
            let id = format!("keep:{t}");
            let c = lock(&cache);
            need_prepare |= !c.lanes.contains_key(&id) && !c.status.contains_key(&id);
            let audio = status_word(&c, &id);
            drop(c);
            lanes.push(LaneInfo {
                id,
                group: t.clone(),
                kind: "kept".into(),
                name: format!("{} — kept", base_tag(&t).trim_end_matches(" — base")),
                sub: None,
                role: "KEEP".into(),
                caption: String::new(),
                audio,
                collapsed: true,
                fit: None,
                cues: vec![],
                follows: None,
                followers: 0,
                subs: None,
                grid: AudioGrid::of_track(&st, &t),
            });
        }
        let delay = s.sub_view_delay();
        for t in st.layout.iter().filter(|t| t.kind == StreamKind::Subtitles) {
            let sync = st.sub_syncs.get(&t.track);
            let follows = s.sub_follows(&t.track);
            let role = match (&t.treatment, &follows) {
                (Treatment::PassThrough, _) => "KEEP".to_string(),
                (_, Some(f)) => format!("SYNC · follows {}", short_name(&track_name(&st, f))),
                _ => "SYNC".into(),
            };
            let ghosts = follows
                .as_ref()
                .is_some_and(|f| subs_follow.get(f).is_some_and(|x| x == "open"));
            let c = lock(&cache);
            let raw = c.cues.get(&t.track).cloned();
            drop(c);
            let mut flagged = 0;
            let mut deleted_cues: Vec<Value> = Vec::new();
            let cues: Vec<Value> = match raw {
                Some(raw) => {
                    let map = s.sub_time_map(&t.track).ok().flatten();
                    let mut rows = crate::subedit::cue_rows(&raw, map.as_ref());
                    // Where the deleted cues would be: the Cues tab
                    // lists them struck through, with Restore.
                    let del = s.deleted_cues(&t.track);
                    let was: std::collections::HashMap<usize, (Option<f64>, Option<f64>)> = del
                        .keys()
                        .filter_map(|n| rows.get(n.wrapping_sub(1)).map(|r| (*n, (r.start, r.end))))
                        .collect();
                    // Texts edited by hand read from the state, so the
                    // cached cues stay the file's.
                    s.overlay_cue_texts(&t.track, &mut rows);
                    deleted_cues = rows
                        .iter()
                        .filter(|r| r.deleted)
                        .map(|r| {
                            let (a, b) = was.get(&r.n).copied().unwrap_or((None, None));
                            json!({
                                "n": r.n,
                                "s": a.map(|x| x - delay),
                                "e": b.map(|x| x - delay),
                                "t": r.text,
                            })
                        })
                        .collect();
                    // A QR code drawn with hundreds of drawing events is one
                    // block on the lane.
                    let mut qr_cues: std::collections::HashMap<usize, Option<String>> =
                        Default::default();
                    if let Some(sa) = st.sub_ads.get(&t.track) {
                        for f in sa.scan.findings.iter() {
                            let Some(q) = &f.qr else { continue };
                            let mut first = true;
                            for n in &f.cues {
                                if rows
                                    .get(n.wrapping_sub(1))
                                    .is_some_and(|r| r.text.is_empty())
                                {
                                    qr_cues.insert(
                                        *n,
                                        first.then(|| {
                                            format!("QR code ({} drawing events)", q.events)
                                        }),
                                    );
                                    first = false;
                                }
                            }
                        }
                    }
                    rows.iter()
                        .filter_map(|r| {
                            let (a, b) = (r.start? - delay, r.end? - delay);
                            let (ra, rb) = (r.src_start - delay, r.src_end - delay);
                            let text = match qr_cues.get(&r.n) {
                                Some(Some(l)) => l.clone(),
                                Some(None) => return None,
                                None => r.text.clone(),
                            };
                            let mut v = json!({ "n": r.n, "s": a, "e": b, "t": text });
                            if let Some(o) = &r.original {
                                v["o"] = json!(o);
                            }
                            if r.tags > 0 {
                                v["tg"] = json!(r.tags);
                            }
                            if ghosts
                                && (a - ra).abs() > 0.04
                                && t.treatment != Treatment::PassThrough
                            {
                                v["gs"] = json!(ra);
                                v["ge"] = json!(rb);
                            }
                            if r.flagged() {
                                flagged += 1;
                                v["f"] = json!(r.flags.iter().map(|f| &f.kind).collect::<Vec<_>>());
                                v["m"] = json!(
                                    r.flags
                                        .iter()
                                        .map(|f| f.message.as_str())
                                        .collect::<Vec<_>>()
                                        .join("; ")
                                );
                            }
                            Some(v)
                        })
                        .collect()
                }
                None => {
                    need_prepare = true;
                    vec![]
                }
            };
            if let Some(res) = sync.and_then(|x| x.result.as_ref()) {
                for (k, rv) in res.review.iter().enumerate() {
                    let id = format!("subs:{}:{k}", t.track);
                    // Suggested ("keep as synced") until confirmed or
                    // rejected.
                    let state = sync
                        .and_then(|x| x.decisions.get(&id).cloned())
                        .unwrap_or_else(|| ed::SUGGESTED.into());
                    regions.push(Region {
                        id: id.clone(),
                        lane: format!("subs:{}", t.track),
                        kind: "subs_low".into(),
                        start: rv.start_secs,
                        end: rv.end_secs,
                        label: format!("unsure {}–{}", ed::short_tc(rv.start_secs), ed::short_tc(rv.end_secs)),
                        state: Some(state),
                        key: Some(id),
                        fit: Some(t.track.clone()),
                        review: None,
                        badge: None,
                        editable: false,
                        detail: json!({ "found": rv.message, "confidence_before": res.confidence_before, "confidence_after": res.confidence_after }),
                    });
                }
            }
            // Subtitle ad findings: dashed while suggested.
            if let Some(sa) = st.sub_ads.get(&t.track) {
                for f in sa.scan.findings.iter() {
                    let (a, b) = super::subads::timeline_span(&s, &t.track, f);
                    let key = format!("subads:{}", f.key);
                    regions.push(Region {
                        id: format!("subads:{}:{}", t.track, f.key),
                        lane: format!("subs:{}", t.track),
                        kind: "sub_ad".into(),
                        start: a,
                        end: b,
                        label: format!("{} · {}", f.kind.replace('_', " "), sa.action(f)),
                        state: Some(sa.state(f).into()),
                        key: Some(key),
                        fit: Some(t.track.clone()),
                        review: None,
                        badge: None,
                        editable: false,
                        detail: json!({ "found": f.reason, "text": f.text, "matches": f.matches, "action": sa.action(f), "suggested": f.suggested }),
                    });
                }
            }
            let method = sync
                .and_then(|x| x.result.as_ref().map(|r| r.method.clone()))
                .or_else(|| {
                    let m = sync
                        .map(|x| x.method.clone())
                        .unwrap_or(project::SubSyncMethod::Auto);
                    s.resolve_sub_method(&t.track, &m)
                        .ok()
                        .map(|m| m.name().to_string())
                });
            let edits = sync.map_or(0, |x| x.edits.len());
            let mut caption = Vec::new();
            if ghosts {
                caption.push(
                    "ghost = position before the cut · moves when the cut is confirmed".to_string(),
                );
            }
            if flagged > 0 {
                caption.push(format!("{flagged} to check"));
            }
            if edits > 0 {
                caption.push(format!("{edits} hand edit(s)"));
            }
            lanes.push(LaneInfo {
                id: format!("subs:{}", t.track),
                group: t.track.clone(),
                kind: "subtitles".into(),
                name: track_name(&st, &t.track),
                sub: None,
                role,
                caption: caption.join(" · "),
                audio: "none".into(),
                collapsed: false,
                fit: None,
                cues,
                follows: follows.clone(),
                followers: 0,
                subs: Some(json!({
                    "track": t.track,
                    "method": method,
                    "kept": t.treatment == Treatment::PassThrough,
                    "edits": sync.map(|x| x.edits.clone()).unwrap_or_default(),
                    "flagged": flagged,
                    "texts": st.sub_texts.get(&t.track).map_or(0, |m| m.len()),
                    "deleted": st.sub_deleted.get(&t.track).map_or(0, |m| m.len()),
                    "deleted_cues": deleted_cues,
                    "follows_name": follows.as_ref().map(|f| track_name(&st, f)),
                })),
                grid: None,
            });
        }
        // The link on the audio side: "⛓ 2 subtitle tracks follow".
        let counts: Vec<(String, usize)> = fits
            .iter()
            .map(|f| {
                (
                    f.clone(),
                    lanes
                        .iter()
                        .filter(|l| l.follows.as_ref() == Some(f))
                        .count(),
                )
            })
            .collect();
        for l in lanes.iter_mut().filter(|l| l.kind == "result") {
            if let Some((_, n)) = counts.iter().find(|(f, _)| Some(f) == l.fit.as_ref()) {
                l.followers = *n;
            }
        }
        // Checks of the last render, on the QC lane and on the Result lane.
        let mut qc_any = false;
        for f in &fits {
            let Ok(q) = self.qc_report(&EpReq {
                ep: r.ep.clone(),
                track: Some(f.clone()),
            }) else {
                continue;
            };
            let Some(checks) = q.pointer("/qc/checks").and_then(Value::as_array) else {
                continue;
            };
            qc_any = true;
            for (k, c) in checks.iter().enumerate() {
                let status = c["status"].as_str().unwrap_or("pass").to_lowercase();
                let msg = c["message"].as_str().unwrap_or("").to_string();
                let at: Vec<f64> = c["at_secs"]
                    .as_array()
                    .map(|v| v.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                let problem = status == "warn" || status == "fail";
                if !problem && c["name"].as_str() != Some("final sync") {
                    continue;
                }
                let ts = if at.is_empty() { vec![0.0] } else { at };
                for (n, t) in ts.iter().enumerate() {
                    regions.push(Region {
                        id: format!("qc:{f}:{k}:{n}"),
                        lane: "qc".into(),
                        kind: "qc".into(),
                        start: *t,
                        end: *t,
                        label: msg.clone(),
                        state: None,
                        key: None,
                        fit: Some(f.clone()),
                        review: None,
                        badge: None,
                        editable: false,
                        detail: json!({ "check": c["name"], "status": status, "value": c["value"], "problem": problem }),
                    });
                }
            }
        }
        if qc_any {
            lanes.push(LaneInfo {
                id: "qc".into(),
                group: "qc".into(),
                kind: "qc".into(),
                name: "Checks (last render)".into(),
                sub: None,
                role: String::new(),
                caption: String::new(),
                audio: "none".into(),
                collapsed: false,
                fit: None,
                cues: vec![],
                follows: None,
                followers: 0,
                subs: None,
                grid: None,
            });
        }
        let open = ed::number_open(&mut regions);
        let states = ed::state_counts(&regions);
        if duration == 0.0 {
            duration = st
                .base_source()
                .and_then(|b| b.duration_secs)
                .unwrap_or(0.0);
        }
        let video = st.base_source().map(|b| {
            let delay = fits
                .first()
                .and_then(|f| st.fits[f].analysis.as_ref())
                .map_or(0.0, |a| a.ref_container_delay_secs);
            let fps = b
                .streams
                .iter()
                .flatten()
                .find(|x| x.kind == StreamKind::Video)
                .and_then(|x| x.fps);
            json!({ "path": b.path, "delay_secs": delay, "fps": fps, "name": b.file_name() })
        });
        let preparing = need_prepare || lock(&cache).preparing;
        if need_prepare {
            self.start_prepare(&cache)?;
        }
        // Linked selection and the anchors layer.
        let mut maps = BTreeMap::new();
        let mut anchors = BTreeMap::new();
        for f in &st.active_fit_ids() {
            let Some(edl) = st.fits[f].edl.as_ref() else {
                continue;
            };
            maps.insert(f.clone(), ed::source_map(edl));
            let Some(key) = st.fits[f].analysis.as_ref().map(|a| a.matchmap_key.clone()) else {
                continue;
            };
            let cached = lock(&cache).anchors.get(&key).cloned();
            let raw = match cached {
                Some(a) => a,
                None => {
                    let read = s
                        .project
                        .artifact(&key)
                        .ok()
                        .flatten()
                        .and_then(|a| std::fs::read(&a.path).ok())
                        .and_then(|b| serde_json::from_slice::<sync::MatchMap>(&b).ok());
                    let v: Vec<[f64; 2]> = read
                        .map(|m| {
                            m.anchors
                                .iter()
                                .filter(|a| a.strong)
                                .map(|a| [a.dub_t, a.ref_t])
                                .collect()
                        })
                        .unwrap_or_default();
                    let v = Arc::new(v);
                    lock(&cache).anchors.insert(key, v.clone());
                    v
                }
            };
            let off0 = ed::first_offset(edl) / edl.rate as f64;
            anchors.insert(
                f.clone(),
                raw.iter().map(|[d, r]| [d - off0, *r]).collect::<Vec<_>>(),
            );
        }
        Ok(EditorTimeline {
            maps,
            anchors,
            head: s.project.head(),
            duration_secs: duration,
            frame_secs,
            video,
            lanes,
            regions,
            open,
            states,
            budgets,
            markers: st.markers.iter().cloned().collect(),
            chapters: s.output_chapters(),
            preparing,
        })
    }

    /// Waveform columns of lanes for a time range (base64 of signed bytes:
    /// min, max per column; all channels merged), at the view's vertical
    /// zoom or on the dB scale; `clipped` when zoomed peaks run past full
    /// scale.
    pub fn editor_peaks(&self, r: &PeaksReq) -> ApiResult<Value> {
        let cols = r.columns.clamp(1, 8192);
        let gain = r
            .gain
            .filter(|g| g.is_finite())
            .unwrap_or(1.0)
            .clamp(1.0, 32.0);
        let scale = r.scale.unwrap_or_default();
        if r.end.partial_cmp(&r.start) != Some(std::cmp::Ordering::Greater) {
            return Err(ApiError::Invalid("end must be after start".into()));
        }
        let cache = self.editor_cache()?;
        let c = lock(&cache);
        let mut out = serde_json::Map::new();
        for id in &r.lanes {
            // `pre:<fit>`: the Result lane's audio over the preview's edit list.
            let pre = id
                .strip_prefix("pre:")
                .and_then(|f| c.preview.as_ref().filter(|(pf, _)| pf == f));
            let lane = match pre {
                Some((f, _)) => c.lanes.get(&format!("res:{f}")),
                None => c.lanes.get(id),
            };
            let v = match lane {
                Some(a) => {
                    let edl = match (a, pre) {
                        (_, Some((_, e))) => Some(e.clone()),
                        (LaneAudio::Result { fit, .. }, None) => c.edls.get(fit).cloned(),
                        _ => None,
                    };
                    let p = lane_peaks(a, edl.as_deref(), r.start, r.end, cols);
                    let (q, clipped) = ed::quantize_view(&p, gain, scale);
                    json!({ "ready": true, "data": ed::base64(&q), "clipped": clipped })
                }
                None => json!({ "ready": false, "status": status_word(&c, id) }),
            };
            out.insert(id.clone(), v);
        }
        Ok(json!({ "columns": cols, "start": r.start, "end": r.end, "lanes": out }))
    }

    /// Stretches in the first and last 3 s where the dubs' results
    /// sound and every reference lane is silent (`ready: false` while the
    /// lanes are being prepared).
    pub fn editor_base_silence(&self, _r: &EditorReq) -> ApiResult<Value> {
        let cache = self.editor_cache()?;
        let c = lock(&cache);
        let refs: Vec<&String> = c.lanes.keys().filter(|k| k.starts_with("ref:")).collect();
        let fits: Vec<String> = c.edls.keys().cloned().collect();
        if refs.is_empty()
            || fits.len() < 2
            || fits
                .iter()
                .any(|f| !c.lanes.contains_key(&format!("res:{f}")))
        {
            return Ok(json!({ "ready": false, "stretches": [] }));
        }
        let dur = c
            .edls
            .values()
            .map(|e| e.secs(e.out_len()))
            .fold(0.0, f64::max);
        let frame = c
            .edls
            .values()
            .next()
            .map(|e| e.frame_samples as f64 / e.rate as f64)
            .unwrap_or(0.0);
        let col = 0.001;
        let mut out = Vec::new();
        let mut wins = vec![(0.0, dur.min(3.0))];
        if dur > 6.0 {
            wins.push((dur - 3.0, dur));
        }
        for (a, b) in wins {
            let cols = ((b - a) / col).round().max(1.0) as usize;
            let bases: Vec<Vec<[f32; 2]>> = refs
                .iter()
                .map(|k| lane_peaks(&c.lanes[*k], None, a, b, cols))
                .collect();
            let dubs: Vec<(String, Vec<[f32; 2]>)> = fits
                .iter()
                .map(|f| {
                    (
                        f.clone(),
                        lane_peaks(
                            &c.lanes[&format!("res:{f}")],
                            c.edls.get(f).map(|e| e.as_ref()),
                            a,
                            b,
                            cols,
                        ),
                    )
                })
                .collect();
            out.extend(ed::sound_where_base_silent(
                a,
                (b - a) / cols as f64,
                &bases,
                &dubs,
                frame,
            ));
        }
        Ok(json!({ "ready": true, "stretches": out }))
    }

    /// Spectrogram columns of a lane: base64 of `columns × bins` bytes
    /// (column-major, low band first), 0 = −90 dBFS, 255 = 0 dBFS.
    pub fn editor_spectrogram(&self, r: &SpectroReq) -> ApiResult<Value> {
        let cols = r.columns.clamp(1, 4096);
        let bins = r.bins.unwrap_or(64).clamp(8, 256);
        if r.end.partial_cmp(&r.start) != Some(std::cmp::Ordering::Greater) {
            return Err(ApiError::Invalid("end must be after start".into()));
        }
        let cache = self.editor_cache()?;
        let (a, edl) = {
            let c = lock(&cache);
            let Some(a) = c.lanes.get(&r.lane).cloned() else {
                return Ok(json!({ "ready": false, "status": status_word(&c, &r.lane) }));
            };
            let edl = match &a {
                LaneAudio::Result { fit, .. } => c.edls.get(fit).cloned(),
                _ => None,
            };
            (a, edl)
        };
        let n = ed::Spectro::SIZE;
        let rate = match &a {
            LaneAudio::Pcm { pcm, .. } => pcm.file.sample_rate(),
            LaneAudio::Result { reference, .. } => reference.file.sample_rate(),
        };
        let sp = ed::Spectro::new(rate, bins);
        let w = (r.end - r.start) / cols as f64;
        let mut data = Vec::with_capacity(cols * bins);
        // The frames read, per file, released once the view is drawn
        // (20 views left 157 MB of decoded audio resident).
        let mut spans: Vec<(LaneFile, i64, i64)> = Vec::new();
        for k in 0..cols {
            let (win, _, from) =
                lane_window_from(&a, edl.as_deref(), r.start + (k as f64 + 0.5) * w, n);
            if let Some((which, f0)) = from {
                let f1 = f0 + n as i64;
                match spans.iter_mut().find(|s| s.0 == which) {
                    Some(s) => {
                        s.1 = s.1.min(f0);
                        s.2 = s.2.max(f1);
                    }
                    None => spans.push((which, f0, f1)),
                }
            }
            data.extend(sp.column(&win));
        }
        release_spans(&a, &spans);
        Ok(json!({ "ready": true, "columns": cols, "bins": bins, "data": ed::base64(&data) }))
    }

    /// Match colours: the dub lane's spectrogram and its base's on one grid
    /// (the same FFT, window, bands and brightness as
    /// `editor_spectrogram`). The base is the fit's own reference (its
    /// guide): under a Result lane (or an option preview) read through the
    /// edit list's fill offsets, under a Source lane at the same timeline
    /// second. Returns `dub` and `base` as base64 of `columns × bins` bytes
    /// each.
    pub fn editor_spectro_pair(&self, r: &SpectroPairReq) -> ApiResult<Value> {
        let cols = r.columns.clamp(1, 4096);
        let bins = r.bins.unwrap_or(64).clamp(8, 256);
        if r.end.partial_cmp(&r.start) != Some(std::cmp::Ordering::Greater) {
            return Err(ApiError::Invalid("end must be after start".into()));
        }
        let fit = ["res:", "src:", "pre:"]
            .iter()
            .find_map(|p| r.lane.strip_prefix(p))
            .ok_or_else(|| ApiError::Invalid(format!("'{}' is not a dub's lane", r.lane)))?
            .to_string();
        let cache = self.editor_cache()?;
        let (a, edl, guide_edl, reference) = {
            let c = lock(&cache);
            let res_id = format!("res:{fit}");
            let pre = r
                .lane
                .starts_with("pre:")
                .then(|| c.preview.as_ref().filter(|(pf, _)| *pf == fit))
                .flatten();
            let own = if r.lane.starts_with("pre:") {
                res_id.clone()
            } else {
                r.lane.clone()
            };
            let (Some(a), Some(LaneAudio::Result { reference, .. })) =
                (c.lanes.get(&own).cloned(), c.lanes.get(&res_id).cloned())
            else {
                return Ok(json!({ "ready": false, "status": status_word(&c, &r.lane) }));
            };
            let fit_edl = c.edls.get(&fit).cloned();
            let edl = match (&a, pre) {
                (_, Some((_, e))) => Some(e.clone()),
                (LaneAudio::Result { .. }, None) => fit_edl.clone(),
                _ => None,
            };
            // A Source lane sits on the timeline as it is: its base is at
            // the same second; a result's through its edit list.
            let guide_edl = match &a {
                LaneAudio::Result { .. } => edl.clone(),
                _ => None,
            };
            (a, edl, guide_edl, reference)
        };
        let n = ed::Spectro::SIZE;
        let rate = reference.file.sample_rate();
        let sp = ed::Spectro::new(rate, bins);
        let w = (r.end - r.start) / cols as f64;
        // The frames read, released once the columns are made.
        let spans: std::cell::RefCell<Vec<(LaneFile, i64, i64)>> = Default::default();
        let base_span: std::cell::Cell<Option<(i64, i64)>> = Default::default();
        let (dub, base) = ed::pair_columns(
            &sp,
            r.start,
            w,
            cols,
            |t| {
                let (win, _, from) = lane_window_from(&a, edl.as_deref(), t, n);
                if let Some((which, f0)) = from {
                    let f1 = f0 + n as i64;
                    let mut sp = spans.borrow_mut();
                    match sp.iter_mut().find(|s| s.0 == which) {
                        Some(s) => {
                            s.1 = s.1.min(f0);
                            s.2 = s.2.max(f1);
                        }
                        None => sp.push((which, f0, f1)),
                    }
                }
                win
            },
            |t| {
                let secs = guide_edl.as_deref().map_or(t, |e| ed::guide_secs(e, t));
                let start = (secs * rate as f64).round() as i64 - n as i64 / 2;
                let v = reference.read(start, n);
                let f0 = start - reference.lead;
                let f1 = f0 + n as i64;
                base_span.set(Some(
                    base_span
                        .get()
                        .map_or((f0, f1), |(a, b)| (a.min(f0), b.max(f1))),
                ));
                ed::mono(&v, reference.channels())
            },
        );
        release_spans(&a, &spans.into_inner());
        if let Some((lo, hi)) = base_span.get() {
            release_file(&reference, lo, hi);
        }
        let share = ed::match_share(&base, &dub);
        Ok(json!({
            "ready": true, "columns": cols, "bins": bins,
            "dub": ed::base64(&dub), "base": ed::base64(&base),
            "match_share": share,
        }))
    }

    /// The audio the player mixes, for every prepared lane.
    pub fn editor_audio(&self) -> Vec<PlayLane> {
        let Ok(cache) = self.editor_cache() else {
            return vec![];
        };
        let c = lock(&cache);
        let mut v: Vec<PlayLane> = c
            .lanes
            .iter()
            .map(|(id, a)| PlayLane {
                id: id.clone(),
                audio: a.clone(),
                edl: match a {
                    LaneAudio::Result { fit, .. } => c.edls.get(fit).cloned(),
                    _ => None,
                },
            })
            .collect();
        // The option preview plays from its own lane over the same audio.
        if let Some((fit, edl)) = &c.preview
            && let Some(a) = c.lanes.get(&format!("res:{fit}"))
        {
            v.push(PlayLane {
                id: format!("pre:{fit}"),
                audio: a.clone(),
                edl: Some(edl.clone()),
            });
        }
        v
    }

    /// Previews option `option` of a review item: the edit list Confirm
    /// would make (the same `ResolveReview` op, applied to a copy of the
    /// state), kept in the editor cache as lane `pre:<fit>` for the player
    /// and the peaks, with the fit's regions drawn from it and the
    /// planner's cost. Nothing is written to the project. Without an option
    /// the preview ends.
    pub fn review_preview(&self, r: &ReviewPreviewReq) -> ApiResult<Value> {
        let s = self.fit_session(None, &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let cache = self.editor_cache()?;
        let Some(option) = r.option.as_deref() else {
            lock(&cache).preview = None;
            return Ok(json!({ "track": fit, "cleared": true }));
        };
        let st = s.project.state().clone();
        let (e, review) =
            ed::option_preview(&st, &fit, r.item, option).map_err(ApiError::Invalid)?;
        let f = &st.fits[&fit];
        let name = track_name(&st, &fit);
        let mut regions = ed::fit_regions(&FitInput {
            track: &fit,
            name: &name,
            edl: &e,
            suggested: f.suggested.as_ref(),
            states: &f.decisions,
            review: &review,
            ads: f.ads.as_ref(),
            pauses: f.analysis.as_ref().map_or(&[][..], |a| &a.pauses),
        });
        let meta = self.fit_meta_cached(&s, &fit).unwrap_or(None);
        let (plan, whole) = budget_of(&e, meta.as_ref());
        regions.extend(plan_regions(&fit, &e, plan.as_ref()).0);
        let before = f
            .edl
            .as_ref()
            .and_then(|x| budget_of(x, meta.as_ref()).0)
            .map(|p| p.budget.reencoded_secs);
        let after = plan.as_ref().map(|p| p.budget.reencoded_secs);
        let delta = after.zip(before).map(|(a, b)| a - b);
        let duration = e.secs(e.out_len());
        lock(&cache).preview = Some((fit.clone(), Arc::new(e)));
        Ok(json!({
            "track": fit,
            "item": r.item,
            "option": option,
            "lane": format!("pre:{fit}"),
            "regions": regions,
            "duration_secs": duration,
            "reencoded_secs": after,
            "delta_secs": delta,
            "whole_track": whole,
            "cost": match (whole, delta) {
                (true, _) => "re-encoded once anyway".to_string(),
                (_, Some(d)) if d.abs() < 0.0005 => "+0 s".into(),
                (_, Some(d)) => format!("{}{:.2} s", if d > 0.0 { "+" } else { "−" }, d.abs()),
                _ => "cost unknown".into(),
            },
        }))
    }

    /// The dub and reference PCM of a fit: from the editor cache, else
    /// decoded (cached on disk).
    /// The fit's dub PCM when the editor has it in memory (no decode).
    pub(super) fn cached_dub_pcm(&self, fit: &str) -> Option<Arc<FilePcm>> {
        let c = self.editor_cache().ok()?;
        match lock(&c).lanes.get(&format!("res:{fit}")).cloned() {
            Some(LaneAudio::Result { dub, .. }) => Some(dub),
            _ => None,
        }
    }

    fn fit_pcm(&self, s: &Session, fit: &str) -> ApiResult<(Arc<FilePcm>, Arc<FilePcm>)> {
        let edl = s.edl()?;
        if let Ok(c) = self.editor_cache()
            && let Some(LaneAudio::Result { dub, reference, .. }) =
                lock(&c).lanes.get(&format!("res:{fit}")).cloned()
            && dub.rate() == edl.rate
            && reference.rate() == edl.rate
        {
            return Ok((dub, reference));
        }
        let (mut rt, mut dt) = s.load_tracks()?;
        // At the edit list's rate (a 44.1 kHz dub keeps its native rate).
        let p = s.pcms_for(edl, &mut rt, &mut dt)?;
        Ok((Arc::new(p.dub), Arc::new(p.reference)))
    }

    fn fit_meta_cached(&self, s: &Session, fit: &str) -> ApiResult<Option<FitMeta>> {
        let c = self.editor_cache()?;
        if let Some(m) = lock(&c).meta.get(fit).cloned() {
            return Ok(Some(m));
        }
        if s.edl()?.mode != Mode::SameFps {
            return Ok(None);
        }
        let d = s.dub_stream()?;
        let m = FitMeta {
            dub_units: d.index.units.len() as i64,
            settings: s.render_settings(d.index.codec, &s.saved_force_bridges()),
        };
        lock(&c).meta.insert(fit.to_string(), m.clone());
        Ok(Some(m))
    }

    /// The level-matching gain of a fill/mute placed by `r` (dB, first
    /// channel), estimated on a copy.
    fn estimate_for(&self, s: &Session, fit: &str, r: &EditReq) -> ApiResult<Option<f32>> {
        if !matches!(r.action.as_str(), "fill" | "mute") || r.gain_db.is_some() {
            return Ok(None);
        }
        let edl = s.edl()?;
        let (ops, _) = ed::compose(edl, r, None).map_err(ApiError::Invalid)?;
        let mut e = edl.clone();
        for o in &ops {
            o.apply(&mut e)
                .map_err(|x| ApiError::Invalid(x.to_string()))?;
        }
        let at = (r.start * e.rate as f64).round() as i64;
        let Some(i) =
            (0..e.items.len()).find(|&i| e.items[i].is_ref() && e.items[i].out_end() > at)
        else {
            return Ok(None);
        };
        let (dub, reference) = self.fit_pcm(s, fit)?;
        let model = patch::OutputModel::new(&e, &*dub, &*reference).map_err(anyhow::Error::from)?;
        Ok(
            patch::estimate_gain(&model, i, &patch::GainParams::default())
                .and_then(|g| g.gains.start_db.first().copied()),
        )
    }

    /// The fits an edit names: `tracks`, else `track`.
    fn edit_fits(r: &EditReq) -> ApiResult<Option<Vec<String>>> {
        match (&r.track, &r.tracks) {
            (Some(t), Some(_)) if !t.is_empty() => Err(ApiError::Invalid(
                "give `track` or `tracks`, not both".into(),
            )),
            (_, Some(v)) if v.is_empty() => Err(ApiError::Invalid("`tracks` is empty".into())),
            (_, Some(v)) => {
                let mut out: Vec<String> = Vec::new();
                for t in v {
                    if !out.contains(t) {
                        out.push(t.clone());
                    }
                }
                Ok(Some(out))
            }
            _ => Ok(None),
        }
    }

    /// One fit's preview of `r`: allowed or the reason, the re-encoded
    /// seconds before and after, the gain of a fill or mute.
    fn preview_one(&self, s: &Session, fit: &str, r: &EditReq) -> ApiResult<Value> {
        let edl = s.edl()?;
        let gain = self.estimate_for(s, fit, r).unwrap_or(None);
        let meta = self.fit_meta_cached(s, fit).unwrap_or(None);
        let (before, whole) = budget_of(edl, meta.as_ref());
        let secs = |p: &Option<render::Plan>| p.as_ref().map(|p| p.budget.reencoded_secs);
        match ed::compose(edl, r, gain) {
            Ok((ops, label)) => {
                let mut e = edl.clone();
                for o in &ops {
                    o.apply(&mut e)
                        .map_err(|x| ApiError::Invalid(x.to_string()))?;
                }
                let (after, _) = budget_of(&e, meta.as_ref());
                let (b, a) = (secs(&before), secs(&after));
                let delta = a.zip(b).map(|(a, b)| a - b);
                Ok(json!({
                    "allowed": true,
                    "label": label,
                    "reencoded_before": b,
                    "reencoded_after": a,
                    "delta_secs": delta,
                    "whole_track": whole,
                    "gain_db": gain,
                    "cost": cost_words(whole, delta),
                }))
            }
            Err(e) => Ok(json!({ "allowed": false, "reason": e, "whole_track": whole })),
        }
    }

    /// The pitch of a selection for the Speed / tempo dialog: the dub
    /// against its base over `start`..`end` (timeline seconds) for a speed
    /// change by `ratio` (or `from_fps` → `to_fps`); `suggest` is `speed`,
    /// `tempo` or `uncertain`. Records nothing.
    pub fn speed_pitch(&self, r: &crate::types::SpeedPitchReq) -> ApiResult<Value> {
        let mut s = self.fit_session(None, &r.ep, &r.track)?;
        let fit = s.fit_id()?;
        let end = r
            .end
            .ok_or_else(|| ApiError::Invalid("select a range first (`end`)".into()))?;
        let ratio = match (r.ratio, r.from_fps, r.to_fps) {
            (Some(x), _, _) => x,
            (None, Some(f), Some(t)) if t > 0.0 => f / t,
            _ => {
                return Err(ApiError::Invalid(
                    "give a ratio, or the from and to fps".into(),
                ));
            }
        };
        let p = s
            .speed_pitch(&fit, r.start, end, ratio, r.picture.unwrap_or(false))
            .map_err(|e| ApiError::Invalid(format!("{e:#}")))?;
        Ok(serde_json::to_value(p)?)
    }

    /// What an edit would do: allowed (or why not), the re-encoded seconds
    /// before and after, and the estimated gain of a fill or mute. With
    /// `tracks`, one entry per fit and the totals.
    pub fn edit_preview(&self, r: &EditReq) -> ApiResult<Value> {
        let Some(fits) = Self::edit_fits(r)? else {
            let s = self.fit_session(None, &r.ep, &r.track)?;
            let fit = s.fit_id()?;
            return self.preview_one(&s, &fit, r);
        };
        let mut s = self.fit_session(None, &r.ep, &Some(fits[0].clone()))?;
        let mut per = Vec::new();
        let (mut before, mut after, mut delta) = (0.0, 0.0, 0.0);
        let mut allowed = 0usize;
        for f in &fits {
            s.select_fit(Some(f.as_str()))?;
            let fit = s.fit_id()?;
            let mut v = self.preview_one(&s, &fit, r)?;
            if v["allowed"] == true {
                allowed += 1;
                before += v["reencoded_before"].as_f64().unwrap_or(0.0);
                after += v["reencoded_after"].as_f64().unwrap_or(0.0);
                delta += v["delta_secs"].as_f64().unwrap_or(0.0);
            }
            v["track"] = json!(fit);
            v["name"] = json!(track_name(s.project.state(), &fit));
            per.push(v);
        }
        let reasons: Vec<String> = per
            .iter()
            .filter(|v| v["allowed"] != true)
            .map(|v| {
                format!(
                    "{}: {}",
                    v["name"].as_str().unwrap_or(""),
                    v["reason"].as_str().unwrap_or("")
                )
            })
            .collect();
        Ok(json!({
            "allowed": allowed > 0,
            "allowed_count": allowed,
            "tracks": per,
            "reason": (allowed == 0).then(|| reasons.join("; ")),
            "reencoded_before": before,
            "reencoded_after": after,
            "delta_secs": delta,
            "cost": cost_words(false, Some(delta)),
        }))
    }

    /// Applies an edit by time as one history node. With `tracks` the same
    /// edit in every listed fit, one node; refused fits are `skipped`.
    pub fn edit_range(&self, c: &Caller, r: &EditReq) -> ApiResult<Value> {
        let fits = Self::edit_fits(r)?;
        let several = fits.is_some();
        let first = fits
            .as_ref()
            .map(|f| f[0].clone())
            .or_else(|| r.track.clone());
        let mut s = self.fit_session(Some(c), &r.ep, &first)?;
        let list = match fits {
            Some(v) => v,
            None => vec![s.fit_id()?],
        };
        let mut ops: Vec<Op> = Vec::new();
        let mut done: Vec<(String, String, Option<f32>)> = Vec::new();
        let mut skipped: Vec<Value> = Vec::new();
        let mut followers = Vec::new();
        for f in &list {
            s.select_fit(Some(f.as_str()))?;
            let fit = s.fit_id()?;
            let edl = s.edl()?.clone();
            let composed = self
                .estimate_for(&s, &fit, r)
                .map_err(|e| e.to_string())
                .and_then(|gain| ed::compose(&edl, r, gain).map(|x| (x, gain)));
            match composed {
                Ok(((eops, label), gain)) => {
                    let track = s.fit_track()?;
                    ops.extend(eops.into_iter().map(|edit| Op::Edit {
                        edit,
                        track: track.clone(),
                    }));
                    followers.push((fit.clone(), s.follower_rows(&fit)));
                    done.push((fit, label, gain));
                }
                Err(e) if several => skipped.push(json!({
                    "track": fit,
                    "name": track_name(s.project.state(), &fit),
                    "reason": e,
                })),
                Err(e) => return Err(ApiError::Invalid(e)),
            }
        }
        if done.is_empty() {
            let why: Vec<String> = skipped
                .iter()
                .map(|v| {
                    format!(
                        "{}: {}",
                        v["name"].as_str().unwrap_or(""),
                        v["reason"].as_str().unwrap_or("")
                    )
                })
                .collect();
            return Err(ApiError::Invalid(format!(
                "nothing changed — {}",
                why.join("; ")
            )));
        }
        // Subtitles linked to this audio follow the edit: one node, so one
        // undo reverts both.
        let any_followers = followers.iter().any(|(_, b)| !b.is_empty());
        let base = if several {
            format!(
                "{} in {} {}",
                done[0].1,
                done.len(),
                if done.len() == 1 { "dub" } else { "dubs" }
            )
        } else {
            done[0].1.clone()
        };
        let label = if any_followers {
            format!("{base} — subtitles followed")
        } else {
            base
        };
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        let mut per = Vec::new();
        let mut subs_all = Vec::new();
        for ((fit, before), (_, flabel, gain)) in followers.iter().zip(&done) {
            s.select_fit(Some(fit.as_str()))?;
            let subtitles = crate::subedit::followed(before, &s.follower_rows(fit));
            subs_all.extend(subtitles.iter().cloned());
            per.push(json!({
                "track": fit,
                "label": flabel,
                "gain_db": gain,
                "describe": s.edl()?.describe(),
                "subtitles": subtitles,
            }));
        }
        if several {
            Ok(json!({
                "label": label,
                "tracks": per,
                "skipped": skipped,
                "subtitles": subs_all,
            }))
        } else {
            let p = per.remove(0);
            Ok(json!({
                "label": label,
                "gain_db": p["gain_db"],
                "describe": p["describe"],
                "subtitles": p["subtitles"],
            }))
        }
    }

    pub(super) fn all_regions(&self, ep: &Option<String>) -> ApiResult<Vec<Region>> {
        Ok(self
            .editor_timeline(&EditorReq { ep: ep.clone() })?
            .regions
            .into_iter()
            .filter(|r| r.key.is_some())
            .collect())
    }

    /// Every decision with its key, state and inspector content.
    pub fn decisions_list(&self, r: &DecisionsConfirmReq) -> ApiResult<Value> {
        let mut v = self.all_regions(&r.ep)?;
        if let Some(t) = &r.track {
            v.retain(|x| x.fit.as_deref() == Some(t));
        }
        v.sort_by(|a, b| {
            a.start
                .partial_cmp(&b.start)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let open = v.iter().filter(|x| ed::is_open(x)).count();
        Ok(json!({ "open": open, "states": ed::state_counts(&v), "decisions": v }))
    }

    /// One state for an edit-list decision in several fits, one history
    /// node; a decision that can't take it is named in `skipped`.
    fn decision_set_many(
        &self,
        c: &Caller,
        r: &DecisionReq,
        more: &[DecisionRef],
    ) -> ApiResult<Value> {
        let what = self
            .all_regions(&r.ep)?
            .into_iter()
            .find(|x| x.fit.as_deref() == Some(&r.track) && x.key.as_deref() == Some(&r.key))
            .map(|x| x.label.split(" — ").next().unwrap_or(&x.label).to_string())
            .unwrap_or_else(|| r.key.clone());
        let mut s = self.fit_session(Some(c), &r.ep, &Some(r.track.clone()))?;
        let mut list = vec![(r.track.clone(), r.key.clone())];
        for m in more {
            if !list.contains(&(m.track.clone(), m.key.clone())) {
                list.push((m.track.clone(), m.key.clone()));
            }
        }
        let mut ops = Vec::new();
        let mut skipped = Vec::new();
        let mut n = 0usize;
        for (t, k) in &list {
            if k.starts_with("review:") || k.starts_with("subads:") || k.starts_with("subs:") {
                skipped.push(json!({ "track": t, "key": k, "reason": "a review item or a subtitle decision is set on its own" }));
                continue;
            }
            s.select_fit(Some(t.as_str()))?;
            let set = |state: Option<&str>| Op::SetDecision {
                track: t.clone(),
                key: k.clone(),
                state: state.map(String::from),
            };
            match r.state.as_str() {
                "confirmed" => ops.push(set(Some("confirmed"))),
                "suggested" => ops.push(set(None)),
                "rejected" => match ed::reject_ops(s.edl()?, k) {
                    Ok(v) => {
                        ops.extend(v.into_iter().map(|edit| Op::Edit {
                            edit,
                            track: Some(t.clone()),
                        }));
                        ops.push(set(Some("rejected")));
                    }
                    Err(e) => {
                        skipped.push(json!({ "track": t, "key": k, "reason": e }));
                        continue;
                    }
                },
                x => {
                    return Err(ApiError::Invalid(format!(
                        "state '{x}': confirmed, rejected or suggested"
                    )));
                }
            }
            n += 1;
        }
        if n == 0 {
            return Err(ApiError::Invalid(format!(
                "nothing changed: {}",
                skipped
                    .iter()
                    .map(|x| x["reason"].as_str().unwrap_or("").to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            )));
        }
        let verb = match r.state.as_str() {
            "confirmed" => "Confirmed",
            "rejected" => "Not this",
            _ => "Back to suggested",
        };
        let label = format!(
            "{verb}: {what} in {n} {}",
            if n == 1 { "dub" } else { "dubs" }
        );
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        Ok(
            json!({ "key": r.key, "state": r.state, "label": label, "count": n, "skipped": skipped }),
        )
    }

    /// The next (or previous) suggested or open decision.
    pub fn decision_next(&self, r: &DecisionNextReq) -> ApiResult<Value> {
        let v = self.all_regions(&r.ep)?;
        Ok(match ed::next_open(&v, r.after, r.back) {
            Some(x) => {
                json!({ "decision": x, "open": v.iter().filter(|x| ed::is_open(x)).count() })
            }
            None => json!({ "decision": null, "open": 0 }),
        })
    }

    /// Confirms, rejects or clears one decision (one history node).
    pub fn decision_set(&self, c: &Caller, r: &DecisionReq) -> ApiResult<Value> {
        if let Some(more) = r.more.as_ref().filter(|m| !m.is_empty()) {
            return self.decision_set_many(c, r, more);
        }
        if let Some(key) = r.key.strip_prefix("subads:") {
            // A subtitle ad finding: confirmed = its suggestion,
            // rejected = keep, suggested = undecided.
            let s = Session::open(&self.ep_path(&r.ep)?)?;
            let f = s
                .project
                .state()
                .sub_ads
                .get(&r.track)
                .and_then(|sa| sa.scan.findings.iter().find(|f| f.key == key))
                .cloned()
                .ok_or_else(|| ApiError::Invalid(format!("no subtitle ad finding {key}")))?;
            drop(s);
            // "Not this" on its moment: not an ad, unlike a plain Keep.
            let not_ad = (r.state == "rejected").then_some(true);
            let action = match r.state.as_str() {
                "confirmed" => Some(f.suggested.clone()),
                "rejected" => Some("keep".to_string()),
                "suggested" => None,
                x => {
                    return Err(ApiError::Invalid(format!(
                        "state '{x}': confirmed, rejected or suggested"
                    )));
                }
            };
            let out = self.subtitle_ad_decide(
                c,
                &crate::api::SubAdDecideReq {
                    ep: r.ep.clone(),
                    track: r.track.clone(),
                    finding: key.to_string(),
                    action,
                    not_ad,
                },
            )?;
            return Ok(json!({ "key": r.key, "state": r.state, "label": out["label"] }));
        }
        let v = self.all_regions(&r.ep)?;
        let reg = v
            .iter()
            .find(|x| x.fit.as_deref() == Some(&r.track) && x.key.as_deref() == Some(&r.key))
            .cloned();
        let what = reg
            .as_ref()
            .map(|x| {
                format!(
                    "{} at {}",
                    x.label.split(" — ").next().unwrap_or(&x.label),
                    ed::short_tc(x.start)
                )
            })
            .unwrap_or_else(|| r.key.clone());
        if let Some(id) = r.key.strip_prefix("review:") {
            let item: u32 = id
                .parse()
                .map_err(|_| ApiError::Invalid("bad review key".into()))?;
            let req = crate::types::ReviewItemReq {
                ep: r.ep.clone(),
                track: Some(r.track.clone()),
                item,
                option: None,
                more: None,
                reason: None,
            };
            let out = match r.state.as_str() {
                "confirmed" => {
                    let s = self.fit_session(None, &r.ep, &req.track)?;
                    let cur = s
                        .fit()?
                        .review
                        .iter()
                        .find(|x| x.id == item)
                        .and_then(|x| x.resolved.clone());
                    drop(s);
                    self.review_accept(c, &crate::types::ReviewItemReq { option: cur, ..req })?
                }
                "rejected" => self.review_reject(c, &req)?,
                "automatic" => {
                    // Back to the analysis' own choice: its default option.
                    let s = self.fit_session(None, &r.ep, &req.track)?;
                    let def = s
                        .fit()?
                        .review
                        .iter()
                        .find(|x| x.id == item)
                        .map(|x| x.default_option.clone())
                        .ok_or_else(|| ApiError::NotFound(format!("no review item {item}")))?;
                    drop(s);
                    self.review_accept(
                        c,
                        &crate::types::ReviewItemReq {
                            option: Some(def),
                            ..req
                        },
                    )?
                }
                _ => {
                    return Err(ApiError::Invalid(
                        "a review decision is undone with Undo".into(),
                    ));
                }
            };
            return Ok(json!({ "key": r.key, "state": r.state, "result": out }));
        }
        if r.key.starts_with("subs:") {
            // An unsure subtitle region: the state only (the cues stay as
            // synced; "not this" leaves them to adjust).
            let mut s = self.session(c)?;
            let state = match r.state.as_str() {
                "confirmed" | "rejected" => Some(r.state.clone()),
                "suggested" => None,
                x => {
                    return Err(ApiError::Invalid(format!(
                        "state '{x}': confirmed, rejected or suggested"
                    )));
                }
            };
            let label = match r.state.as_str() {
                "confirmed" => format!("Confirmed subtitles: {what}"),
                "rejected" => format!("Subtitles to adjust: {what}"),
                _ => format!("Back to suggested: subtitles {what}"),
            };
            let head = s.apply_labeled(
                Op::SetDecision {
                    track: r.track.clone(),
                    key: r.key.clone(),
                    state,
                },
                Actor::User,
                &label,
            )?;
            self.emit_head(head);
            return Ok(json!({ "key": r.key, "state": r.state, "label": label }));
        }
        let mut s = self.fit_session(Some(c), &r.ep, &Some(r.track.clone()))?;
        let track = r.track.clone();
        let (ops, label) = match r.state.as_str() {
            "confirmed" => (
                vec![Op::SetDecision {
                    track: track.clone(),
                    key: r.key.clone(),
                    state: Some("confirmed".into()),
                }],
                format!("Confirmed: {what}"),
            ),
            "rejected" => {
                let edl = s.edl()?.clone();
                let mut ops: Vec<Op> = ed::reject_ops(&edl, &r.key)
                    .map_err(ApiError::Invalid)?
                    .into_iter()
                    .map(|edit| Op::Edit {
                        edit,
                        track: Some(track.clone()),
                    })
                    .collect();
                ops.push(Op::SetDecision {
                    track: track.clone(),
                    key: r.key.clone(),
                    state: Some("rejected".into()),
                });
                (ops, format!("Not this: {what}"))
            }
            "suggested" => (
                vec![Op::SetDecision {
                    track: track.clone(),
                    key: r.key.clone(),
                    state: None,
                }],
                format!("Back to suggested: {what}"),
            ),
            "automatic" => {
                let reg = reg.as_ref().ok_or_else(|| {
                    ApiError::NotFound(format!("no decision {} in {}", r.key, r.track))
                })?;
                let f = s.fit()?.clone();
                let edl = s.edl()?.clone();
                let sug = f.suggested.as_ref().ok_or_else(|| {
                    ApiError::Invalid("no analysis edit list to go back to: run Sync".into())
                })?;
                let mut ops: Vec<Op> = ed::auto_ops(&edl, sug, reg.start, reg.end)
                    .map_err(ApiError::Invalid)?
                    .into_iter()
                    .map(|edit| Op::Edit {
                        edit,
                        track: Some(track.clone()),
                    })
                    .collect();
                ops.push(Op::SetDecision {
                    track: track.clone(),
                    key: r.key.clone(),
                    state: None,
                });
                (ops, format!("Back to automatic: {what}"))
            }
            x => {
                return Err(ApiError::Invalid(format!(
                    "state '{x}': confirmed, rejected, suggested or automatic"
                )));
            }
        };
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        Ok(json!({ "key": r.key, "state": r.state, "label": label }))
    }

    /// Accepts every open decision with its suggestion (review items with
    /// their recommended option) as one history node ("Accept all
    /// suggestions").
    pub fn decisions_confirm(&self, c: &Caller, r: &DecisionsConfirmReq) -> ApiResult<Value> {
        self.with_corpus(c, &None, || self.decisions_confirm_inner(c, r))
    }

    fn decisions_confirm_inner(&self, c: &Caller, r: &DecisionsConfirmReq) -> ApiResult<Value> {
        let mut s = self.session(c)?;
        let st = s.project.state().clone();
        // From the project state only: no lane audio is prepared.
        let v: Vec<Region> = st
            .active_fit_ids()
            .iter()
            .flat_map(|f| crate::steps::fit_decisions(&st, f))
            .collect();
        let mut ops = Vec::new();
        let mut reviewed = Vec::new();
        let needs_too = r.include_needs.unwrap_or(true);
        for x in v
            .iter()
            .filter(|x| ed::is_open(x))
            .filter(|x| needs_too || x.state.as_deref() != Some(ed::NEEDS))
        {
            let Some(fit) = &x.fit else { continue };
            if r.track.as_ref().is_some_and(|t| t != fit) {
                continue;
            }
            let key = x.key.clone().unwrap_or_default();
            if let Some(id) = key
                .strip_prefix("review:")
                .and_then(|i| i.parse::<u32>().ok())
            {
                if reviewed.contains(&(fit.clone(), id)) {
                    continue;
                }
                reviewed.push((fit.clone(), id));
                let item = st
                    .fits
                    .get(fit)
                    .and_then(|f| f.review.iter().find(|i| i.id == id));
                // A sync step: Accept all applies a jump's fix and leaves
                // wander and unsure stretches open.
                let def = match item {
                    Some(i) if i.kind == edl::ReviewKind::SyncStep => {
                        if i.option("shift").is_none() {
                            continue;
                        }
                        "shift".to_string()
                    }
                    Some(i) => i.default_option.clone(),
                    None => String::new(),
                };
                ops.push(Op::ResolveReview {
                    item: id,
                    option: def,
                    track: Some(fit.clone()),
                });
            } else {
                ops.push(Op::SetDecision {
                    track: fit.clone(),
                    key,
                    state: Some("confirmed".into()),
                });
            }
        }
        // Subtitle ad findings with their suggestion.
        if r.track.is_none() {
            let by = if c.actor == Actor::Mcp {
                "claude"
            } else {
                "user"
            };
            for (track, sa) in st.sub_ads.iter() {
                if !st.layout.iter().any(|t| &t.track == track) {
                    continue;
                }
                for f in &sa.scan.findings {
                    if sa.decisions.contains_key(&f.key) || (f.review && !needs_too) {
                        continue;
                    }
                    ops.push(Op::DecideSubAd {
                        track: track.clone(),
                        key: f.key.clone(),
                        action: Some(f.suggested.clone()),
                        by: by.into(),
                        not_ad: false,
                    });
                }
            }
        }
        if ops.is_empty() {
            return Ok(json!({ "confirmed": 0 }));
        }
        let n = ops.len();
        let label = format!("Accepted {n} suggestion{}", if n == 1 { "" } else { "s" });
        let head = s.apply_labeled(Op::Batch { ops }, Actor::User, &label)?;
        self.emit_head(head);
        Ok(json!({ "confirmed": n, "label": label }))
    }
}

/// "Ukrainian MVO (VoiceA)" → "MVO" for compact role tags.
fn short_name(n: &str) -> String {
    n.split_whitespace()
        .find(|w| ["DUB", "MVO", "DVO", "SVO"].contains(w))
        .map(str::to_string)
        .unwrap_or_else(|| n.to_string())
}

impl Api {
    /// One frame of the base video at output second `t` (plus the
    /// reference's container delay), as a JPEG data URL: the video preview
    /// when no player library is available.
    pub fn video_frame(&self, t: f64, width: u32) -> ApiResult<Value> {
        let s = Session::open(&self.path()?)?;
        let st = s.project.state();
        let base = st
            .base_source()
            .ok_or_else(|| ApiError::NotFound("no base video".into()))?
            .path
            .clone();
        let delay = st
            .fit_ids()
            .first()
            .and_then(|f| st.fits[f].analysis.as_ref())
            .map_or(0.0, |a| a.ref_container_delay_secs);
        let dir = s.cache.scratch_dir("frame")?;
        let out = dir.join("f.jpg");
        let r = s
            .tools
            .command(tools::ToolId::Ffmpeg)?
            .args(["-v", "error", "-ss"])
            // Half a millisecond early, six decimals: a frame's own
            // timestamp gives that frame.
            .arg(format!("{:.6}", (t + delay - 0.0005).max(0.0)))
            .arg("-i")
            .path_arg(&base)
            .args(["-frames:v", "1", "-vf"])
            .arg(format!("scale={}:-2", width.clamp(64, 1920)))
            .args(["-q:v", "5", "-y"])
            .path_arg(&out)
            .run();
        let bytes = std::fs::read(&out);
        let _ = std::fs::remove_dir_all(&dir);
        r.map_err(|e| ApiError::Failed(e.to_string()))?;
        let b = bytes?;
        Ok(json!({ "t": t, "src": format!("data:image/jpeg;base64,{}", ed::base64(&b)) }))
    }
}

/// An edit's cost in words: "+0.19 s", "−30.00 s", "+0 s".
fn cost_words(whole: bool, delta: Option<f64>) -> String {
    match (whole, delta) {
        (true, _) => "re-encoded once anyway".to_string(),
        (_, Some(d)) if d.abs() < 0.0005 => "+0 s".into(),
        (_, Some(d)) => format!("{}{:.2} s", if d > 0.0 { "+" } else { "−" }, d.abs()),
        _ => "cost unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fit analysed again with another mode or on another grid gets
    /// another key, so its lanes (the dub modelled or decoded, the result
    /// the player mixes) are prepared again; the same mode and rate keep
    /// the prepared lanes.
    #[test]
    fn prepared_lanes_follow_the_fits_mode_and_rate() {
        let same = Edl::new(48_000, 1536, 2);
        let mut retime = Edl::new(48_000, 1536, 2);
        retime.mode = Mode::Retime {
            num: 25_000,
            den: 23_976,
        };
        let mut variable = same.clone();
        variable.mode = Mode::Variable;
        let at_44k1 = Edl::new(44_100, 1024, 2);
        let k = |e: &Edl| prepared_key("1:1", e);
        assert_eq!(k(&same), k(&Edl::new(48_000, 1536, 2)));
        assert_ne!(k(&same), k(&retime));
        assert_ne!(k(&same), k(&variable));
        assert_ne!(k(&retime), k(&variable));
        assert_ne!(k(&same), k(&at_44k1));
        assert_ne!(k(&same), prepared_key("2:1", &same));
    }
}
