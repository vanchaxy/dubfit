// The Tasks drawer: one list in
// fixed sections, filters, retry and open-result mapping, stage chips and
// the tool log as text. Pure functions, tested in tasks.test.ts.

import type { Job, JobLog, Stage, ToolRun } from './model';

export type Section = 'running' | 'queued' | 'today' | 'earlier';
export const SECTION_WORD: Record<Section, string> = { running: 'Running', queued: 'Queued', today: 'Finished · today', earlier: 'Earlier' };
export const SECTIONS: Section[] = ['running', 'queued', 'today', 'earlier'];
export type TaskFilter = 'all' | 'running' | 'failed' | 'claude';
/** Rows shown before "Show all". */
export const SHOWN = 50;

export interface StateWord { glyph: string; word: string; cls: string; bar: string }
export function stateWord(state: string): StateWord {
  switch (state) {
    case 'running': return { glyph: '▸', word: 'Running', cls: 'acc', bar: '' };
    case 'queued': return { glyph: '○', word: 'Queued', cls: 'df-muted', bar: '' };
    case 'succeeded': return { glyph: '✓', word: 'Done', cls: 'ok', bar: 'df-bar--done' };
    case 'failed': return { glyph: '×', word: 'Failed', cls: 'err', bar: 'df-bar--failed' };
    case 'cancelled': return { glyph: '■', word: 'Cancelled', cls: 'df-muted', bar: '' };
    default: return { glyph: '!', word: 'Interrupted', cls: 'warn', bar: 'df-bar--failed' };
  }
}

const startOfDay = (now: number) => {
  const d = new Date(now * 1000);
  d.setHours(0, 0, 0, 0);
  return d.getTime() / 1000;
};

export function sectionOf(j: Job, now: number): Section {
  if (j.state === 'running') return 'running';
  if (j.state === 'queued') return 'queued';
  const t = j.finished_ts ?? j.started_ts ?? j.created_ts;
  return t >= startOfDay(now) ? 'today' : 'earlier';
}

/** Sort time inside a section: finished ones by when they finished (a
 * task that just finished lands on top), the others by start/creation. */
function when(j: Job): number {
  if (j.state === 'running') return j.started_ts ?? j.created_ts;
  if (j.state === 'queued') return j.created_ts;
  return j.finished_ts ?? j.started_ts ?? j.created_ts;
}

export function matches(j: Job, f: TaskFilter): boolean {
  if (f === 'running') return j.state === 'running' || j.state === 'queued';
  if (f === 'failed') return j.state === 'failed' || j.state === 'interrupted';
  if (f === 'claude') return j.actor === 'mcp';
  return true;
}

export function counts(jobs: Job[]): Record<TaskFilter, number> {
  return { all: jobs.length, running: jobs.filter((j) => matches(j, 'running')).length, failed: jobs.filter((j) => matches(j, 'failed')).length, claude: jobs.filter((j) => matches(j, 'claude')).length };
}

export interface TaskList { sections: { section: Section; jobs: Job[] }[]; shown: number; total: number }

/** The ordered list: sections in fixed order, newest first in each; at
 * most `SHOWN` rows unless `all`. */
export function taskList(jobs: Job[], f: TaskFilter, all: boolean, now = Date.now() / 1000): TaskList {
  const list = jobs.filter((j) => matches(j, f));
  const by: Record<Section, Job[]> = { running: [], queued: [], today: [], earlier: [] };
  for (const j of list) by[sectionOf(j, now)].push(j);
  let left = all ? Infinity : SHOWN;
  const sections: TaskList['sections'] = [];
  for (const s of SECTIONS) {
    const js = by[s].sort((a, b) => when(b) - when(a) || b.id - a.id).slice(0, Math.max(0, left));
    left -= js.length;
    if (js.length) sections.push({ section: s, jobs: js });
  }
  return { sections, shown: sections.reduce((a, x) => a + x.jobs.length, 0), total: list.length };
}

export function startedBy(j: Job): 'you' | 'Claude' | 'auto' {
  return j.actor === 'mcp' ? 'Claude' : j.actor === 'auto' ? 'auto' : 'you';
}

