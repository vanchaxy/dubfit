//! Typed requests and responses of [`crate::Api`] (serde + JSON Schema, so
//! the MCP server exposes them as tool schemas as they are).
//!
//! `ep` (episode) is accepted by every per-episode call. A project is
//! one episode; with a season open `ep` (`S01E02`, `e02`, `2`) selects
//! that episode's project. Without a season it may be omitted, `"1"` or
//! `"e1"`.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Episode selector (an episode of the open season, or the project's own).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct EpReq {
    /// Episode id; omit for the project's episode.
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
}

/// Project settings. Unset fields keep their current value in
/// `project_settings_set`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SettingsReq {
    /// A folder with each tool in its upstream layout, used for tool
    /// overrides.
    #[serde(default)]
    pub video_tools: Option<PathBuf>,
    /// Bundled `tools\` folder.
    #[serde(default)]
    pub tools_dir: Option<PathBuf>,
    /// Bridges at joins (default: on for AAC).
    #[serde(default)]
    pub bridges: Option<bool>,
    /// Parallel patch encodes (default: half the cores).
    #[serde(default)]
    pub threads: Option<usize>,
    /// Encoder override: `qaac`, `deew`, `eac3to`, `fake` (the test
    /// stand-in), `fake:FILE`; `real` clears the override (the real encoder
    /// for each format).
    #[serde(default)]
    pub encoder: Option<String>,
    /// IMDb id (`tt1234567`) for the global tags.
    #[serde(default)]
    pub imdb: Option<String>,
    /// TMDB id (`N`, `movie/N` or `tv/N`).
    #[serde(default)]
    pub tmdb: Option<String>,
    /// TVDB id (`N`, `series/N` or `movies/N`).
    #[serde(default)]
    pub tvdb: Option<String>,
    /// Original language (ISO 639-2): default fit reference and layout order.
    #[serde(default)]
    pub original_lang: Option<String>,
    /// Whisper model for speech timelines (default `medium`).
    #[serde(default)]
    pub whisper_model: Option<String>,
    /// The base release is enough: Sources is done without other files.
    #[serde(default)]
    pub base_only: Option<bool>,
    /// Default release tag (optional); an empty string clears it.
    #[serde(default)]
    pub release_tag: Option<String>,
    /// The sync tolerance, ms (0–100): the largest sync error the
    /// release may have. New projects: 40 ms unless given.
    #[serde(default)]
    pub sync_tolerance_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectCreateReq {
    /// New project file (`Name.dubfit`).
    pub path: PathBuf,
    #[serde(default)]
    pub settings: SettingsReq,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectOpenReq {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectInfo {
    pub path: PathBuf,
    pub cache_dir: PathBuf,
    pub head: i64,
    pub settings: Value,
    pub sources: Option<Value>,
    pub analysed: bool,
    pub edl_items: usize,
    pub edl_mode: Option<String>,
    pub review_open: usize,
    pub rendered_output: Option<PathBuf>,
    /// Episode ids (one per project; a season holds several projects).
    pub episodes: Vec<String>,
    /// Fitted tracks (layout order first) and the default one.
    #[serde(default)]
    pub fits: Vec<String>,
    #[serde(default)]
    pub default_fit: Option<String>,
    #[serde(default)]
    pub layout_tracks: usize,
    /// A legacy project whose sources still need probing.
    #[serde(default)]
    pub legacy_pending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImportReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// The base video.
    pub base: PathBuf,
    /// Reference audio file (default: the base video).
    #[serde(default)]
    pub reference: Option<PathBuf>,
    /// Reference stream: language (`jpn`) or index; empty = first audio.
    #[serde(default)]
    pub ref_stream: String,
    /// The dub file.
    pub dub: PathBuf,
    /// Dub stream: language or index; empty = first audio.
    #[serde(default)]
    pub dub_stream: String,
    /// Subtitle files from the dub's source (kept for mux; optional).
    #[serde(default)]
    pub subs: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImportResp {
    pub lines: Vec<String>,
    pub sources: Value,
}

/// Which source: `base`, `reference`, `dub`, or a file path.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceReq {
    /// `base`, `reference`, `dub`, or a path.
    pub id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AnalyzeReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Confirm/override the retime ratio (`25025/24000`); required for a
    /// non-standard speed.
    #[serde(default)]
    pub ratio: Option<String>,
    /// Variable-speed maps: `auto` (default), `whole` (one
    /// whole-track encode) or `patches` (copy unit-speed segments, encode
    /// the resampled ones).
    #[serde(default)]
    pub speed_strategy: Option<String>,
    /// A small constant drift (≤ 100 ppm): `auto` (default: frame copy
    /// when it meets the sync limit, else the full retime), `frame_copy`
    /// or `retime`. Omitted: the fit's last choice.
    #[serde(default)]
    pub drift_plan: Option<String>,
    /// The project's sync tolerance, ms (0–100): the drift plan's limit,
    /// the predicted sync's and QC's. Recorded with the analysis. Alias:
    /// `sync_limit_ms`.
    #[serde(default)]
    pub sync_tolerance_ms: Option<f64>,
    /// Old name of `sync_tolerance_ms` (kept).
    #[serde(default)]
    pub sync_limit_ms: Option<f64>,
    /// Ad detection in the same job, right after the match (default
    /// true). False: the match and the edit list only.
    #[serde(default)]
    pub ads: Option<bool>,
    /// The LLM classifier for that ad detection (default true when one is
    /// set up; false: keywords only).
    #[serde(default)]
    pub llm: Option<bool>,
    /// Match against this base audio track instead: the fit's reference
    /// changes in the same history node as the analysis.
    #[serde(default)]
    pub reference: Option<String>,
    /// `"wide"`: the wider search for a dub the normal settings couldn't
    /// match (coarse threshold 13 bits, Stage B radius 6 s).
    #[serde(default)]
    pub search: Option<String>,
}

/// `sync_edit`: one hand change to a fit's sync.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SyncEditReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// `offset` (section at `section_at` to `offset`, or by `delta`),
    /// `boundary` (from `at` to `to`), `split` (at `at`), `point_add`
    /// (`base_t` ↔ `file_t`), `point_remove` (`id`) or `reset` (derive
    /// the edit list again without the hand changes; a job).
    pub op: String,
    /// Output (base) seconds inside the section to change.
    #[serde(default)]
    pub section_at: Option<f64>,
    /// The section's new offset, file − base seconds (positive: late).
    #[serde(default)]
    pub offset: Option<f64>,
    /// Or the change of its offset, seconds.
    #[serde(default)]
    pub delta: Option<f64>,
    /// `boundary` / `split`: output seconds.
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub to: Option<f64>,
    /// `point_add`: output (base) seconds and dub file seconds.
    #[serde(default)]
    pub base_t: Option<f64>,
    #[serde(default)]
    pub file_t: Option<f64>,
    /// `point_remove`: the point's id (`sync_edits`).
    #[serde(default)]
    pub id: Option<u32>,
    /// Only say what would change.
    #[serde(default)]
    pub preview: bool,
}

/// `sync_rematch`: run the match again on a range.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SyncRematchReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    /// Output (base) seconds.
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AnalysisGetReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Include the full MatchMap (segments, gaps, anchors).
    #[serde(default)]
    pub detail: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReviewItemReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Review item id (`review_list`).
    pub item: u32,
    /// Option to apply (`review_accept` only; default: the item's default).
    #[serde(default)]
    pub option: Option<String>,
    /// `review_accept` only: the same option for these items of other
    /// fits too, all in one history node (one decision in several dubs is
    /// one undo step).
    #[serde(default)]
    pub more: Option<Vec<ReviewRef>>,
    /// `review_accept` only: why (kept with the item; Keep as is of a sync
    /// step).
    #[serde(default)]
    pub reason: Option<String>,
}

