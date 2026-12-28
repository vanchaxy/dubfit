//! The MCP handler: tools and resources over [`Api`].

use std::sync::{Arc, Mutex};

use dubfit_core::api::{
    DecisionNextReq, DecisionReq, DecisionsConfirmReq, EditorReq, JoinSmoothReq, PeaksReq,
    QcKeepReq, SpectroPairReq, SpectroReq, SubAdDecideReq, SubAdsDetectReq, SubAdsReq,
};
use dubfit_core::editor::EditReq;
use dubfit_core::types::*;
use dubfit_core::{Api, ApiError, ApiResult, Caller};
use rmcp::handler::server::common::schema_for_type;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The `ad.txt` classifier prompt (`crates/ads/assets/ad.txt`).
pub const AD_PROMPT: &str = dubfit_core::AD_PROMPT;

/// No arguments.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Empty {}

fn parse<T: DeserializeOwned>(args: Value) -> ApiResult<T> {
    serde_json::from_value(args).map_err(|e| ApiError::Invalid(format!("bad arguments: {e}")))
}

macro_rules! tool_table {
    ($( $name:literal ($req:ty) $desc:literal => |$api:ident, $c:ident, $r:ident| $call:expr; )*) => {
        /// Every tool with its input schema.
        pub fn tools() -> Vec<Tool> {
            vec![$( Tool::new($name, $desc, schema_for_type::<$req>()) ),*]
        }

        /// Runs tool `name`; `None` for an unknown tool.
        pub fn dispatch(api: &Api, caller: &mut Caller, name: &str, args: Value)
            -> Option<ApiResult<Value>>
        {
            match name {
                $( $name => Some((|| -> ApiResult<Value> {
                    #[allow(unused_variables, reason = "not every tool body uses every binding")]
                    let $r: $req = parse(args)?;
                    #[allow(unused_variables, reason = "not every tool body uses every binding")]
                    let $api = api;
                    #[allow(unused_variables, reason = "not every tool body uses every binding")]
                    let $c = &mut *caller;
                    #[allow(clippy::unit_arg, reason = "tools that return () reply with JSON null")]
                    Ok(serde_json::to_value($call)?)
                })()), )*
                _ => None,
            }
        }
    };
}

