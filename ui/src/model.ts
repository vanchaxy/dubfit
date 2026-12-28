import type { ClassifierRun, Verdict } from './classifier';
import type { ActBreakPause, DriftPlans } from './drift';
import type { MiCheck, MiSummary, NamingView } from './naming';
// Shapes of the core's replies the UI reads (see crates/core/src/roles.rs,
// workflow.rs and crates/desktop/src/activity.rs).

export type Kind = 'video' | 'audio' | 'subtitles';
export type Role = 'reference_keep' | 'reference' | 'keep' | 'fit' | 'sync' | 'compatibility' | 'drop';

export interface Action { label: string; tool: string; args: Record<string, unknown>; }
export interface Warning { severity: 'blocked' | 'warning' | 'info'; text: string; track?: string | null; actions: Action[]; }
export interface Facts { format: string; channels: string; bitrate_kbps?: number | null; }
export interface RefChoice { track: string; name: string; }

/** The reference check's result for one fit. */
export interface BestBase { track: string; name: string; clear: boolean; scores: { track: string; name: string; psr: number }[]; chunks: number }

export interface Row {
  track: string;
  kind: Kind;
  name: string;
  caption: string;
  role: Role;
  role_label: string;
  role_options: Role[];
  in_output: boolean;
  position?: number | null;
  reference?: RefChoice | null;
  reference_options: RefChoice[];
  referenced_by: number;
  /** A synced subtitle track: the fitted audio it follows. */
  follows?: RefChoice | null;
  follow_options?: RefChoice[];
  /** A synced subtitle track's method ("Synced to"). */
  sub_sync?: SubSyncView | null;
  lang: string;
  lang_name: string;
  vo_type?: string | null;
  source_label?: string | null;
  studio?: string | null;
  sub_kind?: string | null;
  translator?: string | null;
  default: boolean;
  forced: boolean;
  commentary: boolean;
  title?: string | null;
  title_preview?: string | null;
  own_title?: string | null;
  /** The track's title in its file, as it was. */
  pool_title?: string | null;
  /** A fit: how closely it matches each base audio track. */
  best_base?: BestBase | null;
  facts?: Facts | null;
  suggested: Record<string, string>;
  needs: Record<string, string>;
  hints: { text: string; actions: Action[] }[];
  original: boolean;
  base: boolean;
}

/** `follow`, `follow_speech`, `base_subs`, `speech`, `manual`, `pass_through`. */
export interface SubSyncView { method: string; auto: boolean; offset_ms: number; forced: boolean; base_subs: boolean }

export interface Group {
  source: number;
  file_name: string;
  base: boolean;
  kind: 'container' | 'audio' | 'subtitles';
  title: string;
  caption: string;
  rows: Row[];
}

export interface TrackRoles {
  groups: Group[];
  counts: { tracks: number; in_output: number; dropped: number; with_suggestions: number; suggested_values: number; needs: number };
  confirmed: boolean;
  original_lang?: string | null;
  chapters: string;
  chapter_options: { value: string; label: string }[];
  warnings: Warning[];
  order: { follows_rules: boolean; checks: string[]; arranged: string[] };
  /** Fits whose reference is still the unchecked guess: the screen runs the reference check. */
  reference_check_pending?: string[];
  /** Output audio with no known bitrate: the screen measures it. */
  bitrate_missing?: string[];
}

export type StepState = 'not_started' | 'in_progress' | 'needs_you' | 'blocked' | 'done' | 'needs_rerun';
export interface Step { id: string; name: string; state: StepState; text: string; count?: number | null; progress?: number | null; }
export interface Workflow { steps: Step[]; current: number; }

export interface Stage { name: string; state: 'running' | 'done' | 'failed' | 'cancelled'; started_ms: number; ended_ms?: number | null; fraction?: number }