/// A review item of a fit.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReviewRef {
    pub track: String,
    pub item: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReviewAdjustReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    pub item: u32,
    /// New start of the item's range, seconds of the output timeline.
    pub start: f64,
    /// New end, seconds.
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EdlApplyReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// `EdlOp`s (`{"op":"move_boundary","boundary":1,"delta":-1536}`,
    /// `set_gain`, `set_crossfade`, `insert_fill`, `insert_silence`,
    /// `split`, `slip`, `insert_mute`, `delete_range`, `set_speed`, `restore_dub`), applied as ONE history node.
    pub ops: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FillItemReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// EDL item index of a Fill.
    pub item: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FillSetReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    pub item: usize,
    /// Start gain per channel (dB); one value applies to all channels.
    #[serde(default)]
    pub gain_db: Option<Vec<f32>>,
    /// End gain (a linear ramp); default = start.
    #[serde(default)]
    pub end_db: Option<Vec<f32>>,
    /// Crossfade in (ms, 5–80).
    #[serde(default)]
    pub xfade_in_ms: Option<f32>,
    #[serde(default)]
    pub xfade_out_ms: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct FpsPlanReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// `N/D`; re-analyses with this ratio when it differs from the EDL's.
    #[serde(default)]
    pub ratio: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RenderAllReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// The fitted tracks to render; omit for every fitted track of the
    /// output.
    #[serde(default)]
    pub tracks: Option<Vec<String>>,
    /// Skip QC (default: run it).
    #[serde(default)]
    pub no_qc: bool,
    /// Skip the final sync analysis in QC.
    #[serde(default)]
    pub no_sync: bool,
    /// Accept each track's unconfirmed suggestions first.
    #[serde(default)]
    pub accept_suggestions: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RenderReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Output file (default `<project>.fitted.<ext>`).
    #[serde(default)]
    pub out: Option<PathBuf>,
    /// Skip QC (default: run it).
    #[serde(default)]
    pub no_qc: bool,
    /// Skip the final sync analysis in QC.
    #[serde(default)]
    pub no_sync: bool,
    /// Accept this track's unconfirmed suggestions first (one history
    /// node, as `decisions_confirm`); without it a render with unconfirmed
    /// suggestions is refused. Decisions that need a choice still block.
    #[serde(default)]
    pub accept_suggestions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderPlanResp {
    /// `same_fps` or `retime`.
    pub kind: String,
    /// Human-readable plan (units, encode budget, commands).
    pub describe: String,
    pub budget: Value,
    /// Reasons render would be refused now (open review items, missing
    /// tools).
    pub blocked: Vec<String>,
    pub plan: Value,
    /// A small constant drift: the frame-copy and full-retime plans with
    /// their numbers, the limit and the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct QcRunReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Checks to run; `sync` adds the (slower) full final-sync analysis.
    /// Empty = everything.
    #[serde(default)]
    pub checks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SubsShiftReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (`"<source>:<stream>"`); omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// Subtitle file from the dub's source (SRT/ASS/SUP).
    pub input: PathBuf,
    pub output: PathBuf,
    /// Container delay of the dub audio in the subtitles' file (ms;
    /// default: the analysed dub's).
    #[serde(default)]
    pub src_delay_ms: Option<f64>,
    /// Container delay the fitted audio is muxed with (ms; default: the
    /// reference's).
    #[serde(default)]
    pub out_delay_ms: Option<f64>,
}