tool_table! {
    // project
    "project_create" (ProjectCreateReq) "Create a project file (Name.dubfit) and make it the current project." => |a, c, r| a.project_create(c, &r)?;
    "project_open" (ProjectOpenReq) "Open an existing project file and make it current." => |a, c, r| a.project_open(&r)?;
    "project_info" (Empty) "Current project: settings, sources, the state of its analysis, edit list and review, last render." => |a, c, r| a.project_info()?;
    "project_settings_set" (SettingsReq) "Change project settings (unset fields keep their value), incl. IMDB/TMDB/TVDB ids for global tags and `sync_tolerance_ms` (0-100: the sync tolerance of the drift plan, the predicted sync and QC; a new value re-judges the stored predictions in the same node)." => |a, c, r| a.project_settings_set(c, &r)?;
    "tools_health" (Empty) "External tools health report (paths, versions, caveats, blocking)." => |a, c, r| a.tools_health()?;
    // sources
    "sources_import" (ImportReq) "Set the base video, reference audio (default: a track of the base) and dub; probes them." => |a, c, r| a.sources_import(c, &r)?;
    "source_probe" (SourceReq) "Probe a source (`base`, `reference`, `dub` or a path): container, streams, delays." => |a, c, r| a.source_probe(&r)?;
    "episode_match" (EpisodeMatchReq) "Season: match every group's files to episodes (SxxEyy in the file or folder name, then duration, then a chromaprint similarity of the first 5 minutes); ambiguities are listed. Optionally adds groups first." => |a, c, r| a.episode_match(&r)?;
    "episode_set_roles" (ImportReq) "Set an episode's base/reference/dub/subs (same as sources_import for the single episode)." => |a, c, r| a.sources_import(c, &r)?;
    // pool and layout
    "pool_list" (Empty) "Track pool: every source (base first) and stream, with track ids '<source>:<stream>', and whether/how each is in the output." => |a, c, r| a.pool_list()?;
    "source_add" (SourceAddReq) "Add a file (release mkv, raw audio, raw subtitles) to the pool; auto_include ticks its default tracks (other audio = fitted, other subtitles = synced) and auto-arranges." => |a, c, r| a.source_add(c, &r)?;
    "source_remove" (SourceIdReq) "Remove a source with its layout tracks, fits and subtitle syncs." => |a, c, r| a.source_remove(c, &r)?;
    "source_relink" (SourceRelinkReq) "A moved source found again: its new path (the file must have the same streams and duration). Its tracks, fits and decisions stay; pool_list shows `missing: true` for a moved file." => |a, c, r| a.source_relink(c, &r)?;
    "base_set" (SourceIdReq) "Make a source the base (its video is the output timeline)." => |a, c, r| a.base_set(c, &r)?;
    "track_roles" (Empty) "Track roles screen: every pool track (grouped by file, base first) with its role (reference_keep, reference, keep, fit, sync, compatibility, drop) and the roles it may take, name, language, type, source, studio, flags, output position, title preview, suggested values with their reasons, values that still need a choice, and the layout warnings with the action (tool + args) that fixes each." => |a, c, r| a.track_roles()?;
    "bitrates_measure" (BitratesReq) "JOB: measure the bitrate of audio tracks whose file has no bitrate tag (size of the demuxed stream / duration) and record it, so their utp titles get the bitrate; default: every output audio track without one (the Track roles screen starts it by itself)." => |a, c, r| a.bitrates_measure(c, &r)?;
    "reference_check" (ReferenceCheckReq) "JOB: how closely each fitted track matches each of the base's non-Ukrainian audio tracks (median GCC-PHAT match on aligned chunks); the best one is shown next to the fit's reference (track_roles `best_base`). Changes nothing — set a reference with layout_reference. It does not tell which voices are under a voice-over. Default: every fit not checked yet (the Track roles screen starts it by itself)." => |a, c, r| a.reference_check(c, &r)?;
    "track_role_set" (TrackRoleReq) "Give a track a role (one history node): keep, fit (audio; optional reference), sync (subtitles), drop, reference_keep / reference (for a track fits use as their reference), compatibility (adds the copy of a fitted TrueHD/DTS track). A track entering the output is placed by the utp rules; fit work is kept." => |a, c, r| a.track_role_set(c, &r)?;
    "suggestions_confirm" (SuggestionsConfirmReq) "Confirm guessed values: of the given tracks (and fields), or all of them (Confirm roles). One history node; undo brings the suggestions back." => |a, c, r| a.suggestions_confirm(c, &r)?;
    "workflow_status" (Empty) "The guided workflow's seven steps (base, sources, roles, analyze, review, render, mux): state (not_started, in_progress, needs_you, blocked, done, needs_rerun), one line of text, count or progress, and the current step." => |a, c, r| a.workflow_status()?;
    "layout_get" (Empty) "The output layout in order: treatment, language, title, flags, fit/sub-sync state, chapters, layout warnings." => |a, c, r| a.layout_get()?;
    "layout_include" (LayoutIncludeReq) "Tick a pool track into the output with its treatment: keep as is, fit to the sync reference (with `reference`), or sync subtitles (the `treatment` values are in its schema; default by source and kind)." => |a, c, r| a.layout_include(c, &r)?;
    "layout_exclude" (TrackReq) "Strip a track from the output (its fit work is kept)." => |a, c, r| a.layout_exclude(c, &r)?;
    "layout_move" (LayoutMoveReq) "Move a track to a new position." => |a, c, r| a.layout_move(c, &r)?;
    "layout_order" (LayoutOrderReq) "Reorder the whole layout (a permutation of its tracks)." => |a, c, r| a.layout_order(c, &r)?;
    "layout_props" (LayoutPropsReq) "Set a track's language, title (empty = automatic), Default/Forced/commentary flags, voice-over type, source, studio, subtitle kind, translator." => |a, c, r| a.layout_props(c, &r)?;
    "layout_treatment" (LayoutTreatmentReq) "Set a track's treatment: keep as is, fit, sync subtitles, or a compatibility track of a fitted track (`derived` with `from` and `codec`; the values are in the `treatment` schema)." => |a, c, r| a.layout_treatment(c, &r)?;
    "layout_reference" (LayoutReferenceReq) "Set a fitted track's reference (e.g. eng vs eng, or a second dub against the first); drops its analysis." => |a, c, r| a.layout_reference(c, &r)?;
    "layout_chapters" (LayoutChaptersReq) "Chapters from: base, none, or a source id." => |a, c, r| a.layout_chapters(c, &r)?;
    "layout_auto_arrange" (Empty) "Auto-arrange per utp rules: order (ukr DUB>MVO>DVO>SVO, eng, original, others; subs Forced>Full>SDH) and Default/Forced flags." => |a, c, r| a.layout_auto_arrange(c)?;
    "fits_list" (Empty) "Fitted tracks: sync reference, analysis, remaining offsets, review, render." => |a, c, r| a.fits_list()?;
    "analyze_all" (EpReq) "Analyse every fitted track of the layout as parallel JOBS (returns the job ids); each job runs ad detection after its match (as analyze_sync with ads on)." => |a, c, r| a.analyze_all(c, &r)?;
    // subtitle sync
    "subsync_get" (TrackReq) "A subtitle track's sync method, resolved cascade method and accepted result (map, confidence, review regions)." => |a, c, r| a.subsync_get(&r)?;
    "subsync_set" (SubSyncReq) "Choose a subtitle sync method (`method`, values in its schema): auto (the cascade), keep as is, follow (link to a fitted audio track from any file: the subtitles then follow every edit of that audio, recomputed from its edit list), follow_speech (align to the linked audio's speech, then follow it), base_subs, speech (whisper timing), manual (offset/ratio)." => |a, c, r| a.subsync_set(c, &r)?;
    "subsync_run" (SubSyncReq) "Run a subtitle sync (a JOB) and accept the result as one history node." => |a, c, r| a.subsync_run(c, &r)?;
    "subsync_preview" (SubSyncReq) "Compute a subtitle sync without recording it." => |a, c, r| a.subsync_preview(&r)?;
    "subtitle_cues" (TrackReq) "Cue times of a subtitle pool track, and mapped through its sync and hand edits; `rows`: every cue with its number, timeline times, text and checks (cut by removed audio, dropped, overlap, out of order)." => |a, c, r| a.subtitle_cues(&r)?;
    "subtitle_edit" (SubEditReq) "Hand-edit a subtitle track's timing (timeline seconds), as ONE history node: shift (all, or cues starting in from..to) by delta, section (from..to) by delta, move_cue (cue by delta), drop_cue, two_point (a_cue belongs at a_at, b_cue at b_at: one offset + one stretch), clear (remove hand edits). preview=true only reports what moves (the confirm state). Never re-encodes audio; timing edits are refused on kept (keep as is) tracks. text (cue gets `text`, lines split by \\n, what a viewer reads: the cue's override tags/line-break style are kept where they were, never type {…}; its times and style stay; keyed to the cue, so it survives re-sync and follow; the mux writes it, kept tracks too) and original (cue back to its original text): one history node each, preview=true shows the new raw text. delete (cue, or cues=[…] of one track: left out of the release, kept by cue so a re-sync keeps it, kept tracks too) and restore (deleted cues back): one history node." => |a, c, r| a.subtitle_edit(c, &r)?;
    "subtitle_checks" (TrackReq) "Checks of a subtitle track: cues cut or dropped by removed audio, overlapping or out of order after sync and edits, per-section offset and confidence (against base subtitles, or a cached speech timeline), fonts (attached/system/missing), its hand edits and the audio it follows." => |a, c, r| a.subtitle_checks(&r)?;
    "speech_timeline" (TrackReq) "Whisper speech timeline of an audio track (timings only, cached) as a JOB." => |a, c, r| a.speech_timeline(c, &r)?;
    // analysis
    "analyze_sync" (AnalyzeReq) "Sync analysis of one fitted track: its matched sections, then the edit list derived from them and the review items (`track`, default: the default fit), then ad detection in the same job (`ads`, default true; `llm: false` = keywords only). `reference: \"<source>:<stream>\"` matches against another base audio track (the reference changes with the analysis, ONE history node); `search: \"wide\"` is the wider search for a dub that couldn't be matched (coarse threshold 13 bits, anchor radius 6 s). The fit's sync points are honoured. `sync_tolerance_ms` (alias `sync_limit_ms`, 0-100) sets the project's sync tolerance with the analysis. The job also predicts the final sync (stage `check`) and adds `sync_step` review items for stretches over the tolerance. Runs as a JOB: returns job_id; poll job_status." => |a, c, r| a.analyze_sync(c, &r)?;
    "sync_edit" (SyncEditReq) "Change a fit's sync by hand, ONE history node each: `offset` (the matched section holding `section_at` gets `offset` = file - base seconds, positive = late, or moves by `delta`; whole audio frames), `boundary` (the piece boundary near `at` moves to `to`), `split` (at `at`), `point_add` (sync point: base `base_t` plays the dub at file `file_t`; honoured by every later match; a second point in the same section that disagrees splits it at a quiet point), `point_remove` (`id`), `reset` (derive the edit list again from the analysis without the hand changes and sync points: a JOB; `preview: true` first says how many decisions and hand edits start over). `preview: true` changes nothing. Replies with the sections after it and the change in words." => |a, c, r| a.sync_edit(c, &r)?;
    "sync_edits" (EpReq) "A fit's sync points and hand sync changes in words (in order), and its matched sections (base and file range, offset, speed)." => |a, c, r| a.sync_edits(&r)?;
    "sync_rematch" (SyncRematchReq) "Find again: run the match on base range start..end (output seconds, plus 10 s around) honouring the sync points; the sections found replace the edit list's mapping inside the range only. A JOB; its result lists the sections before and after; nothing matched = nothing changed." => |a, c, r| a.sync_rematch(c, &r)?;
    "sync_predict" (EpReq) "JOB: the predicted final sync of a fit's current edit list: the edit list applied to the dub's audio, measured against the base as QC measures a render; its stretches (jump / wander / unsure) over the project's sync tolerance become `sync_step` review items with their fix and cost (the open ones are made again). One history node. analysis_summary shows `predicted`." => |a, c, r| a.sync_predict(c, &r)?;
    "analysis_get" (AnalysisGetReq) "The accepted analysis: a summary of its matched sections, remaining offsets, notes (detail: every matched section and gap)." => |a, c, r| a.analysis_get(&r)?;
    "detect_speed" (EpReq) "Speed model of the analysis (same fps, a standard ratio such as 25/23.976, or variable: speed changes inside the dub) with one row per matched section." => |a, c, r| a.detect_speed(&r)?;
    "speed_segments" (EpReq) "Variable speed: every matched section's dub and reference range, exact ratio, pitch class (resampled / tempo_changed / uncertain: did the pitch move with the speed?) and confidence, plus the edit list's speed plan (one whole-track encode or re-encoded pieces) and how many speed pieces it has. Each ratio is split into a speed part (resample: moves the pitch) and a tempo part (keeps the pitch), so the output pitch matches the reference: a resampled section gets speed only; a section whose source was itself tempo-changed (pitch preserved) gets tempo. Every tempo use is a review item (tempo by default, resample only, keep as is, or fill from the original) and shows in QC with its pitch offset in cents." => |a, c, r| a.speed_segments(&r)?;
    "diagnose_source" (SourceReq) "Import diagnostics: fps hint, CRC errors, mixed params, leading silence, clipping. Raw `findings` plus `notes`: each shown finding judged for this file (base or not, Sync done or not) with a plain `text`, a `severity` and the raw `detail`; findings that change nothing are not in notes." => |a, c, r| a.diagnose_source(&r)?;
    // ads
    "ads_detect" (AdsDetectReq) "Ad/promo detection on a fit (a JOB): dub-only spans (cut), whisper on the start/end windows and candidate spans (classification only), season signatures, and voice where the original has no speech (what is left of the dub after removing the level-matched original). The utp pages/4 3.3 policy proposes cut / mute / keep; promos over matched content become Mute review items (level-matched original bed), review-only when they overlap dialogue." => |a, c, r| a.ads_detect(c, &r)?;
    "ads_transcribe" (AdsTranscribeReq) "Whisper (uk) transcript of dub ranges, default the first 90 s and last 150 s (a JOB; cached; text for classification only, never subtitles). Classify it yourself with the dubfit://prompts/ad resource, then ads_label." => |a, c, r| a.ads_transcribe(c, &r)?;
    "subtitle_ads_detect" (SubAdsDetectReq) "Scan the release's subtitle tracks for ads (a JOB): promo text (keyword classifier; the in-app LLM when the user turned it on, `llm:false` skips it), links and handles, payment details (Luhn-valid cards, UA IBAN, crypto wallets, Monobank jar / PayPal / Patreon links, phones next to donation words), QR codes drawn with ASS vector drawings (flagged by their shape, not decoded, and removed by the scan itself: decided `delete` by `auto`, revert with action keep), banner-like cues; a studio credit block with a QR code, payment details or a call for support is ONE finding (a suggestion). Image subtitles (PGS, VobSub) are not scanned (check them by eye). Tracks already scanned with the same file are skipped unless again=true. One history node." => |a, c, r| a.subtitle_ads_detect(c, &r)?;
    "subtitle_ads" (SubAdsReq) "Subtitle ad findings per release subtitle track: key, kind (promo, link, payment, qr, banner, credit_block), state, action in effect, timeline times, cue numbers, masked text, matches, category, suggested action and options (delete / trim / keep), the text after a trim, the QR picture (`qr.payload` is always null: QR codes are not decoded); image tracks say they are checked by eye; stale = scanned with another file." => |a, c, r| a.subtitle_ads(&r)?;
    "subtitle_ad_decide" (SubAdDecideReq) "Decide a subtitle ad finding: delete (the cues; a QR group or credit block whole), trim (only the link / payment part of the line), keep (an ad kept on purpose; with not_ad=true: not an ad at all), or omit action to return it to its suggestion. Subtitle edits never re-encode audio. Saved to the ad corpus. One history node." => |a, c, r| a.subtitle_ad_decide(c, &r)?;
    "ads_candidates" (EpReq) "Ad/promo candidates of a fit: detector, placement (inserted / over_matched / over_dialogue), output and dub span, transcript, category, confidence, proposed action, policy rule, linked review item." => |a, c, r| a.ads_candidates(&r)?;
    "speech_text" (EpReq) "A fitted track's recognised speech from its last ad detection (whisper of the whole track): lines with dub and output times (none when cut from the release) and the ad candidate each belongs to. Text for reading and classification, never subtitles." => |a, _c, r| a.speech_text(&r)?;
    "ads_noise" (AdsNoiseReq) "Mark a transcript line (dub seconds dub_start..dub_end, from speech_text) as recognition noise by hand (noise=true, default): never an ad; an ad candidate over it is cleared and its mute removed, ONE history node, nothing to the corpus. noise=false takes a hand mark back." => |a, c, r| a.ads_noise(c, &r)?;
    "ads_mark" (AdsMarkReq) "Mark an output range of a fitted track as an ad by hand: adds a manual candidate with the category and applies its action (mute by default from the utp policy, or keep), one history node; it goes to the ad corpus like ads_label." => |a, c, r| a.ads_mark(c, &r)?;
    "ads_label" (AdsLabelReq) "Relabel an ad candidate (ad.txt category) and apply its action: mute (creates/resolves the Mute item), keep, or cut (inserted spans only). Default action from the utp 3.3 policy. One history node." => |a, c, r| a.ads_label(c, &r)?;
    // review
    "review_list" (EpReq) "Review items with their options and defaults." => |a, c, r| a.review_list(&r)?;
    "review_accept" (ReviewItemReq) "Resolve a review item with its default (or the given option). `more: [{track, item}]` applies the same option to those items of other fits too, as ONE history node (one undo); items without the option are listed in `skipped`. `reason` is kept with the item (Keep as is of a sync step)." => |a, c, r| a.review_accept(c, &r)?;
    "review_reject" (ReviewItemReq) "Reject a review item's suggestion (keep the dub as is, or the alternative)." => |a, c, r| a.review_reject(c, &r)?;
    "review_adjust" (ReviewAdjustReq) "Move a review item's edges in the edit list to new start/end seconds (snapped to audio frames)." => |a, c, r| a.review_adjust(c, &r)?;
    // edl
    "edl_get" (EpReq) "The edit list: its pieces (dub, fill, silence, mute, speed) in output samples, and a readable description." => |a, c, r| a.edl_get(&r)?;
    "edl_apply" (EdlApplyReq) "Apply edit-list operations as ONE history node." => |a, c, r| a.edl_apply(c, &r)?;
    "edl_derive" (EpReq) "Derive the edit list again from the cached analysis (a JOB; no ad detection)." => |a, c, r| a.edl_derive(c, &r)?;
    // fill
    "fill_estimate_gain" (FillItemReq) "Estimate the level-matching gain of a fill (filled from the original; no change)." => |a, c, r| a.fill_estimate_gain(&r)?;
    "fill_set" (FillSetReq) "Set a fill's gain and/or crossfades." => |a, c, r| a.fill_set(c, &r)?;
    // fps
    "fps_plan" (FpsPlanReq) "Retime plan (fps conversion): ratio, decode, resampler, codec choice, commands." => |a, c, r| a.fps_plan(&r)?;
    "fps_check_pitch" (EpReq) "Pitch check of the last retime render." => |a, c, r| a.fps_check_pitch(&r)?;
    // render
    "render_plan" (EpReq) "Render plan: the pieces copied without re-encoding and the re-encoded ones, the encode budget (seconds and % re-encoded), commands, what blocks the render." => |a, c, r| a.render_plan(&r)?;
    "render_all" (RenderAllReq) "Render every fitted track of the output (or `tracks`) under ONE approval. GATED: returns pending_approval listing each track (plain.renders); approve starts one job per track (result.jobs). Refused, naming the tracks, when any has unconfirmed suggestions (unless accept_suggestions) or a blocked plan." => |a, c, r| a.render_all(c, &r)?;
    "render" (RenderReq) "Render the fitted track. GATED: returns pending_approval with the plan; it runs (as a job) after approve." => |a, c, r| a.render(c, &r)?;
    // qc
    "qc_run" (QcRunReq) "QC of the last render (a job): integrity, continuity, joins, loudness, duration, final sync." => |a, c, r| a.qc_run(c, &r)?;
    "qc_report" (EpReq) "The last render/QC/mux reports." => |a, c, r| a.qc_report(&r)?;
    // subs
    "subs_shift" (SubsShiftReq) "Shift a subtitle file (SRT/ASS/SUP) from the dub's source along the dub's edit list. Overwriting is gated." => |a, c, r| a.subs_shift(c, &r)?;
    // output
    "mediainfo" (MediaInfoReq) "MediaInfo of the episode's muxed release file (default) or of `path` (a source): `summary` (size, duration, overall bitrate, every track with title, language, format, channels, bitrate, flags, check), `text` (the English full text for the release description's MediaInfo field; Complete name is the file name), `checks` (titles and name against MediaInfo: JOC, Atmos, HE-AAC, DTS:X, channels, bitrate), `video` (resolution, HDR). `save: true` writes `<file>.mediainfo.txt` next to the muxed file." => |a, c, r| a.mediainfo(&r)?;
    "naming_preview" (NamingPreviewReq) "Release name, file name, MKV Title and track titles (utp pages/33, pages/40)." => |a, c, r| a.naming_preview(&r)?;
    "mux" (MuxReq) "Mux the release MKV from the output layout, validate it (warnings never block), re-check sync of every audio and subtitle track. GATED: returns pending_approval with the mux plan. A failing QC check refuses it unless qc_override gives the reason, or reason_at_approval asks for the reason with the approval." => |a, c, r| a.mux(c, &r)?;
    "cache_clear" (Empty) "Delete the project's cache folder. GATED (delete)." => |a, c, r| a.cache_clear(c)?;
    // season
    "season_create" (SeasonCreateReq) "Create a season file (Name.dubseason; one project per episode in Name.episodes/) with settings and source groups (role base = the videos, extra = releases/dubs/subtitles; a dir and/or files); match_now matches episodes. Makes it the open season: `ep` then selects episodes in every tool." => |a, c, r| a.season_create(&r)?;
    "season_open" (SeasonOpenReq) "Open a season file (the open season makes `ep` select its episodes)." => |a, c, r| a.season_open(&r)?;
    "season_info" (Empty) "The open season: groups, episodes with their files and projects, template versions." => |a, c, r| a.season_info()?;
    "season_add_group" (GroupReq) "Add or replace (by name) a season source group." => |a, c, r| a.season_add_group(&r)?;
    "episode_select" (EpisodeSelectReq) "Open an episode's project as the current project (created with the season settings and its matched files, base first, if missing); needed before render/mux of that episode." => |a, c, r| a.episode_select(c, &r)?;
    "template_create" (TemplateCreateReq) "New template version from a finished episode: layout pattern (group + stream selector + treatment + reference + properties + subtitle method), chapters, structure (intro/outro cuts, ad breaks), signatures of its cuts, fill policy, encode profile, naming, review decisions, thresholds." => |a, c, r| a.template_create(&r)?;
    "template_get" (TemplateGetReq) "A template version (default: the active one)." => |a, c, r| a.template_get(&r)?;
    "template_apply" (TemplateApplyReq) "Apply the template to episodes (default: all but its own) as one JOB per episode: sources, layout, analysis, signatures/ads, template decisions (actor auto), subtitle syncs, render plan. Rendered episodes are skipped unless force. Returns the job ids." => |a, c, r| a.template_apply(c, &r)?;
    "season_status" (Empty) "Season dashboard: per episode status, its workflow `step` (current 1-7 and the step id; none without a project), exceptions (what the template could not decide), open review items and `review_total`, encode budget, QC, final sync error." => |a, c, r| a.season_status()?;
    "episode_assign" (EpisodeAssignReq) "Put a file into an episode's group by hand (a file no episode could take, listed in season_info `unmatched`, or one placed in the wrong episode): `group` defaults to the group whose files include it; the episode's earlier file of that group becomes unmatched. Saved in the season file; a later episode_match keeps it. Replies with the season as season_info does." => |a, c, r| a.episode_assign(&r)?;
    // provenance
    "provenance_get" (EpReq) "The processing chain of a fit's last render (source, decoder, speed/tempo with reasons, edits, encoder + settings, dialnorm source/measured/used) and a suggested Ukrainian description line in the uploaders' style." => |a, c, r| a.provenance_get(&r)?;
    // history
    "history_list" (Empty) "History tree: nodes with actor (user/mcp/auto), batch, label; '*' = HEAD." => |a, c, r| a.history_list()?;
    "undo" (Empty) "HEAD to its parent." => |a, c, r| a.undo()?;
    "redo" (Empty) "HEAD to the last-used child." => |a, c, r| a.redo()?;
    "revert" (RevertReq) "HEAD to any node, or revert a whole batch (e.g. this MCP session's: see batch_begin)." => |a, c, r| a.revert(&r)?;
    "checkpoint" (LabelReq) "Label HEAD (and snapshot it)." => |a, c, r| a.checkpoint(&r)?;
    "batch_begin" (BatchBeginReq) "Start a new MCP batch: later changes group under it and revert together. Returns the batch id." => |a, c, r| {
        let mut n = Caller::mcp();
        if let (Some(l), Some(b)) = (&r.label, &mut n.batch) {
            b.push('-');
            b.push_str(&l.chars().filter(|c| c.is_alphanumeric() || *c == '-').collect::<String>());
        }
        *c = n;
        json!({ "batch": c.batch })
    };
    "batch_current" (Empty) "The batch this session's changes are recorded in." => |a, c, r| json!({ "batch": c.batch });
    // jobs
    "job_times" (Empty) "How long each kind of job (analyze, ads, render, mux, …) usually takes on this computer: median seconds of its last runs, the usual number of stages and the tools' usual rates (whisper audio s/s). For time-left estimates before a job starts." => |a, _c, _r| a.job_times()?;
    "jobs_list" (Empty) "Jobs of this project (live and persisted)." => |a, c, r| a.jobs_list()?;
    "job_status" (JobReq) "A job's state/progress/result; wait_secs waits for it to finish." => |a, c, r| a.job_status(&r)?;
    "job_cancel" (JobReq) "Cancel a job (kills its subprocesses)." => |a, c, r| a.job_cancel(&r)?;
    "job_log" (JobLogReq) "A job's stages (name, state, times) and tool log: every tool run with its command line, exit code, duration and stdout/stderr lines (trimmed: first 40 + last 400 lines per run, 64 runs). Live while the job runs in this process; `tail` keeps the last N lines per run; `text` is the whole log as text." => |a, c, r| a.job_log(&r)?;
    // logs and sessions
    "log_recent" (LogRecentReq) "Recent app log lines of this process (newest last): seq, time, level, area (tools, jobs, mcp, playback, mpv, project, ui-bridge), message, job. Filters: lines (default 200, max 2000), level (that level and above), area, search, job, after (a seq: poll with the last `last_seq`). Never contains the connection token or API keys." => |a, c, r| a.log_recent(&r)?;
    "session_log" (SessionLogReq) "This project's recorded MCP calls (time, session, actor, tool, redacted arguments, ok or error kind, summary, job id, history node, ms), oldest first; default the calling session; `sessions: true` lists the sessions with counts. Recording is on unless the user turned it off in Settings." => |a, c, r| a.session_log(&r, None)?;
    "ad_classifier_status" (Empty) "The in-app LLM ad classifier (status only): mode (off / preset / custom), provider, model, address, whether an API key is set and where it is kept (never the key), whether transcript text leaves this computer, prompt version. Only the user changes it (Settings → Defaults → Ad classifier). ads_detect {llm:false} skips it for a run; you can still classify yourself with dubfit://prompts/ad." => |a, c, r| a.ad_classifier_status()?;
    "ads_corpus_stats" (Empty) "The local ad-text corpus: on/off, folder, entries and \"not an ad\" per studio. Every confirmed or rejected ad/promo decision (ads_label, review accept/reject, decisions_confirm) is appended there with its transcript, category, decision and who made it." => |a, c, r| a.ads_corpus_stats()?;
    // approvals
    "approvals_list" (Empty) "Gated requests and their state." => |a, c, r| a.approvals_list()?;
    "approve" (ApproveReq) "Approve a pending gated request (allowed to MCP only with --allow-render or when the user turned it on in the GUI). For a mux request made with reason_at_approval while a check fails, qc_override is the reason to mux anyway (required then)." => |a, c, r| a.approve_with(c, &r)?;
    "deny" (IdReq) "Deny a pending gated request." => |a, c, r| a.deny(&r)?;
    // player
    "player_seek" (PlayerSeekReq) "Seek the GUI player (needs the GUI)." => |a, c, r| a.player_seek(&r)?;
    "player_play" (PlayerPlayReq) "Play tracks in the GUI (dub/ref/out/ab/echo)." => |a, c, r| a.player_play(&r)?;
    "player_mark" (PlayerMarkReq) "Put a marker with a note in the GUI timeline." => |a, c, r| a.player_mark(&r)?;
    // markers and tool settings
    "markers_list" (Empty) "Timeline markers (id, seconds, note)." => |a, c, r| a.markers_list()?;
    "marker_add" (MarkerReq) "Add a timeline marker with a note (a history node; works without the GUI)." => |a, c, r| a.marker_add(c, &r)?;
    "marker_remove" (MarkerIdReq) "Remove a timeline marker." => |a, c, r| a.marker_remove(c, &r)?;
    // timeline editor
    "editor_timeline" (EditorReq) "The timeline editor's view: lanes for the reference, every fitted track (Source as delivered, Result, Re-encoded pieces), kept audio, subtitles (cues; ghosts at the old position while the followed fit has open decisions) and checks; every region (matched sections with offsets, boundaries, cuts, fills, mutes, silence, speed/tempo sections, ad candidates, review items, re-encoded pieces, joins, QC problems, unsure subtitle regions) with its decision state (suggested, needs, confirmed, changed, rejected), key and inspector text; re-encoded budget per fit; markers; the base video's path, fps and delay; every audio lane's own `rate`, `frame_samples`, `frame_secs` (its edit grid) and `codec` (top-level `frame_secs` is the first fit's). Starts preparing the lanes' audio in the background (`preparing` until done)." => |a, c, r| a.editor_timeline(&r)?;
    "editor_peaks" (PeaksReq) "Waveform peaks of lanes for a time range at a resolution (base64 signed bytes: min, max per column, channels merged); sample-exact when zoomed in; optional `gain` (vertical zoom 1–32) and `scale` (`lin` / `db`: −60…0 dBFS), `clipped` when zoomed peaks pass full scale. `ready: false` while the lane's audio is prepared." => |a, c, r| a.editor_peaks(&r)?;
    "editor_base_silence" (EditorReq) "Stretches in the first and last 3 s where at least two dubs' results sound (above −45 dBFS) and every reference lane is silent (below −60 dBFS), snapped to whole audio frames, with the fits that sound there. ready=false while the editor lanes are prepared (call editor_timeline first)." => |a, c, r| a.editor_base_silence(&r)?;
    "editor_spectrogram" (SpectroReq) "Spectrogram of a lane for a time range: columns x log-spaced bands 60 Hz-16 kHz as base64 bytes (0 = -90 dBFS, 255 = 0 dBFS)." => |a, c, r| a.editor_spectrogram(&r)?;
    "editor_spectro_pair" (SpectroPairReq) "Match colours: a dub lane's spectrogram (res:/src:/pre:<fit>) and its base's on one grid (the base read through the result's edit list), as dub and base base64 bytes like editor_spectrogram, plus match_share (lit cells mostly in both)." => |a, c, r| a.editor_spectro_pair(&r)?;
    "edit_preview" (EditReq) "What an edit by time would do, without changing anything: allowed or the reason it is refused, re-encoded seconds before/after (render planner), and for fill/mute the estimated level-matching gain. With `tracks` (several fits): one entry per fit (`tracks`) and the totals." => |a, c, r| a.edit_preview(&r)?;
    "speed_pitch" (SpeedPitchReq) "Measure the pitch of a selection for a speed change (read-only, the Speed / tempo dialog): the dub against its base over start..end (timeline seconds) for `ratio` (output / dub duration as edit_range speed takes it, e.g. 1.0427 for 25 → 23.976) or from_fps → to_fps. Reply: measured_semitones (+ = dub higher), expected_semitones (12·log2 ratio, what a resample moves), suggest = speed (pitch moved with the speed: resample) / tempo (pitch already corrected: edit_range speed with tempo=true) / uncertain (too little shared bed or music), confidence, frames_used, words." => |a, _c, r| a.speed_pitch(&r)?;
    "edit_range" (EditReq) "Edit a fitted track on a selection (output seconds), as ONE history node: delete (cut the dub material; the timeline and the next section's sync stay), silence, fill (replace from original, level-matched), mute (replace with the original bed), restore (as delivered: fills, mutes, silences and speed changes in the range go back to the dub's own audio; cuts stay), split, slip, speed (ratio or from/to fps; tempo keeps the pitch), gain, fades, nudge (boundary), uncut (removes the cut nearest `start`: the skipped dub comes back and the dub after it moves back by its length), cut_length (that cut skips `length` seconds instead, whole frames; 0 removes it). Snaps to audio frames unless snap=false. `tracks: [..]` instead of `track` makes the same edit in several fits as ONE history node (one undo); fits where it can't be made are listed in `skipped` with the reason." => |a, c, r| a.edit_range(c, &r)?;
    "decisions_list" (DecisionsConfirmReq) "Every editor decision of the fits (cuts, fills, mutes, silence, speed sections, review items) with key, state (suggested, needs, confirmed, changed, rejected), times and inspector text." => |a, c, r| a.decisions_list(&r)?;
    "moment_apart" (MomentApartReq) "Check's moments: keep one dub's review item (track + key) apart from the moment it shares with other dubs (apart=true, \"Keep it in one dub\"), or group it again; saved in the project, ONE history node. review_items lists them in `apart`." => |a, c, r| a.moment_apart(c, &r)?;
    "decision_set" (DecisionReq) "Confirm, reject (\"not this\": the dub comes back for a fill/mute/silence, normal speed for a speed section, the cut removed for a cut; review items via review_reject), reset to suggested, or `automatic` (back to what the analysis made there, dropping the user's changes to it) one decision, as one history node. `more: [{track, key}]` sets the same state on those edit-list decisions of other fits too, in the same ONE history node (skipped ones listed)." => |a, c, r| a.decision_set(c, &r)?;
    "decision_next" (DecisionNextReq) "The next (or previous) suggested or open decision after a time, across all fits." => |a, c, r| a.decision_next(&r)?;
    "decisions_confirm" (DecisionsConfirmReq) "Accept all suggestions: every open decision (and review item, with its recommended option) confirmed as ONE history node; undo brings them back." => |a, c, r| a.decisions_confirm(c, &r)?;
    // guided workflow screens
    "analysis_summary" (EpReq) "Analyze step: one summary per fitted audio track and per synced subtitle track (state, running task stage, matched sections with offsets and confidence words, speed same/constant/variable with fps words, cuts/fills/mutes/silences, the end decision, ads, re-encoded so far, things to check; `stages`: match / edits / ads / ends, each with state waiting|running|done|failed|skipped|stale, progress, words and job). The facts of the plain-language result sentence." => |a, c, r| a.analysis_summary(&r)?;
    "review_items" (EpReq) "Review step: the guided list over every fit's decisions (review items, suggested cuts/fills/mutes/silences/speed sections) with template kind, numbers, state, badge and options (recommended first; each with re-encoded seconds and delta), plus unsure subtitle regions and QC problems of the last render (listed, counts=false). counts: to_check, suggestions, needs, confirmed." => |a, c, r| a.review_items(&r)?;
    "render_overview" (EpReq) "Render + QC step: per fitted track the plan in words (copied vs re-encoded seconds, pieces with why, whole-track reason, encoder and whether it is the test stand-in), blockers in words with their action (unconfirmed suggestions, open decisions, missing Dolby encoder), decisions, the last render with its QC lines in words (pass/info/warn/fail, value, limit, times, actions) and the description line. `subtitles`: per release subtitle track what the mux writes: format, sync and its offsets or sections, cues retimed / dropped, edited (with was) and deleted cues, ad findings removed or kept, checks with their cue numbers (overlap, cut, order, empty, missing fonts), copied / shifted / rewritten with why, fonts, the final title and flags, and what changed since the last mux." => |a, c, r| a.render_overview(&r)?;
    "output_preview" (NamingPreviewReq) "Mux step: the final output as mkvmerge will write it: naming fields (guessed ones listed), release name, file name, MKV Title, every track in mux order (kind, title, language, Default/Forced, delay, origin kept/fitted/synced/compatibility copy, re-encoded) with the utp findings that concern it, other findings, chapters, fonts, database ids; after a mux its re-checks. Needs every fit rendered." => |a, c, r| a.output_preview(&r)?;
    "mux_extras" (EpReq) "Mux step: cover slots (portrait cover.jpg / landscape cover_land.jpg: from, size, pixels), the base's images, chapters (chapters_from base/source/none/edited, chapter_list with times, names, Ukrainian names, snap notes), tags (global and per output track: kept/edited/stripped/added, the app's database IDs; statistics tags are rewritten after every mux and not listed), attachments, fonts the subtitles need (attached/system/missing/unused), and the junk preview (tags with links or promo words, non-font non-cover attachments). Before every fit is rendered, fonts and per-track tags are missing (`partial`)." => |a, c, r| a.mux_extras(&r)?;
    "mux_cover_set" (MuxCoverReq) "Set or remove a cover (Matroska cover.jpg / cover_land.jpg): slot portrait|landscape, from file (path, JPEG or PNG), base (attachment id from mux_extras base_images), frame (at seconds of the base video), none, or default (the base's own cover.jpg / cover_land.jpg / small_cover*, which a slot keeps when nobody chose one). One history node." => |a, c, r| a.mux_cover_set(c, &r)?;
    "mux_cover_image" (MuxCoverImageReq) "A cover slot's image as a data: URL with its size (for a preview)." => |a, c, r| a.mux_cover_image(&r)?;
    "mux_chapters_edit" (MuxChaptersReq) "Edit the output chapters in place (the first edit copies the chosen source's chapters; an edited list replaces them): add (at, name, name_uk), remove (n), set (n; name, name_uk, at), import (OGM or Matroska XML path), export (path, ogm|xml; no history node), reset (back to the source's chapters), snap_all (every chapter not on the first frame of a scene moved to its nearest scene start within 2 s), threshold (the scene threshold 0.05-0.95, default 0.30; lower it for fades). Times snap with auto (default: the first frame of the nearest scene within 2 s, else the nearest I-frame within 5 s), scene, keyframe or none. output_preview / mux_extras list each chapter's scene result and chapter_scene findings. name_uk is only what the user typed: never invent one. One history node per change." => |a, c, r| a.mux_chapters_edit(c, &r)?;
    "video_frames" (VideoFramesReq) "The base video's frames around video second t: real timestamps, frame numbers, scene scores and first-frame-of-a-scene marks (around_scene), JPEG thumbnails as data URLs (thumbs, at most 16), and where t sits against the scenes. Read-only." => |a, c, r| a.video_frames(&r)?;
    "mux_tags_edit" (MuxTagsReq) "Tags and attachments of the output: keep / strip / edit a base tag, add / remove one of ours (target global or an output track id; names like ENCODER_SETTINGS), strip_junk (preview: true only lists what goes), keep_attachment / strip_attachment (a base attachment id; non-font, non-cover attachments are left out by default). One history node per change." => |a, c, r| a.mux_tags_edit(c, &r)?;
    "mux_fonts" (MuxFontsReq) "Attach (add) or drop (remove) a font file (TTF, OTF, TTC) for the subtitles; mux_extras fonts_report says which fonts are missing. One history node." => |a, c, r| a.mux_fonts(c, &r)?;
    "qc_keep" (QcKeepReq) "Keep a Render QC finding on purpose with its reason: `check: bed_level` (Original bed level) of the fill or mute at `start`–`end` seconds (as the QC row gives them, ±2 ms). Stored with that piece in the project (one history node, undo takes it back; `remove: true` too): later renders and the mux approval use the reason; once an edit moves the piece the keep no longer applies and the row says so." => |a, c, r| a.qc_keep(c, &r)?;
    "join_smooth" (JoinSmoothReq) "Smooth one join (a QC Joins problem) on the next render: the join at `at` seconds gets a forced bridge; returns re-encoded seconds before/after (`preview: true` only reports the cost). Render again to apply." => |a, c, r| a.join_smooth(c, &r)?;
    "release_check" (ReleaseCheckReq) "Check existing MKV files against the utp rules WITHOUT a project (read only, writes nothing): per file the release name read from its file name (or why it doesn't parse: pages/33), every finding (severity, rule, track, message, `plain`: what to change in words), the tracks each with their findings, the general findings, and MediaInfo's summary, cross-checks and text (`mediainfo: false` skips it); for several files (a season) also the checks across them." => |a, c, r| a.release_check(&r)?;
    "tools_status" (Empty) "Structured tool health: per tool path, origin, version, status, caveats, override; per package its download source, verification, installed receipt, last install outcome and checked update. Status only: installs and updates are the user's (Settings → Tools); ask them to click." => |a, c, r| a.tools_status()?;
    "tool_override_set" (ToolOverrideReq) "Set (path) or reset (no path) one tool's override in the project settings." => |a, c, r| a.tool_override_set(c, &r)?;
}

