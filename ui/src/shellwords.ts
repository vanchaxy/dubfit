// The app shell in words: the six steps
// from `workflow_status`'s seven, the routes, the status bar's content per
// screen, the drawers, the History rows and the approvals list. Pure,
// tested in shellwords.test.ts.

import type { Activity, Approval, HistoryEntry, Job, LogLine, Step, StepState, Workflow } from './model';

/** The six step screens, then the app screens. Check holds the
 * timeline: there is no separate editor route any more. */
export type StepRoute = 'intake' | 'roles' | 'sync' | 'check' | 'render' | 'mux';
/** `settings` is not a screen: `go('settings')` opens Settings over the
 * current one. `rulecheck`: Home's MKV check result. */
export type Route = StepRoute | 'home' | 'season' | 'settings' | 'rulecheck';

export const STEPS: { n: number; route: StepRoute; name: string }[] = [
  { n: 1, route: 'intake', name: 'Base and sources' },
  { n: 2, route: 'roles', name: 'Track roles' },
  { n: 3, route: 'sync', name: 'Sync' },
  { n: 4, route: 'check', name: 'Check' },
  { n: 5, route: 'render', name: 'Render + QC' },
  { n: 6, route: 'mux', name: 'Mux' },
];

/** The step a route belongs to (1–6), null for the app screens. */
export function stepOf(r: Route): number | null {
  return STEPS.find((s) => s.route === r)?.n ?? null;
}

/** Ctrl+1 … Ctrl+6; anything else (Ctrl+7 too) is not a step. */
export function stepKey(key: string): StepRoute | null {
  return /^[1-6]$/.test(key) ? STEPS[Number(key) - 1].route : null;
}

/** Old route names (and the old step numbers of the seven-step stepper)
 * open their current step. */
export function routeOf(r: string | number): Route {
  if (typeof r === 'number') return (['intake', 'intake', 'roles', 'sync', 'check', 'render', 'mux'] as Route[])[r - 1] ?? 'intake';
  switch (r) {
    case 'base': case 'sources': return 'intake';
    case 'analyze': return 'sync';
    case 'review': case 'editor': return 'check';
    case 'intake': case 'roles': case 'sync': case 'check': case 'render': case 'mux':
    case 'home': case 'season': case 'settings': case 'rulecheck':
      return r;
    default: return 'home';
  }
}

/** The route to open a project on: the first step not done, never past
 * Track roles (the later steps are reached by hand). */
export function firstRoute(w: Workflow | null): StepRoute {
  return !w || w.current <= 2 ? 'intake' : 'roles';
}

export type Glyph = '✓' | '●' | '!' | '○' | '×' | '▸';
export interface SixStep { n: number; route: StepRoute; name: string; state: StepState; glyph: Glyph; word: string; sub: string; progress: number | null }

const RANK: Record<StepState, number> = { blocked: 0, not_started: 1, in_progress: 2, needs_you: 3, needs_rerun: 4, done: 5 };

export const GLYPH: Record<StepState, { glyph: Glyph; word: string; cls: string }> = {
  done: { glyph: '✓', word: 'done', cls: 'ok' },
  needs_you: { glyph: '●', word: 'open', cls: 'open' },
  needs_rerun: { glyph: '!', word: 'needs a look', cls: 'warn' },
  in_progress: { glyph: '▸', word: 'running', cls: 'acc' },
  not_started: { glyph: '○', word: 'not started', cls: 'muted' },
  blocked: { glyph: '×', word: 'blocked', cls: 'err' },
};

/** `workflow_status`'s seven steps as the six of the top bar:
 * base and sources are one step (the less advanced state; the base's line
 * until a base is chosen, then the sources'), analysis is Sync, review is
 * Check. Without a project every step is "not started". */
/** The core's step lines name the seven steps of MCP and the CLI
 * ("Waits for Review", "Next: Analyze …"); the GUI says its own step
 * names. */
