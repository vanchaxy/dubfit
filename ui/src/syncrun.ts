// Starting, stopping and re-running Sync (the "Sync N dubs…" button):
// every dub's analyse job with the What runs options (its ad
// detection runs in that job after the match) and the subtitle
// syncs that don't wait for a dub.

import { call } from './bridge';
import { go, loadStep, run, toast } from './actions';
import type { FitSummary, Summary } from './model';
import { get, savePref, set } from './store';
import { setEd } from './editor/state';
import { analyzeArgs, type RunOptions } from './syncwords';

export function setRunOpts(p: Partial<RunOptions>) {
  const o = { ...get().runOpts, ...p };
  savePref('runOpts', o);
  set({ runOpts: o });
}

/** Subtitle tracks that sync on their own (not following a dub, which
 * syncs them when its analysis finishes). */
function ownSubs(tracks: FitSummary[]): FitSummary[] {
  return tracks.filter((t) => t.kind === 'subtitles' && !t.waits_for && !t.follows && t.sync_method !== 'follow');
}

/** Starts Sync for `only` (or every dub) with the current options. */
export async function startSync(only?: string[]) {
  const o = get().runOpts;
  const sum = await call<Summary>('analysis_summary').catch(() => null);
  const tracks = sum?.tracks ?? [];
  const fits = tracks.filter((t) => t.kind === 'audio' && (!only || only.includes(t.track)));
  let started = 0;
  if (o.match) {
    for (const f of fits) {
      if (f.state === 'running') continue;
      const r = await run('analyze_sync', analyzeArgs(f.track, o));
      if (r !== undefined) started++;
    }
  }
  // Ads only (no new match): their own job on each analysed dub.
  if (!o.match && o.ads) for (const f of fits.filter((x) => x.state === 'analyzed')) await run('ads_detect', { track: f.track, llm: o.llm ? undefined : false });
  if (o.subs && !only) for (const t of ownSubs(tracks)) await run('subsync_run', { track: t.track });
  if (o.ads && !only && tracks.some((t) => t.kind === 'subtitles')) await run('subtitle_ads_detect', {});
  if (started) toast(`Syncing ${started} ${started === 1 ? 'dub' : 'dubs'} — Check fills as they finish`);
  await loadStep('sync');
}

/** Stop: the dub's running jobs only (its match or its ads). */
export async function stopDub(f: FitSummary) {
  const ids = new Set<number>();
  for (const s of f.stages ?? []) if ((s.state === 'running' || s.state === 'waiting') && s.job) ids.add(s.job);
  if (f.job) ids.add(f.job.id);
  for (const j of get().jobs) if (j.track === f.track && (j.state === 'running' || j.state === 'queued')) ids.add(j.id);
  for (const id of ids) await run('job_cancel', { id });
}

/** Stop all: every running or queued sync job of the project. */
export async function stopAll() {
  const kinds = ['analyze', 'ads', 'subsync', 'speech', 'subads'];
  for (const j of get().jobs.filter((x) => (x.state === 'running' || x.state === 'queued') && kinds.includes(x.kind))) await run('job_cancel', { id: j.id });
}

/** Check: step 4's Moments filtered to this dub. */
export function checkDub(track: string) {
  setEd({ mDub: track, mFilter: 'all', leftTab: 'moments', moment: null, momentTracks: [], unticked: [] });
  set({ selected: track });
  go('check');
}

let pending: ReturnType<typeof setTimeout> | null = null;
/** Re-reads the stages while Sync is open (job progress events, at most
 * every 2 s: the summary opens each fit). */
export function syncProgress() {
  if (get().route !== 'sync' || pending) return;
  pending = setTimeout(async () => {
    pending = null;
    const summary = await call<Summary>('analysis_summary').catch(() => null);
    if (summary && get().route === 'sync') set({ summary });
  }, 2000);
}