/// Naming fields (pages/33, pages/40); unset ones are suggested from the
/// base file name, the base video and the best Ukrainian track.
pub use crate::release::NamingArgs as NamingReq;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub out_dir: Option<PathBuf>,
    #[serde(default)]
    pub naming: NamingReq,
    /// Base audio languages to keep (default: the reference's).
    #[serde(default)]
    pub keep_audio: Option<Vec<String>>,
    #[serde(default)]
    pub keep_base_ukr: bool,
    /// Drop the base's subtitle tracks.
    #[serde(default)]
    pub no_base_subs: bool,
    /// Take the dub file's subtitles, shifted along the EDL.
    #[serde(default)]
    pub dub_subs: bool,
    /// Already-shifted subtitle files (`subs_shift` output).
    #[serde(default)]
    pub extra_subs: Vec<crate::release::SubFile>,
    /// Mux although a fitted track's QC has a failing check: the reason
    /// is recorded in the mux report.
    #[serde(default)]
    pub qc_override: Option<String>,
    /// With a failing check and no `qc_override`, make the pending request
    /// anyway: the reason is then given with the approval (`approve
    /// {qc_override}`). Without it such a mux is refused.
    #[serde(default)]
    pub reason_at_approval: bool,
    /// Skip the post-mux sync check.
    #[serde(default)]
    pub no_sync: bool,
    /// Use the legacy single-dub mux builder instead of the output layout
    /// (implied by `keep_audio`, `keep_base_ukr`, `no_base_subs`,
    /// `dub_subs`, `extra_subs`).
    #[serde(default)]
    pub legacy: bool,
}

/// MediaInfo of the episode's muxed file, or of any file (a source).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MediaInfoReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// A file to read (default: the episode's muxed release file).
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Write `<file name>.mediainfo.txt` next to the muxed release file
    /// (only for the project's muxed file; never next to a source).
    #[serde(default)]
    pub save: bool,
}

/// Check existing MKV files against the utp rules without a project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReleaseCheckReq {
    /// The MKV files (a season's files together get the season checks).
    pub files: Vec<PathBuf>,
    /// The original language (ISO 639-2) when the tracks don't tell it.
    #[serde(default)]
    pub original_lang: Option<String>,
    /// The title with its punctuation, when the file name lost it.
    #[serde(default)]
    pub name: Option<String>,
    /// MediaInfo's summary, cross-checks and text per file (default true).
    #[serde(default = "yes")]
    pub mediainfo: bool,
}