export const v3Words = (t: string) => t.replace(/\bAnalyze\b/g, 'Sync').replace(/\bReview\b/g, 'Check');

/** The job kinds behind a running step (the core's `workflow_status`). */
const STEP_JOBS: Record<string, string[]> = {
  sync: ['analyze', 'subsync', 'ads', 'speech', 'edl'],
  render: ['render', 'retime', 'qc'],
  mux: ['mux'],
};

/** A running step's percent from the live jobs (progress events update
 * them between `workflow_status` calls): the mean of the running ones,
 * queued ones left out. */
export function liveProgress(route: string, jobs: Job[]): number | null {
  const kinds = STEP_JOBS[route];
  if (!kinds) return null;
  const run = jobs.filter((j) => j.state === 'running' && kinds.includes(j.kind));
  if (!run.length) return null;
  return run.reduce((a, j) => a + Math.max(0, Math.min(1, j.progress)), 0) / run.length;
}

/** The step line without the core's "In progress · N %" (the bar shows the
 * live percent once). */
export const withoutPercent = (t: string) => t.replace(/^In progress · \d+ %( · )?/, '').replace(/^In progress$/, '') || 'running';

export function sixSteps(w: Workflow | null, jobs: Job[] = []): SixStep[] {
  const by = (id: string, i: number): Step | undefined => w?.steps.find((s) => s.id === id) ?? w?.steps[i];
  const base = by('base', 0), sources = by('sources', 1);
  let first: Step | undefined;
  if (base && sources) {
    const state = RANK[base.state] <= RANK[sources.state] ? base.state : sources.state;
    first = { ...sources, state, text: base.state === 'done' ? sources.text : base.text, progress: base.state === 'done' ? sources.progress : base.progress };
  } else first = base ?? sources;
  const src = [first, by('roles', 2), by('analyze', 3), by('review', 4), by('render', 5), by('mux', 6)];
  return STEPS.map((d, i) => {
    const st = src[i];
    const state: StepState = st?.state ?? 'not_started';
    const g = GLYPH[state];
    let sub = !w ? 'open a project' : !st || st.text === '—' ? 'waiting' : v3Words(st.text);
    let progress = st?.progress ?? null;
    if (state === 'in_progress') {
      sub = withoutPercent(sub);
      progress = liveProgress(d.route, jobs) ?? progress;
    }
    return { n: d.n, route: d.route, name: d.name, state, glyph: g.glyph, word: g.word, sub, progress };
  });
}

// ------------------------------------------------------------ status bar

/** One line for screens without a playhead. */
export const NOTES: Record<Route, string> = {
  home: 'No project open',
  intake: 'Probing reads each file once; demuxed streams are cached for Sync',
  roles: 'Every change here is one undo step',
  sync: 'Sync runs in the background; whisper runs one dub at a time',
  check: 'Every decision is one undo step; nothing is rendered until Render',
  render: 'Renders run in the background; you can keep working in Check',
  mux: 'Mux needs every dub rendered and its checks passing (or a reason)',
  season: 'Season open',
  settings: 'Changes apply at once',
  rulecheck: 'Checked without a project; nothing is written',
};

/** The status bar's note while Settings is open over a screen. */
export function settingsNote(route: Route): string {
  const st = STEPS.find((x) => x.route === route);
  const over = st ? st.name : route === 'season' ? 'the season' : route === 'rulecheck' ? 'the MKV check' : 'Home';
  return `Settings open over ${over}`;
}

export interface TimeStatus { playhead: string; selection: string; snap: string; hearing: string }
export type StatusLeft = { kind: 'time'; time: TimeStatus } | { kind: 'note'; note: string };

/** The status bar's left part: the timeline's playhead, selection, snap
 * and hearing on a screen with a timeline, else the screen's note. */