/** `m:ss`. */
export function mss(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

export function hhmm(ts?: number | null): string {
  if (!ts) return '—';
  const d = new Date(ts * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

/** What Retry calls: the job kind's own tool with its track; gated kinds
 * go to their step instead. */
export function retryOf(j: Job): { tool: string; args: Record<string, unknown> } | { route: string } | null {
  if (!['failed', 'cancelled', 'interrupted'].includes(j.state)) return null;
  const t = j.track ? { track: j.track } : {};
  switch (j.kind) {
    case 'analyze': return { tool: 'analyze_sync', args: t };
    case 'subsync': return j.track ? { tool: 'subsync_run', args: t } : null;
    case 'ads': return { tool: 'ads_detect', args: t };
    case 'qc': return { tool: 'qc_run', args: t };
    case 'speech': return j.track ? { tool: 'speech_timeline', args: t } : null;
    case 'transcribe': return { tool: 'ads_transcribe', args: t };
    case 'render': return { route: 'render' };
    case 'mux': return { route: 'mux' };
    case 'tools_install': return { route: 'settings' };
    default: return null;
  }
}

/** Where Open result goes. */
export function resultRoute(j: Job): { label: string; route: string } | null {
  if (j.state !== 'succeeded') return null;
  switch (j.kind) {
    case 'analyze': case 'ads': case 'subsync': case 'speech': case 'transcribe': return { label: 'Open the track', route: 'check' };
    case 'render': case 'qc': return { label: 'Show the checks', route: 'render' };
    case 'mux': return { label: 'Show the file', route: 'mux' };
    case 'season_apply': return { label: 'Open the season', route: 'season' };
    case 'tools_install': return { label: 'Show the tools', route: 'settings' };
    default: return null;
  }
}

export interface StageChip { name: string; glyph: string; cls: string; time: string; running: boolean }

/** Stage chips: ✓ done, ▸ running with its percent, × failed, ■ cancelled. */
export function stageChips(stages: Stage[], progress: number, nowMs = Date.now()): StageChip[] {
  return stages.map((s) => {
    const secs = ((s.ended_ms ?? nowMs) - s.started_ms) / 1000;
    const running = s.state === 'running';
    const g = running ? ['▸', 'acc'] : s.state === 'done' ? ['✓', 'ok'] : s.state === 'failed' ? ['×', 'err'] : ['■', 'df-muted'];
    return { name: stageWords(s.name), glyph: g[0], cls: g[1], time: running ? `${Math.round(progress * 100)} %` : mss(secs), running };
  });
}

/** A stage message as a chip label (first letter upper case). */
export function stageWords(s: string): string {
  const t = s.trim();
  return t ? t[0].toUpperCase() + t.slice(1) : t;
}

export function runStatus(r: ToolRun): string {
  if (!r.outcome) return 'running';
  if (r.exit_code !== null && r.exit_code !== undefined && r.secs != null) return `exit ${r.exit_code}, ${r.secs.toFixed(1)} s`;
  const o = r.outcome.replace(/_/g, ' ');
  return r.secs != null ? `${o} after ${r.secs.toFixed(1)} s` : o;
}

/** The whole tool log as text (Copy, Save log). */
export function logText(log: Pick<JobLog, 'runs' | 'dropped_runs'>): string {
  const out: string[] = [];
  if (log.dropped_runs) out.push(`… ${log.dropped_runs} earlier tool runs not kept …`);
  for (const r of log.runs) {
    out.push(`$ ${r.command} (${runStatus(r)})`);
    r.lines.forEach((l, k) => {
      if (k === 40 && r.trimmed) out.push(`… ${r.trimmed} lines trimmed …`);
      out.push(l.text);
    });
  }
  return out.join('\n') + (out.length ? '\n' : '');
}

/** "3 tool runs · live" / "deew exit code 1". */
export function logNote(log: Pick<JobLog, 'runs'> | null, running: boolean): string {
  const runs = log?.runs ?? [];
  if (!runs.length) return running ? 'live · no tool runs yet' : 'no tool runs';
  const n = `${runs.length} tool ${runs.length === 1 ? 'run' : 'runs'}`;
  const bad = runs.filter((r) => r.outcome && r.outcome !== 'ok').pop();
  if (running) return `live · ${n}`;
  return bad ? `${n} · ${bad.program} ${bad.exit_code != null ? `exit code ${bad.exit_code}` : bad.outcome!.replace(/_/g, ' ')}` : n;
}
