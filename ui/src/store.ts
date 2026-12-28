// App state: one object, replaced on every change; components re-render
// through `useStore`.

import { useEffect, useState } from 'preact/hooks';
import type { SeasonInfo, ToolsStatus } from './words4';
import type { Activity, AppInfo, AppSettings, Approval, Job, LogLine, OutputPreview, PoolSource, RenderOverview, ReviewList, Summary, TrackRoles, Workflow } from './model';
import type { LogView } from './logs';
import type { TaskFilter } from './tasks';
import type { Drawer, Route } from './shellwords';
import type { Diag } from './intake';
import { DEFAULT_RUN, type RunOptions } from './syncwords';
import type { SettingsTab } from './settingswords';
import type { Glance, ReleaseCheckReply } from './homewords';
import type { Ask } from './ask';

export type ThemePref = 'system' | 'dark' | 'light';
export type { Drawer, Route } from './shellwords';
/** A popover from the top bar: the Claude panel or the approvals list. */
export type Popover = 'claude' | 'approvals' | null;

export interface State {
  info: AppInfo | null;
  project: string | null;
  workflow: Workflow | null;
  roles: TrackRoles | null;
  pool: PoolSource[];
  activity: Activity | null;
  jobs: Job[];
  /** This computer's history per kind of job (`job_times`). */
  jobTimes: Record<string, import('./jobtiming').KindTimes>;
  approvals: Approval[];
  /** Approvals shown as dialogs (pending, newest last). */
  dialog: Approval[];
  route: Route;
  selected: string | null;
  focusField: string | null;
  theme: ThemePref;
  details: boolean;
  /** The open drawer from the status bar, one at a time. */
  drawer: Drawer | null;
  /** The drawers' height in px (dragged by the top edge, remembered);
   * null = 45 % of the window. */
  drawerH: number | null;
  /** The open top-bar popover. */
  popover: Popover;
  inspectorOpen: boolean;
  compact: boolean;
  /** `approval`: the toast of a request that arrived by itself, with Open. */
  toast: { text: string; error: boolean; approval?: number } | null;
  /** Gated requests of the user's own clicks in flight (their dialog opens at once). */
  asking: number;
  busy: number;
  loaded: boolean;
  /** Step screens' data (analysis_summary, review_items, render_overview, output_preview). */
  summary: Summary | null;
  review: ReviewList | null;
  renderOv: RenderOverview | null;
  preview: OutputPreview | null;
  previewError: string | null;
  /** Check: the option picked per moment or item key. */
  choice: Record<string, string>;
  acceptAll: boolean;
  dialogAccept: boolean;
  /** Mux: the open tab. */
  muxTab: 'naming' | 'extras' | 'after';
  /** Render: the fit whose checks show; Mux: the naming form. */
  renderSel: string | null;
  naming: Record<string, any>;
  dismissed: string[];
  /** Season dashboard: season_status, season_info, the active template;
   * the apply jobs by episode. */
  season: { status: any; info: SeasonInfo; template: any } | null;
  seasonJobs: Record<string, { id: number; progress: number; stage: string }>;
  /** Settings: open over the current screen, and its section. */
  settings: boolean;
  settingsTab: SettingsTab;
  /** App-wide settings (log level, ad corpus, MCP session log). */
  appSettings: AppSettings | null;
  tools: ToolsStatus | null;
  /** The shortcut sheet (?). */
  sheet: boolean;
  /** Home: the recent rows' facts (`app_recent`); the last
   * "Check an existing MKV" result. */
  recentGlance: Glance[] | null;
  ruleCheck: ReleaseCheckReply | null;
  /** A task shown in the Details panel (its error in full). */
  detailJob: Job | null;
  /** The MediaInfo dialog (Season, Sources): an episode's muxed file or
   * a source file. */
  mediainfoView: { ep?: string; path?: string; title?: string } | null;
  /** Tasks drawer: the selected task, the filter, Show all. */
  taskSel: number | null;
  taskFilter: TaskFilter;
  tasksAll: boolean;
  /** Logs drawer: kept lines, the view's filters, paused at a sequence
   * number, the last sequence number seen with the tab open. */
  logs: LogLine[];
  logView: LogView;
  logPaused: number | null;
  logSeen: number;
  /** 1 Base and sources: the file in the inspector (source id), each
   * file's import check by path. */
  intakeSel: number | null;
  diags: Record<string, Diag>;
  /** 3 Sync: the run's options (What runs, remembered). */
  runOpts: RunOptions;
  /** The open question of `askConfirm` / `askText`. */
  ask: Ask | null;
}

const pref = <T,>(k: string, d: T): T => {
  try {
    const v = localStorage.getItem('df.' + k);
    return v === null ? d : (JSON.parse(v) as T);
  } catch {
    return d;
  }
};
export const savePref = (k: string, v: unknown) => {
  try {
    localStorage.setItem('df.' + k, JSON.stringify(v));
  } catch {
    /* storage unavailable */
  }
};

const compact = typeof window !== 'undefined' && window.innerWidth < 1500;

let state: State = {
  info: null, project: null, workflow: null, roles: null, pool: [], activity: null, jobs: [], jobTimes: {}, approvals: [], dialog: [],
  route: 'home', selected: null, focusField: null,
  theme: pref<ThemePref>('theme', 'system'),
  details: pref('details', false),
  drawer: null,
  drawerH: pref<number | null>('drawerH', null),
  popover: null,
  inspectorOpen: !compact,
  compact,
  toast: null, asking: 0, busy: 0, loaded: false, muxTab: 'naming',
  summary: null, review: null, renderOv: null, preview: null, previewError: null,
  choice: {}, acceptAll: false, dialogAccept: false,
  renderSel: null, naming: {}, dismissed: [],
  season: null, seasonJobs: {}, settings: false, settingsTab: 'tools', appSettings: null, tools: null, sheet: false, recentGlance: null, ruleCheck: null, detailJob: null, mediainfoView: null,
  taskSel: null, taskFilter: 'all', tasksAll: false,
  logs: [], logView: { level: 'info', areas: [], search: '', job: null }, logPaused: null, logSeen: 0,
  intakeSel: null, diags: {},
  runOpts: { ...DEFAULT_RUN, ...pref<Partial<RunOptions>>('runOpts', {}) },
  ask: null,
};
const subs = new Set<() => void>();

export function get(): State {
  return state;
}

export function set(p: Partial<State> | ((s: State) => Partial<State>)) {
  state = { ...state, ...(typeof p === 'function' ? p(state) : p) };
  subs.forEach((f) => f());
}

export function useStore(): State {
  const [, force] = useState(0);
  useEffect(() => {
    const f = () => force((n) => n + 1);
    subs.add(f);
    return () => {
      subs.delete(f);
    };
  }, []);
  return state;
}