/// One MCP session over the shared [`Api`].
#[derive(Clone)]
pub struct DubfitServer {
    api: Api,
    caller: Arc<Mutex<Caller>>,
    session: Arc<String>,
}

impl DubfitServer {
    /// A session with its own MCP batch and session id.
    pub fn new(api: Api) -> Self {
        let session = dubfit_core::api::new_batch_id("session");
        tracing::info!(target: "mcp", "session {session} started");
        Self {
            api,
            caller: Arc::new(Mutex::new(Caller::mcp())),
            session: Arc::new(session),
        }
    }

    /// This session's id (in the session log).
    pub fn session_id(&self) -> &str {
        &self.session
    }

    /// Calls a tool and returns the JSON reply (with `history_node_id`),
    /// or the error reply. Blocking. The call goes to the app log and the
    /// project's session log.
    pub fn call(&self, name: &str, args: Value) -> Result<Value, Value> {
        let t0 = std::time::Instant::now();
        let mut c = self
            .caller
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let redacted = dubfit_core::sessions::redact(&args);
        let r = if name == "session_log" {
            Some(
                serde_json::from_value::<SessionLogReq>(args)
                    .map_err(|e| ApiError::Invalid(format!("bad arguments: {e}")))
                    .and_then(|q| self.api.session_log(&q, Some(&self.session))),
            )
        } else {
            dispatch(&self.api, &mut c, name, args)
        };
        *self.caller.lock().unwrap_or_else(|e| e.into_inner()) = c.clone();
        let head = self.api.head();
        let ms = t0.elapsed().as_millis() as u64;
        let (ok, kind, summary, job) = match &r {
            None => (
                false,
                Some("invalid".to_string()),
                format!("unknown tool '{name}'"),
                None,
            ),
            Some(Ok(v)) => {
                let (s, j) = dubfit_core::sessions::summary_of(v);
                (true, None, s, j)
            }
            Some(Err(e)) => (
                false,
                Some(error_kind(e).to_string()),
                dubfit_core::sessions::cut(&e.to_string()),
                None,
            ),
        };
        let actor = c.actor.as_str();
        match &kind {
            None => {
                tracing::info!(target: "mcp", job, "request from Claude: {name} · ok ({ms} ms)")
            }
            Some(k) => tracing::warn!(
                target: "mcp",
                "request from Claude: {name} · {k} ({ms} ms): {summary}"
            ),
        }
        tracing::debug!(target: "mcp", "{name} arguments: {redacted}");
        if name != "session_log" {
            self.api
                .session_log_append(&dubfit_core::sessions::McpCall {
                    id: 0,
                    ts_ms: applog::now_ms(),
                    session: self.session.to_string(),
                    actor: actor.to_string(),
                    batch: c.batch.clone(),
                    tool: name.to_string(),
                    args: redacted,
                    ok,
                    error_kind: kind,
                    summary,
                    job_id: job,
                    history_node_id: head,
                    ms,
                });
        }
        match r {
            None => {
                Err(json!({ "error": format!("unknown tool '{name}'"), "history_node_id": head }))
            }
            Some(Ok(v)) => Ok(with_head(v, head)),
            Some(Err(e)) => Err(json!({
                "error": e.to_string(),
                "kind": error_kind(&e),
                "history_node_id": head,
            })),
        }
    }