/// Put a file into an episode's group by hand.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EpisodeAssignReq {
    /// The file (as listed in `season_info`: `unmatched` or an episode's files).
    pub file: PathBuf,
    /// The episode (`S01E02`, `e02`, `2`).
    pub ep: String,
    /// The group; default: the group whose files include it.
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NamingPreviewReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub naming: NamingReq,
    /// Base video (default: the project's).
    #[serde(default)]
    pub base: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NamingResp {
    pub release: String,
    pub file_name: String,
    pub mkv_title: String,
    pub track_titles: Vec<String>,
    pub name_errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RevertReq {
    /// History node to set HEAD to.
    #[serde(default)]
    pub node: Option<i64>,
    /// Or a whole batch (e.g. an MCP session's): HEAD goes to the parent
    /// of the batch's first node.
    #[serde(default)]
    pub batch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LabelReq {
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct BatchBeginReq {
    /// Optional label; the batch id is generated.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HeadResp {
    pub head: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobReq {
    pub id: i64,
    /// `job_status`: wait up to this many seconds for the job to finish.
    #[serde(default)]
    pub wait_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobLogReq {
    pub id: i64,
    /// Keep only the last N output lines of each run.
    #[serde(default)]
    pub tail: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct LogRecentReq {
    /// How many lines (default 200, at most 2000).
    #[serde(default)]
    pub lines: Option<usize>,
    /// `error`, `warn`, `info`, `debug`, `trace`: that level and above.
    #[serde(default)]
    pub level: Option<String>,
    /// An area: tools, tasks (jobs), mcp, playback, project, interface.
    #[serde(default)]
    pub area: Option<String>,
    /// Case-insensitive text in the message.
    #[serde(default)]
    pub search: Option<String>,
    /// Lines of this job only.
    #[serde(default)]
    pub job: Option<i64>,
    /// Lines after this sequence number (poll with the last `last_seq`).
    #[serde(default)]
    pub after: Option<u64>,
}

impl LogRecentReq {
    pub fn filter(&self) -> Result<applog::Filter, crate::ApiError> {
        let level = match self.level.as_deref().filter(|l| !l.is_empty()) {
            None => None,
            Some(l) => Some(applog::Level::parse(l).ok_or_else(|| {
                crate::ApiError::Invalid(format!("level '{l}': error, warn, info, debug or trace"))
            })?),
        };
        Ok(applog::Filter {
            level,
            areas: self
                .area
                .iter()
                .filter(|a| !a.is_empty())
                .cloned()
                .collect(),
            search: self.search.clone(),
            job: self.job,
            after: self.after,
            limit: self.lines.unwrap_or(200).clamp(1, 2000),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SessionLogReq {
    /// A session id (default: the calling session).
    #[serde(default)]
    pub session: Option<String>,
    /// List the sessions instead of calls.
    #[serde(default)]
    pub sessions: Option<bool>,
    /// The newest N calls (default 500).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IdReq {
    pub id: u64,
}

/// `approve`: the request, and for a mux with a failing check the reason
/// to mux anyway.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ApproveReq {
    pub id: u64,
    /// The reason to mux although a check failed (a mux request only;
    /// recorded like `mux {qc_override}`).
    #[serde(default)]
    pub qc_override: Option<String>,
}

/// A long operation started as a job.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobStarted {
    pub job_id: i64,
    pub kind: String,
    pub message: String,
}

/// Result of a gated operation.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GateOutcome {
    /// Waiting for `approve(approval_id)`.
    PendingApproval {
        approval_id: u64,
        kinds: Vec<crate::approval::GateKind>,
        summary: String,
    },
    /// Approved and started as a job.
    Started {
        job_id: i64,
        kind: String,
    },
    /// Approved and done at once (small operations).
    Done {
        result: Value,
    },
    Denied {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlayerSeekReq {
    /// Seconds on the output timeline.
    pub t: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlayerPlayReq {
    /// Tracks: `dub`, `ref`, `out`, `video`, `ab`, `echo`.
    #[serde(default)]
    pub tracks: Vec<String>,
    #[serde(default)]
    pub from: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlayerMarkReq {
    pub t: f64,
    pub note: String,
}

// ------------------------------------------------------- season, ads, provenance

/// A season source group: the base videos, or any extra files (a release,
/// raw dubs, subtitles), as a folder and/or a file list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct GroupReq {
    pub name: String,
    /// `base` (one video per episode) or `extra` (default).
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub dir: Option<PathBuf>,
    #[serde(default)]
    pub files: Vec<PathBuf>,
    /// Only files whose name contains this (case-insensitive).
    #[serde(default)]
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SeasonCreateReq {
    /// The season file (`….dubseason`); episode projects go next to it in
    /// `<name>.episodes/`.
    pub path: PathBuf,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub settings: SettingsReq,
    /// Source groups (more with `season_add_group`).
    #[serde(default)]
    pub groups: Vec<GroupReq>,
    /// Match episodes right away.
    #[serde(default)]
    pub match_now: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SeasonOpenReq {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct EpisodeMatchReq {
    /// Groups to add (or replace, by name) before matching.
    #[serde(default)]
    pub groups: Vec<GroupReq>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct EpisodeSelectReq {
    /// `S01E02`, `e02` or `2`.
    pub ep: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TemplateCreateReq {
    /// The finished episode to learn from (`S01E01`).
    pub from_ep: String,
    /// Full per-episode ad detection when applying (whisper + classifier +
    /// residual; default true). `false` = template signatures only.
    #[serde(default)]
    pub detect_ads: Option<bool>,
    /// Anime with a MAL id (self-promo is only "not recommended").
    #[serde(default)]
    pub anime_mal: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TemplateApplyReq {
    /// Episodes (empty = every episode except the template's own).
    #[serde(default)]
    pub eps: Vec<String>,
    /// Template version (default: the active one).
    #[serde(default)]
    pub version: Option<u32>,
    /// Re-apply to rendered episodes too.
    #[serde(default)]
    pub force: bool,
    /// Override the template's ad profile.
    #[serde(default)]
    pub detect_ads: Option<bool>,
    /// Layout only (no analysis).
    #[serde(default)]
    pub layout_only: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TemplateGetReq {
    #[serde(default)]
    pub version: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AdsDetectReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    /// Whisper transcripts of the candidate spans (default true).
    #[serde(default)]
    pub transcribe: Option<bool>,
    /// Detector 4: voice where the original has no speech (default true).
    #[serde(default)]
    pub residual: Option<bool>,
    /// Use the reference's whisper speech timeline (default true).
    #[serde(default)]
    pub reference_vad: Option<bool>,
    /// Transcribe the whole dub (default true; false: the start/end
    /// windows and candidate spans only).
    #[serde(default)]
    pub whole_track: Option<bool>,
    /// Whisper model (default `large-v3`).
    #[serde(default)]
    pub model: Option<String>,
    /// Add `--ff_vocal_extract mdx_kim2 --vad_method
    /// pyannote_v3 --sentence` (their models download on first use).
    #[serde(default)]
    pub design_flags: bool,
    #[serde(default)]
    pub anime_mal: bool,
    /// Search the season template's signatures (default true in a season).
    #[serde(default)]
    pub signatures: Option<bool>,
    /// The in-app LLM classifier: `false` skips it for this run;
    /// default (or `true`): the app setting (Settings → Defaults → Ad
    /// classifier; it cannot be turned on from here).
    #[serde(default)]
    pub llm: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AdsTranscribeReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    /// Dub stream-time ranges `[start, end]` in seconds (default: the
    /// first 90 s and the last 150 s).
    #[serde(default)]
    pub ranges: Vec<(f64, f64)>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AdsLabelReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    /// Candidate id (`ads_candidates`).
    pub item: u32,
    /// `ad.txt` category (`sponsor_ad`, `voiceover_credit`, …, `none`).
    #[serde(default)]
    pub category: Option<String>,
    /// `mute`, `keep` or `cut`; default from the utp §3.3 policy for the
    /// category.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Marks an output range of a fit as an ad by hand (`ads_mark`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AdsMarkReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track (default: the default fit).
    #[serde(default)]
    pub track: Option<String>,
    /// Output seconds.
    pub start: f64,
    pub end: f64,
    /// `ad.txt` category (`sponsor_ad`, `self_promo`, …; not `none`).
    pub category: String,
    /// `mute` (default from the utp §3.3 policy) or `keep`.
    #[serde(default)]
    pub action: Option<String>,
}

/// Marks a transcript stretch as recognition noise by hand, or not
/// (`ads_noise`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AdsNoiseReq {
    #[serde(default)]
    pub ep: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    /// Dub (file) seconds of the line (the Text tab's `dub_start` /
    /// `dub_end`).
    pub dub_start: f64,
    pub dub_end: f64,
    /// true: recognition noise (default); false: real speech again.
    #[serde(default = "yes")]
    pub noise: bool,
}

/// Keeps a review item apart from its Check moment, or groups it again
/// (`moment_apart`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MomentApartReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// The fitted track of the item.
    pub track: String,
    /// The review item's id or the decision key (as Check's moments use).
    pub key: String,
    /// true: decided apart (default); false: back in its moment.
    #[serde(default = "yes")]
    pub apart: bool,
}

// ------------------------------------------------------------------ GUI

/// Sets (or clears, with no `path`) one tool's override path
/// (Settings → Tools). Recorded in history as a settings change.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolOverrideReq {
    /// Tool name: `ffmpeg`, `ffprobe`, `eac3to`, `mkvmerge`, `mkvextract`,
    /// `mkvpropedit`, `mediainfo`, `deew`, `dee`, `dee_shim`, `libmpv`,
    /// `qaac`, `whisper`.
    pub tool: String,
    /// Executable (or folder holding it); omit to reset to the bundled copy.
    #[serde(default)]
    pub path: Option<PathBuf>,
}

/// One tool's resolution and health (Settings → Tools).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolRow {
    pub tool: String,
    /// Package folder under `tools\` (and `tools.lock.toml` entry).
    pub package: String,
    /// `required` or `optional`.
    pub requirement: String,
    /// `ok`, `outdated`, `missing`, `broken` or `partial`.
    pub status: String,
    /// `override` or `bundled`.
    pub origin: Option<String>,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub banner: Option<String>,
    pub pinned_version: Option<String>,
    /// `(level, text)`: version caveats from the guides.
    pub caveats: Vec<(String, String)>,
    /// The override set in the project settings, if any.
    pub override_path: Option<PathBuf>,
}

/// One download-table package (`tools.lock.toml`): where it comes from,
/// how it is verified, what is installed and how the last install went.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolPackage {
    pub name: String,
    pub version: String,
    pub url: String,
    pub homepage: String,
    pub size: Option<u64>,
    pub license: String,
    pub sha256: String,
    pub sha256_source: Option<String>,
    /// SHA-1 from upstream (when that is all it publishes).
    #[serde(default)]
    pub sha1: String,
    /// `sha256`, `sha1` or `size`; none = not one click.
    #[serde(default)]
    pub verification: Option<String>,
    /// Downloadable and verifiable: one click installs it.
    pub installable: bool,
    /// Why it cannot be downloaded (user-supplied, no URL, no verification).
    pub not_installable: Option<String>,
    pub optional: bool,
    pub notes: Option<String>,
    /// The page where the user gets a package the app can't download.
    #[serde(default)]
    pub download_page: Option<String>,
    /// What the user does with it.
    #[serde(default)]
    pub instructions: Option<String>,
    /// `owner/repo`: the update check reads its latest release.
    #[serde(default)]
    pub github: Option<String>,
    /// The receipt of the install in `tools\<name>\`, if the app made it.
    #[serde(default)]
    pub installed: Option<ToolReceipt>,
    /// This session's last install of the package.
    #[serde(default)]
    pub last: Option<ToolOutcome>,
    /// The last update check's answer for it.
    #[serde(default)]
    pub update: Option<ToolUpdate>,
    /// qaac: Apple's installer that "Get Apple DLLs" downloads.
    #[serde(default)]
    pub apple_dlls: Option<ToolAppleInstaller>,
}

/// Apple's iTunes installer qaac's CoreAudio DLLs are taken from: its
/// unversioned link, so nothing is pinned (checked by its length and
/// structure; every URL on the way must be https on `host`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolAppleInstaller {
    pub url: String,
    pub host: String,
    /// What the last Get Apple DLLs wrote (`QTfiles64\dubfit-apple.json`).
    #[serde(default)]
    pub installed: Option<ToolAppleReceipt>,
}

/// The receipt of Get Apple DLLs: what was downloaded (for information).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolAppleReceipt {
    pub itunes_version: Option<String>,
    /// The final URL after redirects.
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub dlls: Vec<String>,
    pub installed_at: i64,
}

/// What an install wrote into `tools\<name>\dubfit-install.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolReceipt {
    pub version: String,
    /// The URL, or `file:<name>` for a file the user picked.
    pub source: String,
    /// `sha256`, `sha1`, `size` or `file`.
    pub verified: String,
    pub size: u64,
    pub sha256: String,
    /// Unix seconds.
    pub installed_at: i64,
}

/// How an install of a package ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolOutcome {
    /// `installed`, `failed`, `mismatch` (checksum or size), `network`
    /// (connection cut, HTTP error) or `cancelled`.
    pub state: String,
    pub message: String,
    pub version: Option<String>,
    /// Unix seconds.
    pub ts: i64,
    pub job_id: Option<i64>,
}

/// One package's update check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolUpdate {
    pub current: String,
    pub latest: Option<String>,
    pub newer: bool,
    pub published: Option<String>,
    /// The release notes, cut to 600 characters.
    pub notes: Option<String>,
    pub url: Option<String>,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// Newer, with a SHA-256 published for the file.
    pub installable: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolsStatus {
    /// The bundled `tools\` folder.
    pub tools_dir: PathBuf,
    pub tools: Vec<ToolRow>,
    pub packages: Vec<ToolPackage>,
    /// Required tools that are missing or broken.
    pub blocking: Vec<String>,
    /// The tool override folder of the project settings.
    pub video_tools: Option<PathBuf>,
}

/// Installs packages of the download table as one job (the user only).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ToolInstallReq {
    /// One package (kept for older callers).
    #[serde(default)]
    pub package: String,
    /// Several packages, installed one after the other.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Install the version found by the last update check.
    #[serde(default)]
    pub update: bool,
    /// Install this local archive or executable (one package).
    #[serde(default)]
    pub from_file: Option<PathBuf>,
    /// Package `qaac` only: download Apple's installer and put the
    /// CoreAudio DLLs from it into `tools\qaac\QTfiles64\`.
    #[serde(default)]
    pub apple_dlls: bool,
    /// After the packages, also get Apple's DLLs for qaac in the same job
    /// (the first-run dialog's one approval).
    #[serde(default)]
    pub then_apple_dlls: bool,
}

impl ToolInstallReq {
    /// `package` and `packages` together, in order, without repeats.
    pub fn all(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for p in std::iter::once(&self.package).chain(&self.packages) {
            if !p.is_empty() && !v.contains(p) {
                v.push(p.clone());
            }
        }
        v
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MarkerReq {
    /// Seconds on the output timeline.
    pub t: f64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MarkerIdReq {
    pub id: u32,
}

/// One decoded track of the editor (48 kHz preview PCM in the cache).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorTrack {
    pub label: String,
    /// f32 RF64 preview PCM.
    pub pcm: PathBuf,
    /// Peak pyramid (`pcm::PeakPyramid`) of `pcm`.
    pub peaks: PathBuf,
    /// Stream samples the decoder dropped at the head (decoded index =
    /// stream sample − lead).
    pub lead: i64,
    pub rate: u32,
    pub channels: usize,
    pub frames: u64,
}

/// What the waveform editor needs: decoded tracks, the EDL,
/// review ranges, markers, the base video and its timing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorView {
    pub head: i64,
    pub edl: Value,
    pub reference: EditorTrack,
    /// The dub as the EDL addresses it (retimed in retime mode).
    pub dub: EditorTrack,
    pub base_video: PathBuf,
    /// Video fps as `(num, den)`.
    pub video_fps: Option<(i64, i64)>,
    /// Output second `t` is video time `t + ref_container_delay_secs`.
    pub ref_container_delay_secs: f64,
    pub review: Value,
    pub markers: Vec<project::Marker>,
    /// The fitted track shown.
    #[serde(default)]
    pub track: String,
    /// Every fitted track's EDL (one lane each; the shown one included).
    #[serde(default)]
    pub fit_lanes: Vec<FitLane>,
    /// Subtitle tracks of the layout: cues in output seconds (after their
    /// sync map; container time minus the reference delay).
    #[serde(default)]
    pub cue_lanes: Vec<CueLane>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FitLane {
    pub track: String,
    pub label: String,
    pub edl: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CueLane {
    pub track: String,
    pub label: String,
    pub cues: Vec<(f64, f64)>,
}

// ------------------------------------------------------------ pool, layout, sub-sync

/// Adds a file to the track pool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceAddReq {
    /// The file (mkv, raw audio, raw subtitles). The first source is the base.
    pub path: PathBuf,
    /// Tick its default tracks (base: video, original audio, subtitles;
    /// others: audio fitted, subtitles synced) and auto-arrange. Default true.
    #[serde(default = "yes")]
    pub auto_include: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceIdReq {
    /// Source id (`pool_list`).
    pub id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceRelinkReq {
    /// Source id (`pool_list`; a moved file shows `missing: true`).
    pub id: u32,
    /// The file's new path.
    pub path: String,
}

/// One pool track.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TrackReq {
    /// Track id `"<source>:<stream>"` (`pool_list`).
    pub track: String,
}

/// Output-track properties to change (unset = unchanged; an empty string
/// clears a text field).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TrackPropsReq {
    #[serde(default)]
    pub lang: Option<String>,
    /// Explicit title; "" = automatic (pages/40 from the rendered stream).
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub default: Option<bool>,
    #[serde(default)]
    pub forced: Option<bool>,
    #[serde(default)]
    pub commentary: Option<bool>,
    /// DUB / MVO / DVO / SVO.
    #[serde(default)]
    pub vo_type: Option<String>,
    /// Title "source" field (TV channel, service, author).
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub studio: Option<String>,
    /// Subtitles: Full / Forced / SDH.
    #[serde(default)]
    pub sub_kind: Option<String>,
    #[serde(default)]
    pub translator: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct LayoutIncludeReq {
    pub track: String,
    /// `pass_through`, `fit`, `sub_sync` (default by source and kind).
    #[serde(default)]
    pub treatment: Option<String>,
    /// Position in the layout (default: the end).
    #[serde(default)]
    pub at: Option<usize>,
    /// Reference track of a fitted track (default: the base's original audio).
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub props: TrackPropsReq,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutMoveReq {
    pub track: String,
    /// New position (0 = first).
    pub to: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutOrderReq {
    /// The layout's tracks in the new order (a permutation of the current).
    pub tracks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutPropsReq {
    pub track: String,
    pub props: TrackPropsReq,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutTreatmentReq {
    pub track: String,
    /// `pass_through`, `fit`, `sub_sync`, or `derived` (with `from`, `codec`).
    pub treatment: String,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub codec: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutReferenceReq {
    /// The fitted track.
    pub track: String,
    /// Its new reference (e.g. an English base track, or another fitted dub).
    pub reference: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LayoutChaptersReq {
    /// `base`, `none`, or a source id.
    pub from: String,
}

/// A subtitle sync method.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SubSyncReq {
    pub track: String,
    /// `auto`, `pass_through`, `follow`, `follow_speech`, `base_subs`,
    /// `speech`, `manual` (default: the track's current method).
    #[serde(default)]
    pub method: Option<String>,
    /// `follow` / `follow_speech`: the fitted audio track to link to (any
    /// file); `base_subs`: a base subtitle track; `speech`: the audio track
    /// (default: the base original audio).
    #[serde(default)]
    pub reference: Option<String>,
    /// `manual`: offset (ms) and ratio `N/D`.
    #[serde(default)]
    pub offset_ms: Option<f64>,
    #[serde(default)]
    pub ratio: Option<String>,
}

/// A hand edit of a subtitle track's timing (`subtitle_edit`). Times are
/// timeline seconds (as the editor and `subtitle_cues` rows show them).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SubEditReq {
    pub track: String,
    /// `shift` (all, or cues starting in `from`..`to`), `section` (cues
    /// starting in `from`..`to`), `move_cue` (`cue` by `delta`), `drop_cue`,
    /// `two_point` (`a_cue` belongs at `a_at`, `b_cue` at `b_at`: one
    /// offset and one stretch), `clear` (remove the track's hand edits),
    /// `text` (`cue` gets `text`, its tags kept), `original` (`cue`
    /// back to its original text), `delete` (`cue` or `cues` deleted from
    /// the output, kept by cue), `restore` (deleted cues back).
    pub action: String,
    /// Seconds to move (shift, section, move_cue).
    #[serde(default)]
    pub delta: Option<f64>,
    #[serde(default)]
    pub from: Option<f64>,
    #[serde(default)]
    pub to: Option<f64>,
    /// Cue number as `subtitle_cues` lists it (1-based, file order).
    #[serde(default)]
    pub cue: Option<usize>,
    /// `delete` / `restore`: several cues of the track (with or instead of
    /// `cue`), as one history node.
    #[serde(default)]
    pub cues: Option<Vec<usize>>,
    #[serde(default)]
    pub a_cue: Option<usize>,
    #[serde(default)]
    pub a_at: Option<f64>,
    #[serde(default)]
    pub b_cue: Option<usize>,
    #[serde(default)]
    pub b_at: Option<f64>,
    /// `text`: what the cue should read, lines separated by `\n`
    /// (override tags are kept where they were; don't type them).
    #[serde(default)]
    pub text: Option<String>,
    /// Only say what it would do (the confirm state); nothing is recorded.
    #[serde(default)]
    pub preview: bool,
}

/// The pitch of a selection for a speed change (`speed_pitch`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SpeedPitchReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted track; omit for the default fit.
    #[serde(default)]
    pub track: Option<String>,
    /// The selection, timeline seconds.
    pub start: f64,
    #[serde(default)]
    pub end: Option<f64>,
    /// Output / dub duration (as `edit_range` speed takes it: 1.0427 for
    /// 25 → 23.976), or `from_fps` and `to_fps`.
    #[serde(default)]
    pub ratio: Option<f64>,
    #[serde(default)]
    pub from_fps: Option<f64>,
    #[serde(default)]
    pub to_fps: Option<f64>,
    /// Also return the match picture (the base and the dub three ways on
    /// one spectrogram grid, base64 bytes).
    #[serde(default)]
    pub picture: Option<bool>,
}

/// Measures missing audio bitrates (`bitrates_measure`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct BitratesReq {
    /// Episode id; omit for the project's episode.
    #[serde(default)]
    pub ep: Option<String>,
    /// Pool audio tracks; omit for every output audio track with no bitrate.
    #[serde(default)]
    pub tracks: Option<Vec<String>>,
}

/// Runs the reference check (`reference_check`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReferenceCheckReq {
    /// Episode id; omit for the project's episode.
    #[serde(default)]
    pub ep: Option<String>,
    /// Fitted tracks to check (again); omit for every fit not checked yet.
    #[serde(default)]
    pub tracks: Option<Vec<String>>,
}

/// Sets a track's role (`track_role_set`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TrackRoleReq {
    /// Track id `"<source>:<stream>"` (`track_roles`, `pool_list`).
    pub track: String,
    /// `reference_keep`, `reference`, `keep`, `fit`, `sync`, `compatibility`
    /// or `drop`.
    pub role: String,
    /// For `fit`: the sync reference (default: the fit's current one, else
    /// the base's original-language audio).
    #[serde(default)]
    pub reference: Option<String>,
}

/// Confirms suggestions (`suggestions_confirm`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SuggestionsConfirmReq {
    /// The tracks to confirm; absent = every track ("Confirm roles").
    #[serde(default)]
    pub tracks: Option<Vec<String>>,
    /// Only these fields (`role`, `reference`, `lang`, `vo_type`,
    /// `source_label`, `studio`, `sub_kind`); absent = all.
    #[serde(default)]
    pub fields: Option<Vec<String>>,
}

/// A cover slot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxCoverReq {
    /// `portrait` (cover.jpg) or `landscape` (cover_land.jpg).
    pub slot: String,
    /// `file` (+ `path`), `base` (+ `attachment`), `frame` (+ `at`),
    /// `none` (remove) or `default` (the base's own cover, kept by default).
    pub from: String,
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// The base's attachment id (`mux_extras` lists `base_images`).
    #[serde(default)]
    pub attachment: Option<u32>,
    /// Seconds into the base video.
    #[serde(default)]
    pub at: Option<f64>,
}

/// A cover slot's image.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxCoverImageReq {
    #[serde(default)]
    pub ep: Option<String>,
    /// `portrait` or `landscape`.
    pub slot: String,
}

/// An edit of the chapter list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxChaptersReq {
    /// `add` (at, name, name_uk, snap), `remove` (n), `set` (n; name,
    /// name_uk, at, snap), `import` (path: OGM or XML), `export` (path,
    /// format ogm|xml, overwrite), `reset` (back to the source's
    /// chapters), `snap_all` (every chapter not on a scene start moved to
    /// the first frame of its nearest scene within 2 s), `threshold`
    /// (threshold: the scene threshold, 0.05–0.95).
    pub op: String,
    /// The chapter's number (1-based, as listed).
    #[serde(default)]
    pub n: Option<usize>,
    /// Seconds.
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub name: Option<String>,
    /// The Ukrainian name, as typed by the user (empty clears it). Never
    /// make one up.
    #[serde(default)]
    pub name_uk: Option<String>,
    /// `auto` (default: the first frame of a scene within 2 s, else the
    /// nearest I-frame within 5 s), `scene` (the first frame of the
    /// nearest scene within 2 s), `keyframe` (the nearest I-frame within
    /// 5 s) or `none`.
    #[serde(default)]
    pub snap: Option<String>,
    /// The scene threshold (op `threshold`).
    #[serde(default)]
    pub threshold: Option<f64>,
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// `ogm` or `xml` (export; default from the extension).
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
}

/// The base video's frames around a time.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct VideoFramesReq {
    /// Video seconds (the base video's own timestamps).
    pub t: f64,
    /// Frames before the one `t` falls in (default 2, at most 48).
    #[serde(default)]
    pub before: Option<usize>,
    /// Frames after it (default 3, at most 48).
    #[serde(default)]
    pub after: Option<usize>,
    /// Thumbnail width in pixels (default 160).
    #[serde(default)]
    pub width: Option<u32>,
    /// JPEG data URLs of the frames (decodes; at most 16 frames).
    #[serde(default)]
    pub thumbs: bool,
    /// Widen the range to include the nearest scene start within 2 s,
    /// and mark scene starts (decodes once, cached).
    #[serde(default)]
    pub around_scene: bool,
}

/// A tag or attachment edit.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxTagsReq {
    /// `keep`, `strip`, `edit`, `add`, `remove` (one of ours),
    /// `strip_junk` (with `preview: true` only lists), `keep_attachment`,
    /// `strip_attachment` (id).
    pub op: String,
    /// `global` or an output track id (`"<source>:<stream>"`).
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    /// A base attachment id.
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub preview: bool,
}

/// A font file added or removed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MuxFontsReq {
    /// `add` or `remove`.
    pub op: String,
    pub path: PathBuf,
}