export interface Job {
  id: number; kind: string; label: string; state: string; progress: number; message: string;
  created_ts: number; started_ts?: number | null; finished_ts?: number | null; error?: string | null; actor: string;
  track?: string | null; stages?: Stage[]; result?: any;
  /** The running tool's own progress and when the job last reported. */
  detail?: import('./jobtiming').JobDetail | null; updated_ms?: number | null;
}

export interface ToolRun {
  n: number; program: string; command: string; started_ms: number; secs?: number | null; exit_code?: number | null;
  outcome?: string | null; lines: { stream: 'out' | 'err' | string; text: string }[]; trimmed: number;
}
export interface JobLog { job: number; state: string; stages: Stage[]; runs: ToolRun[]; dropped_runs: number; text: string; error?: string | null }

export type LogLevel = 'error' | 'warn' | 'info' | 'debug' | 'trace';
export interface LogLine { seq: number; ts_ms: number; level: LogLevel; area: string; message: string; job?: number | null }

export interface CorpusMark { category: string; studio: string; decision: string; ts_ms: number; /** `<fit>#<candidate>`, for editing. */ key?: string }
export interface AppSettings { log_level: LogLevel; ads_corpus: boolean; mcp_session_log: boolean }

export interface Approval { id: number; op: string; kinds: string[]; summary: string; plain?: any; actor: string; state: string; job_id?: number | null; created_ts?: number }

export interface Branch { changes: number; first: string; tip: number; tip_text: string }
export interface HistoryEntry { id: number; ts: number; actor: 'you' | 'claude' | 'auto'; text: string; current: boolean; batch?: string | null; checkpoint?: boolean; branches?: Branch[] }
export interface ClaudeSession { batch: string; changes: number; first_ts?: number; last_ts?: number; texts: string[] }
export interface Activity {
  undo?: string | null;
  redo?: string | null;
  history: HistoryEntry[];
  other_branch_nodes: number;
  approvals_pending: number;
  claude: {
    changes: { id: number; ts: number; text: string; batch?: string | null }[];
    jobs: { id: number; label: string; progress: number }[];
    requests: { id: number; summary: string; op: string }[];
    sessions?: ClaudeSession[];
    last_ts?: number | null;
  };
}

export interface AppInfo {
  version: string;
  project?: string | null;
  mcp: { state: 'off' } | { state: 'running'; url: string } | { state: 'failed'; error: string };
  mcp_port: number;
  claude_command: string;
  allow_claude_approve: boolean;
  season?: string | null;
  mcp_token?: string;
  mcp_enabled?: boolean;
  audio?: { device: string; name?: string | null; chosen?: string | null };
  video_preview?: boolean;
  /** The video below the page, seen through a hole. */
  video_under_page?: boolean;
}

export interface PoolSource {
  id: number; path: string; kind: string; base: boolean; duration_secs?: number | null; chapters: number; fonts: number;
  /** The file is gone from its path (Relink…). */
  missing?: boolean;
  streams: { track: string; kind: Kind; codec: string; lang: string; title?: string | null; channels?: number | null; bitrate_kbps?: number | null }[];
}

// Step screens (crates/core/src/api/steps.rs).

export interface Section { start_secs: number; end_secs: number; offset_secs: number; speed: number; ratio?: string | null; tempo: boolean; pitch?: string | null; confidence: 'high' | 'medium' | 'low'; median_psr: number }
export interface SpeedRow { index: number; ref_start: number; ref_end: number; speed: number; ratio?: string | null; pitch_class?: string | null; pitch_measured_st?: number | null; pitch_if_resampled_st?: number | null; confidence: number }
export interface Edit { at_secs: number; secs: number; category?: string | null; state?: string; place?: 'intro' | 'tail' | 'inside'; gain_db?: number | null }
/** One stage of a dub's sync. */
export interface SyncStage { name: 'match' | 'edits' | 'ads' | 'ends' | 'check'; state: 'waiting' | 'running' | 'done' | 'failed' | 'skipped' | 'stale'; progress?: number; words: string; job?: number }