    fn read(&self, uri: &str) -> Result<String, ErrorData> {
        let head = self.api.head();
        if uri == "dubfit://prompts/ad" {
            return Ok(AD_PROMPT.to_string());
        }
        let rest = uri
            .strip_prefix("dubfit://episode/")
            .ok_or_else(|| ErrorData::resource_not_found(format!("no resource {uri}"), None))?;
        let (ep, what) = rest
            .split_once('/')
            .ok_or_else(|| ErrorData::resource_not_found(format!("no resource {uri}"), None))?;
        let r = match what {
            "report" => self.api.episode_report(ep),
            "transcript" => self.api.episode_transcript(ep),
            _ => {
                return Err(ErrorData::resource_not_found(
                    format!("no resource {uri}"),
                    None,
                ));
            }
        };
        let v = match r {
            Ok(v) => with_head(v, head),
            Err(e) => {
                json!({ "available": false, "error": e.to_string(), "history_node_id": head })
            }
        };
        Ok(serde_json::to_string_pretty(&v).unwrap_or_default())
    }
}

fn error_kind(e: &ApiError) -> &'static str {
    match e {
        ApiError::NoProject => "no_project",
        ApiError::NotAvailable { .. } => "not_available",
        ApiError::GuiNotAttached => "gui_not_attached",
        ApiError::Invalid(_) => "invalid",
        ApiError::NotFound(_) => "not_found",
        ApiError::Approval(_) => "approval",
        ApiError::Failed(_) => "failed",
    }
}