export function statusLeft(route: Route, project: boolean, time: TimeStatus | null, note?: string | null): StatusLeft {
  if (route === 'check' && time) return { kind: 'time', time };
  if (note) return { kind: 'note', note };
  if (!project && route !== 'season' && route !== 'settings' && route !== 'rulecheck') return { kind: 'note', note: NOTES.home };
  if (route === 'home') return { kind: 'note', note: 'Home · the open project stays open (top bar)' };
  return { kind: 'note', note: NOTES[route] };
}

const isRunning = (j: Job) => j.state === 'running' || j.state === 'queued';

/** "Tasks · 2 running", "Tasks · 1 failed", "Tasks". */
export function tasksEntry(jobs: Job[]): string {
  const r = jobs.filter(isRunning).length;
  if (r) return `Tasks · ${r} running`;
  return 'Tasks';
}

/** "Logs · 2 errors", "Logs · 1 warning", "Logs": the lines since the
 * Logs drawer was last open. */
export function logsEntry(logs: LogLine[], seen: number): { text: string; cls: string } {
  const fresh = logs.filter((l) => l.seq > seen);
  const e = fresh.filter((l) => l.level === 'error').length;
  if (e) return { text: `${e} ${e === 1 ? 'error' : 'errors'}`, cls: 'err' };
  const w = fresh.filter((l) => l.level === 'warn').length;
  if (w) return { text: `${w} ${w === 1 ? 'warning' : 'warnings'}`, cls: 'warn' };
  return { text: '', cls: '' };
}

/** The background work: the running task with its percent
 * ("▸ Render · Studio D 61 %"), and how many more run. */
export function backgroundWork(jobs: Job[], name: (j: Job) => string): string | null {
  const run = jobs.filter((j) => j.state === 'running');
  if (!run.length) return jobs.some((j) => j.state === 'queued') ? '○ waiting for a free worker' : null;
  const j = run[0];
  return `▸ ${name(j)} ${Math.round(j.progress * 100)} %${run.length > 1 ? ` · +${run.length - 1}` : ''}`;
}

// ------------------------------------------------------------ drawers

export type Drawer = 'tasks' | 'logs' | 'history';
export const DRAWER_MIN = 160;

/** Opening the open drawer closes it; another one switches. */
export const toggleDrawer = (cur: Drawer | null, d: Drawer): Drawer | null => (cur === d ? null : d);

/** The drawer's height: 160 px … window − 160 px; default 45 % of the window. */
export function clampDrawer(h: number | null | undefined, winH: number): number {
  const max = Math.max(DRAWER_MIN, winH - DRAWER_MIN);
  const v = h == null || !Number.isFinite(h) ? winH * 0.45 : h;
  return Math.round(Math.min(max, Math.max(DRAWER_MIN, v)));
}

// ------------------------------------------------------------ history

export interface HistRow {
  /** The node to go back to (a single change), or the session's batch. */
  id: number;
  batch: string | null;
  time: string;
  who: 'You' | 'Claude' | 'App';
  text: string;
  current: boolean;
  checkpoint: boolean;
  /** "Go back here", "Undo the session", or none on the current change. */
  act: 'Go back here' | 'Undo the session' | null;
  /** A Claude session's changes, newest first. */
  items: HistoryEntry[];
  branches: HistoryEntry['branches'];
}

export const clock = (ts?: number | null) => {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
};

const WHO: Record<HistoryEntry['actor'], HistRow['who']> = { you: 'You', claude: 'Claude', auto: 'App' };

/** History newest first: who made each change, and how to go back to it;
 * the consecutive changes of one Claude session are one row. */