export interface FitSummary {
  track: string;
  kind: 'audio' | 'subtitles';
  name: string;
  reference?: string;
  reference_track?: string;
  file?: string;
  state: 'not_analyzed' | 'running' | 'analyzed' | 'failed';
  job?: { id: number; kind?: string; progress: number; stage: string };
  error?: string;
  error_detail?: string | null;
  sections?: Section[];
  confidence?: { word: 'high' | 'medium' | 'low'; min_psr: number; open_boundary: boolean };
  speed?: { kind: 'same' | 'constant' | 'variable'; ratio?: string | null; fps?: string | null; measured: boolean; changed_sections: number; ratios: string[]; tempo: boolean; rows: SpeedRow[] };
  edits?: { cuts: Edit[]; fills: Edit[]; mutes: Edit[]; silences: Edit[]; speed: any[]; end?: { kind: 'open' | 'kept' | 'kept_silence' | 'filled' | 'silence' | 'cut'; past_secs?: number | null; dub_more_secs?: number | null } };
  ads?: { category: string; at_secs: number; secs: number; placement: string; action: string; text: string; by: string }[];
  reencoded?: { whole_track: boolean; secs?: number | null; percent?: number | null; pieces?: number };
  to_check?: number;
  open?: { suggestions: number; needs: number };
  /** Match, Edits, Ads, Start / end. */
  stages?: SyncStage[];
  /** The start / end check: stretches where the dub sounds over a silent base. */
  ends?: [number, number][] | null;
  /** The predicted final sync, judged with the project's tolerance. */
  predicted?: Predicted;
  duration_secs?: number;
  // subtitles
  follows?: string;
  /** The fitted audio this sync waits for: its analysis syncs these subtitles. */
  waits_for?: string;
  method?: string | null;
  sync_method?: string;
  shifts_secs?: number[];
  confidence_before?: number | null;
  confidence_after?: number | null;
  regions?: number;
  /** A subtitle track's ad scan (Sync's Ads column). */
  sub_ads?: SubAdsSummary;
}

/** A subtitle track's ad scan in the summary. */
export interface SubAdsSummary { scanned: boolean; image: boolean; running: boolean; found: number; open?: number; removed?: number; kept?: number; cues?: number }
export interface PredictedStretch { start_secs: number; end_secs: number; kind: 'jump' | 'wander' | 'unsure'; offset_ms: number; total_ms: number; levels_ms: number[]; to_end: boolean; over: boolean; words: string; fix?: { option: string; frames: number; residual_ms: number; reencoded_secs?: number | null } | null }
export interface Predicted { words: string; worst_ms: number; tolerance_ms: number; over: number; frame_ms: number; stale: boolean; note?: string | null; stretches: PredictedStretch[] }
export interface Summary { tracks: FitSummary[]; ads_detection: { ran: boolean }; analyzed: number; total: number }

export interface ReviewOption { name: string; recommended: boolean; chosen?: boolean; possible: boolean; reencoded_secs?: number | null; delta_secs?: number | null; detail?: string }
export interface ReviewItem {
  key: string;
  track: string;
  track_name: string;
  state: 'suggested' | 'needs' | 'confirmed' | 'changed' | 'rejected' | 'check';
  start_secs: number;
  end_secs: number;
  kind: string;
  template: string;
  numbers: Record<string, any>;
  options: ReviewOption[];
  counts: boolean;
  badge?: number;
  region?: string;
  transcript?: string | null;
  claude?: boolean;
  whole_track?: boolean;
  /** Saved to the ad corpus. */
  corpus?: CorpusMark | null;
  /** Where an ad verdict came from and the keyword verdict next to an LLM's. */
  verdict?: Verdict | null;
}
export interface ReviewList { /** The in-app LLM classifier's last run per track. */ ad_classifier?: ClassifierRun[]; /** Items kept apart from their moment, saved in the project. */ apart?: string[]; items: ReviewItem[]; counts: { to_check: number; suggestions: number; needs: number; confirmed: number; rejected: number; notes: number; all: number } }