/// `{history_node_id, ...v}` (non-objects go under `result`).
pub fn with_head(v: Value, head: Option<i64>) -> Value {
    match v {
        Value::Object(mut m) => {
            m.insert("history_node_id".into(), json!(head));
            Value::Object(m)
        }
        other => json!({ "history_node_id": head, "result": other }),
    }
}

const INSTRUCTIONS: &str = "Dub Fitter: fit a Ukrainian dub track to a base video losslessly. \
Flow: project_create/project_open → sources_import → analyze_sync (job) → review_list/review_accept → \
render_plan (check the ENCODE BUDGET) → render (gated: pending_approval, then approve) → qc_report → \
naming_preview → mux (gated). Long operations return job_id: poll job_status with wait_secs. \
Every response carries history_node_id; your changes are recorded as actor 'mcp' in this session's batch \
(batch_current), which revert(batch) undoes at once. Resource dubfit://prompts/ad is the ad classifier prompt.";

impl ServerHandler for DubfitServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("dubfit", env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools().into_iter().find(|t| t.name == name)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let me = self.clone();
        let name = request.name.to_string();
        let args = Value::Object(request.arguments.unwrap_or_default());
        let r = tokio::task::spawn_blocking(move || me.call(&name, args))
            .await
            .map_err(|e| ErrorData::internal_error(format!("tool panicked: {e}"), None))?;
        Ok(match r {
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&v).unwrap_or_default(),
            )]),
            Err(v) => CallToolResult::error(vec![ContentBlock::text(
                serde_json::to_string_pretty(&v).unwrap_or_default(),
            )]),
        }
        .into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new("dubfit://prompts/ad", "ad classifier prompt")
                .with_description("ad.txt: classify transcript spans as ads/promos/credits")
                .with_mime_type("text/plain"),
            Resource::new("dubfit://episode/1/report", "episode 1 report")
                .with_description("project state + last render/QC/mux reports")
                .with_mime_type("application/json"),
            Resource::new("dubfit://episode/1/transcript", "episode 1 transcript")
                .with_description(
                    "ad-detection transcript of the candidate spans (classification only)",
                )
                .with_mime_type("application/json"),
        ]))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new("dubfit://episode/{id}/report", "episode report")
                .with_mime_type("application/json"),
            ResourceTemplate::new("dubfit://episode/{id}/transcript", "episode transcript")
                .with_mime_type("application/json"),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let me = self.clone();
        let uri = request.uri.clone();
        let text = tokio::task::spawn_blocking(move || me.read(&uri))
            .await
            .map_err(|e| ErrorData::internal_error(format!("resource panicked: {e}"), None))??;
        let mime = if request.uri.ends_with("/ad") {
            "text/plain"
        } else {
            "application/json"
        };
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, request.uri).with_mime_type(mime),
        ])
        .into())
    }
}