export function historyRows(a: Activity | null): HistRow[] {
  const rows: HistRow[] = [];
  for (const h of a?.history ?? []) {
    const last = rows[rows.length - 1];
    if (h.actor === 'claude' && h.batch && last?.batch === h.batch) {
      last.items.push(h);
      last.current ||= h.current;
      continue;
    }
    const session = h.actor === 'claude' && !!h.batch;
    rows.push({
      id: h.id, batch: session ? h.batch! : null, time: clock(h.ts), who: WHO[h.actor] ?? 'App',
      text: h.checkpoint ? h.text.replace(/^Checkpoint: /, '') : h.text,
      current: h.current, checkpoint: !!h.checkpoint, act: null, items: [h], branches: h.branches,
    });
  }
  for (const r of rows) {
    if (r.batch && r.items.length > 1) {
      r.text = `Session: ${r.items.length} changes — ${r.items[r.items.length - 1].text}${r.items.length > 1 ? ' …' : ''}`;
      r.time = `${clock(r.items[r.items.length - 1].ts)}–${clock(r.items[0].ts)}`;
      r.act = 'Undo the session';
    } else {
      r.batch = null;
      r.act = r.current ? null : 'Go back here';
    }
  }
  return rows;
}

// ------------------------------------------------------------ approvals

export interface ApprovalRow { id: number; glyph: '!' | '✓' | '×'; cls: string; what: string; sub: string; pending: boolean }

/** What a request asks, in words. */
export function approvalWhat(a: Approval): string {
  const p = a.plain ?? {};
  if (p.what === 'render_batch') { const n = (p.renders ?? []).length; return `Render ${n} ${n === 1 ? 'dub' : 'dubs'}`; }
  if (p.what === 'render' && p.render) return `Render ${p.render.name}`;
  if (p.what === 'mux') return 'Mux the release file';
  if (p.what === 'overwrite') return 'Replace a file';
  if (p.what === 'delete') return 'Clear the project cache';
  if (a.kinds.includes('mux')) return 'Mux the release file';
  if (a.kinds.includes('render')) return 'Render';
  if (a.kinds.includes('delete')) return 'Delete files';
  const w = a.op.replace(/_/g, ' ');
  return w[0].toUpperCase() + w.slice(1);
}

/** The approvals list: pending first (oldest first), then the decided
 * ones newest first. */
export function approvalRows(list: Approval[]): ApprovalRow[] {
  const who = (a: Approval) => (a.actor === 'mcp' ? 'Claude' : 'you');
  const pending = list.filter((a) => a.state === 'pending').sort((x, y) => (x.created_ts ?? x.id) - (y.created_ts ?? y.id));
  const done = list.filter((a) => a.state !== 'pending').sort((x, y) => (y.created_ts ?? y.id) - (x.created_ts ?? x.id));
  return [
    ...pending.map((a) => ({ id: a.id, glyph: '!' as const, cls: 'warn', what: approvalWhat(a), sub: `${who(a)} · waiting`, pending: true })),
    ...done.map((a) => {
      const ok = a.state === 'approved' || a.state === 'done' || a.state === 'running';
      const at = clock(a.created_ts);
      return { id: a.id, glyph: ok ? '✓' as const : '×' as const, cls: ok ? 'ok' : 'err', what: approvalWhat(a), sub: `${who(a)} · ${ok ? 'approved' : a.state === 'denied' ? 'denied' : a.state}${at ? ' ' + at : ''}`, pending: false };
    }),
  ];
}

/** The dialogs to keep after a refresh: only those the user
 * opened, while they are still pending, with their latest data. A
 * request never opens by itself. */
export function openDialogs(dialog: Approval[], approvals: Approval[]): Approval[] {
  return dialog.flatMap((d) => {
    const now = approvals.find((a) => a.id === d.id);
    return now && now.state === 'pending' ? [now] : [];
  });
}

/** The toast for a request that arrived without the user's click
 * ("Claude asks to render 5 dubs"); null for the user's own (its dialog
 * is already open). */
export function arrivalToast(a: Approval, ownIds: number[]): string | null {
  if (a.state !== 'pending' || ownIds.includes(a.id)) return null;
  const what = approvalWhat(a);
  const lower = what[0].toLowerCase() + what.slice(1);
  return a.actor === 'mcp' ? `Claude asks to ${lower}` : `Waiting for your approval: ${lower}`;
}