export interface QcStretch { words: string; start_secs: number; end_secs: number; kind: 'jump' | 'wander' | 'unsure'; total_ms: number; over: boolean; review?: number | null; accepted?: string | null; actions: string[] }
/** One original bed (fill or mute) against the dub over the same span. */
export interface QcBed {
  start_secs: number; end_secs: number; bed_db: number; dub_db: number; delta_db: number; over: boolean; words: string; match_words: string; actions: string[];
  /** Kept as a natural change, with this reason (stored with the piece). */
  kept?: string | null;
  /** Kept before, but the piece has moved since: the old reason and the words. */
  kept_stale?: string | null; stale_words?: string | null;
}
export interface QcLine { check: string; name: string; status: 'pass' | 'info' | 'warn' | 'fail'; text: string; value?: number | null; limit?: string | null; at_secs: number[]; actions: string[]; detail: string; parts?: string[]; stretches?: QcStretch[]; beds?: QcBed[] }
export interface Piece { start_secs: number; end_secs: number; secs: number; why: string; edit?: { kind: string; at_secs: number; secs: number; gain_db?: number | null; category?: string | null; intro: boolean } | null }
export interface Blocker { text: string; kind: string; action?: { label: string; step?: number; route?: string }; detail?: string }
export interface RenderFit {
  track: string;
  name: string;
  format?: string | null;
  kind?: 'same_fps' | 'retime' | 'variable';
  state?: 'not_analyzed' | 'not_rendered' | 'rendered' | 'rendering' | 'blocked';
  runtime_secs?: number;
  encoder?: { name: string; words: string; stand_in: boolean };
  plan?: {
    whole_track: boolean; copied_secs?: number; reencoded_secs: number; percent: number; pieces?: Piece[]; cuts?: { at_secs: number; secs: number; category?: string | null }[];
    why?: { kind: 'variable' | 'speed'; sections?: number; fps?: string | null; ratio?: string };
  };
  blocked?: Blocker[];
  decisions?: { suggestions: number; needs: number; confirmed: number };
  output_name?: string;
  overwrites?: boolean;
  rendered?: { file: string; ts?: number | null };
  qc?: { overall: 'pass' | 'info' | 'warn' | 'fail'; lines: QcLine[] };
  provenance?: { line: string; stand_in: boolean };
  job?: { id: number; kind: string; progress: number; stage: string };
  /** The last render failed: what is missing, in words. */
  error?: string; error_tools?: boolean; error_detail?: string | null;
  /** The outro review item a "pad with silence" fix resolves. */
  tail_review?: number | null;
  /** A small constant drift: both plans with numbers. */
  drift?: DriftPlans | null;
  /** Act-break pauses of the analysis. */
  pauses?: ActBreakPause[];
  /** Edited since its render: its checks are old. */
  changed_since?: { words: string; at?: number | null } | null;
}
export interface RenderOverview { fits: RenderFit[]; qc_failed: string[]; rendered: number; /** What the mux writes per subtitle track. */ subtitles?: SubRender[] }
/** One subtitle track in Render's Subtitles section. */
export interface SubRender {
  track: string; name: string; format: string; image: boolean; kept: boolean; sync: string; offsets_secs: number[];
  sections?: { start: number; end: number; cues: number; offset_ms: number; level: string }[];
  cues: number; retimed: number; hand_edits?: string[]; dropped: number;
  edited?: { cue: number; text: string; was?: string }[]; deleted?: { cue: number; text: string }[];
  ads?: { kind: string; state: string; cues: number[]; text: string }[]; ads_scanned: boolean;
  checks?: { kind: string; count: number; words: string; cues?: number[]; level: 'warn' | 'info' }[];
  write: 'copied' | 'shifted' | 'rewritten' | string; write_words: string;
  fonts?: { name: string; status: string; cues: number }[];
  title: string; lang: string; default: boolean; forced: boolean; changed_since?: string | null;
}

export interface Finding { severity: 'info' | 'warn' | 'error'; rule: string; text: string; detail?: string; action?: string }
export interface OutTrack {
  n: number; out_id: number; kind: 'video' | 'audio' | 'subtitles' | 'other'; name?: string | null; title?: string | null; lang: string; lang_name: string;
  default: boolean; forced: boolean; commentary: boolean; delay_ms?: number | null; origin: 'kept' | 'fitted' | 'synced' | 'compatibility copy';
  reencoded?: { whole_track: boolean; secs?: number | null } | null; video?: string | null; codec?: string | null; findings: Finding[]; track?: string | null;
  /** Where it comes from: the file by name, from the base, a synced subtitle's method and the dub it follows. */
  source?: string | null; from_base?: boolean; sync_method?: string | null; follows?: string | null;
}
export interface OutputPreview extends Partial<Extras> {
  release: string; file_name: string; mkv_title: string;
  naming: Record<string, any>; guessed: string[];
  /** Naming fields the base file name doesn't give: fill in before the mux. */
  naming_missing?: string[]; naming_missing_words?: string | null;
  tracks: OutTrack[]; findings: Finding[]; counts: { errors: number; notes: number };
  chapters: number; fonts: number; attachments: number; statistics_tags: boolean; ids: { imdb?: string | null; tmdb?: string | null; tvdb?: string | null };
  output_exists: boolean;
  after_mux?: {
    file_name: string; errors: number; notes: number; qc_override?: string | null; tracks: { name: string; kind: string; pass: boolean; median_ms?: number | null; confidence?: number | null }[];
    mediainfo?: MiSummary | null; mediainfo_error?: string | null; mediainfo_checks?: MiCheck[]; retitled_words?: string | null;
  } | null;
  // The naming form.
  suggested?: NamingView['suggested']; conflicts?: NamingView['conflicts']; naming_form?: NamingView['naming_form'];
  name_parts?: NamingView['name_parts']; naming_findings?: NamingView['naming_findings']; naming_rules?: string;
  audio_field?: NamingView['audio_field'];
  command: string;
}

// Cover, chapters, tags and fonts on Mux.
export interface CoverLine { slot: 'portrait' | 'landscape'; from: 'file' | 'base' | 'frame'; from_words: string; auto?: boolean; name: string; mime: string; width: number; height: number; bytes: number }
export interface ChapterLine { n: number; start: number; time: string; name: string; lang: string; name_uk?: string | null; note?: string | null; scene?: { on_start: boolean; frames_off: number; start?: number | null; words: string } | null }
export interface TagLine { target: string; target_words: string; level?: number | null; name: string; value: string; base_value?: string | null; state: 'kept' | 'edited' | 'stripped' | 'added' | 'app'; junk?: string | null }
export interface FontLine { name: string; status: 'attached' | 'system' | 'missing' | 'unused'; from?: string | null; tracks: string[]; uses?: { track: string; cues: number }[]; file?: string | null }
export interface AttachLine { name: string; mime: string; from: string; kind: 'font' | 'cover' | 'other'; kept: boolean; id?: number | null }
export interface JunkLine { kind: 'tag' | 'attachment'; target: string; target_words: string; name: string; value: string; reason: string; id?: number | null; already: boolean }
export interface ChapterSource { id: number; from: string; file_name: string; chapters: number; base: boolean; chosen: boolean }
export interface Extras {
  cover: CoverLine[]; base_images: { id: number; name: string; mime: string; bytes: number }[];
  chapters_from: string; chapters_from_words: string; chapters_edited: boolean; chapter_list: ChapterLine[];
  /** Every source with chapters, the base first. */
  chapter_sources?: ChapterSource[];
  tags: TagLine[]; fonts_report: FontLine[]; attachments_list: AttachLine[]; junk: JunkLine[];
  /** The scene threshold the chapters were checked with. */
  scene_threshold?: number;
  partial?: string | null; done?: string;
}
