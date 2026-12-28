// Step 3 Sync in words: each dub's four stage cells,
// its result sentence and actions, the "can't be matched" row, the
// subtitle lines and the What runs options. Pure, tested in
// syncwords.test.ts.

import type { FitSummary, Row, SubAdsSummary, SyncStage } from './model';

const s2 = (x: number) => (x < 10 ? x.toFixed(2) : x.toFixed(1));

/** "late 2.79 → 3.43 s" over the matched sections (ref − dub < 0 = late). */
export function offsetRange(f: FitSummary): string {
  const v = (f.sections ?? []).map((x) => x.offset_secs);
  if (!v.length) return '—';
  const w = (o: number) => (Math.abs(o) < 0.0005 ? 'in sync' : `${o < 0 ? 'late' : 'early'} ${s2(Math.abs(o))} s`);
  const a = v[0], b = v[v.length - 1];
  if (Math.abs(a - b) < 0.0005) return w(a);
  if (Math.sign(a) === Math.sign(b) && Math.abs(a) >= 0.0005) return `${a < 0 ? 'late' : 'early'} ${s2(Math.abs(a))} → ${s2(Math.abs(b))} s`;
  return `${w(a)} → ${w(b)}`;
}

export interface Cell { text: string; cls: string; pct: number; bar: string }

const pct = (p?: number) => Math.round(Math.max(0, Math.min(1, p ?? 0)) * 100);

/** A stage cell: "✓ 2 sections", "▸ whisper 62 %", "waiting". */
export function stageCell(s: SyncStage | undefined): Cell {
  if (!s) return { text: 'waiting', cls: 'df-faint', pct: 0, bar: 'acc' };
  switch (s.state) {
    case 'done': return { text: `✓ ${s.words || 'done'}`, cls: 'ok', pct: 100, bar: 'ok' };
    case 'running': return { text: `▸ ${s.words || 'running'} ${pct(s.progress)} %`, cls: 'acc', pct: pct(s.progress), bar: 'acc' };
    case 'failed': return { text: `× ${s.words || 'failed'}`, cls: 'err', pct: 100, bar: 'err' };
    case 'skipped': return { text: `– ${s.words || 'not asked for'}`, cls: 'df-faint', pct: 0, bar: 'acc' };
    case 'stale': return { text: `! ${s.words || 'out of date'}`, cls: 'warn', pct: 100, bar: 'warn' };
    default: return { text: s.words === 'queued' ? 'queued' : 'waiting', cls: 'df-faint', pct: 0, bar: 'acc' };
  }
}

export const STAGES: SyncStage['name'][] = ['match', 'edits', 'ads', 'ends', 'check'];
export const STAGE_HEAD: Record<SyncStage['name'], string> = { match: 'Match', edits: 'Edits', ads: 'Ads', ends: 'Start / end', check: 'Sync check' };

/** What the UI knows on top of the core: ads asked for in this run but
 * not started yet (they start when the match is done), and the Start /
 * end check turned off. */
export interface Overlay { adsPending?: boolean; endsOff?: boolean }

/** The five cells of a dub, in order. */
export function stageCells(f: FitSummary, o: Overlay = {}): Cell[] {
  const by = new Map((f.stages ?? []).map((s) => [s.name, s]));
  return STAGES.map((n) => {
    let s = by.get(n);
    if (n === 'ads' && o.adsPending && s && (s.state === 'skipped' || s.state === 'stale')) s = { ...s, state: 'waiting', words: '' };
    if (n === 'ends' && o.endsOff && s && s.state !== 'running') s = { ...s, state: 'skipped', words: 'not asked for' };
    return stageCell(s);
  });
}

export type RowState = 'not_started' | 'queued' | 'running' | 'done' | 'failed' | 'cant_match';

/** The row's state: a match that found nothing is "can't be matched". */
export function rowState(f: FitSummary): RowState {
  const st = f.stages ?? [];
  if (st.some((s) => s.state === 'running')) return 'running';
  if (f.state === 'running') return st.every((s) => s.state === 'waiting') ? 'queued' : 'running';
  const m = st.find((s) => s.name === 'match');
  if (f.state === 'failed' || m?.state === 'failed') return m?.words === 'no match' || /matching content/i.test(f.error ?? '') ? 'cant_match' : 'failed';
  if (f.state === 'analyzed') return 'done';
  return 'not_started';
}

/** The row's buttons: Stop while running; Check and Again… when
 * done; Again… after a failure; Sync before the first run. */
export function rowActions(state: RowState): string[] {
  switch (state) {
    case 'running': case 'queued': return ['Stop'];
    case 'done': return ['Check', 'Again…'];
    case 'failed': case 'cant_match': return ['Again…'];
    default: return ['Sync'];
  }
}


/** The result sentence: "late 2.79 → 3.43 s · 1 cut · end filled 10.7 s ·
 * 0 s re-encoded". */
export function syncResult(f: FitSummary, state: RowState = rowState(f)): string {
  if (state === 'queued') return 'queued';
  if (state === 'not_started') return 'not synced yet';
  if (state === 'cant_match' || state === 'failed') return f.error ?? 'the sync stopped with an error';
  const parts: string[] = [];
  if (f.sections?.length) parts.push(offsetRange(f));
  if (f.speed && f.speed.kind !== 'same') parts.push(f.speed.kind === 'variable' ? 'speed changes' : `speed ${f.speed.fps ?? f.speed.ratio ?? 'changed'}`);
  const e = f.edits;
  if (e) {
    if (e.cuts.length) parts.push(e.cuts.length === 1 ? '1 cut' : `${e.cuts.length} cuts`);
    for (const x of e.fills) {
      if (x.place === 'intro' || x.at_secs < 0.05) parts.push(`intro filled ${s2(x.secs)} s`);
      else if (x.place === 'tail') parts.push(`end filled ${s2(x.secs)} s`);
    }
    const inside = e.fills.filter((x) => x.place === 'inside').length;
    if (inside) parts.push(inside === 1 ? '1 fill' : `${inside} fills`);
    if (e.end?.kind === 'open') parts.push('end to decide');
  }
  const r = f.reencoded;
  if (r) parts.push(r.whole_track ? 'whole track re-encoded' : r.secs == null ? '' : r.secs === 0 ? '0 s re-encoded' : `${r.secs < 1 ? `${Math.round(r.secs * 1000)} ms` : `${s2(r.secs)} s`} re-encoded`);
  const p = predictedWords(f);
  if (p) parts.push(p.text);
  return parts.filter(Boolean).join(' · ') || (state === 'running' ? '' : '—');
}

/** The predicted final sync in words: "predicted sync:
 * within 9 ms", "predicted sync: up to 31 ms in 1 stretch" (warning),
 * "… · out of date" after an edit; null when not predicted. */
export function predictedWords(f: FitSummary): { text: string; cls: string } | null {
  const p = f.predicted;
  if (!p) return null;
  if (p.note && !p.stretches.length && !p.worst_ms) return { text: p.note, cls: 'df-muted' };
  return { text: `predicted sync: ${p.words}${p.stale ? ' · out of date' : ''}`, cls: p.over > 0 ? 'warn' : p.stale ? 'df-muted' : 'ok' };
}

/** "vs Japanese": the reference without "(base)" and "audio". */
export function versus(f: FitSummary): string {
  return (f.reference ?? 'the base').replace(/ \(base\)$/, '').replace(/ audio$/, '');
}

/** The three ways on for a dub that can't be matched:
 * against the other base track (`analyze_sync` `reference`), a wider
 * search (`search: "wide"`), or by hand in Check → Match. */
export interface Way { key: 'other' | 'wide' | 'hand'; label: string; enabled: boolean; title: string }

export function cantMatchWays(otherBase: string | null): Way[] {
  return [
    { key: 'other', label: otherBase ? `Against ${otherBase}…` : 'Against the other base track…', enabled: !!otherBase, title: otherBase ? `Match this dub against the base's ${otherBase} track instead (one undo step)` : 'The base has no other audio track' },
    { key: 'wide', label: 'A wider search…', enabled: true, title: 'Search further for matching content: a looser coarse match (13 of 32 bits) and a 6 s anchor search' },
    { key: 'hand', label: 'Sync it by hand (Check → Match)', enabled: true, title: 'Open Check with this dub' },
  ];
}

/** The `analyze_sync` arguments of a way on: the run options
 * plus the other base track or the wider search. */
export function wayArgs(way: Way['key'], track: string, o: RunOptions, otherTrack: string | null): Record<string, unknown> | null {
  if (way === 'hand') return null;
  const a = analyzeArgs(track, o);
  if (way === 'other') return otherTrack ? { ...a, reference: otherTrack } : null;
  return { ...a, search: 'wide' };
}

/** The reason a dub can't be matched, in words. */
export function cantMatchReason(f: FitSummary): string {
  return f.error ?? `Couldn't find matching content between this dub and the ${versus(f)}. Is it the same episode?`;
}

/** A subtitle track's line in the Subtitles section. */
export function subLine(f: FitSummary): { text: string; cls: string } {
  if (f.state === 'running') return { text: `▸ syncing ${pct(f.job?.progress)} %`, cls: 'acc' };
  if (f.waits_for) return { text: `waits for ${shortName(f.waits_for)}’s edits, then follows them`, cls: 'df-muted' };
  if (f.state === 'failed') return { text: `× ${f.error ?? "couldn't sync"}`, cls: 'err' };
  if (f.state !== 'analyzed') return { text: 'waiting', cls: 'df-faint' };
  if (f.sync_method === 'follow' || f.follows) return { text: `✓ follows ${shortName(f.follows ?? 'its dub')}`, cls: 'ok' };
  if (f.sync_method === 'speech') return { text: '✓ aligned to speech', cls: 'ok' };
  if (f.sync_method === 'manual') return { text: 'kept as they are', cls: 'df-muted' };
  const lang = /^(English|Japanese|Ukrainian|Russian|French|German|Spanish|Korean|Chinese)\b/.exec(f.reference ?? '')?.[1];
  return { text: lang ? `✓ aligned to the base’s ${lang} cues` : `✓ aligned to ${f.reference ?? 'the base’s subtitles'}`, cls: 'ok' };
}

/** Sync's Ads cell of a subtitle row: scanned with N found (open / removed),
 * clean, not scanned, a scan running, or an image track checked by eye. `scan`: whether the
 * row offers Scan (not while one runs, never on an image track). */
export function subAdsCell(a: SubAdsSummary | undefined): { text: string; cls: string; scan: 'Scan' | 'Scan again' | null; title: string } {
  if (!a) return { text: '—', cls: 'df-faint', scan: null, title: '' };
  if (a.image) return { text: 'image — check by eye', cls: 'df-muted', scan: null, title: 'Image subtitles (PGS, VobSub): ads in them can’t be detected; look through them in Check' };
  if (a.running) return { text: '▸ scanning…', cls: 'acc', scan: null, title: 'The ad scan is running (Tasks drawer)' };
  if (!a.scanned) return { text: 'not scanned', cls: 'df-faint', scan: 'Scan', title: 'Scan the cues for promo text, links, payment details, QR codes and credit blocks' };
  if (!a.found) return { text: '✓ clean', cls: 'ok', scan: 'Scan again', title: `Scanned${a.cues ? ` ${a.cues} cues` : ''}: no ads found` };
  const parts = [`${a.found} found`];
  if (a.open) parts.push(`${a.open} open`);
  if (a.removed) parts.push(`${a.removed} removed`);
  if (a.kept) parts.push(`${a.kept} kept`);
  return { text: parts.join(' · '), cls: a.open ? 'warn' : 'ok', scan: 'Scan again', title: `Scanned${a.cues ? ` ${a.cues} cues` : ''}; decide each finding in Check (Moments → Subtitles, or the Text tab)` };
}

/** "Ukrainian DUB (StudioA)" → "StudioA"; a file name in the brackets
 * gives the part after the episode: "(Example.Show.S01E01.Studio.E.mkv)" →
 * "Studio E". */
export function shortName(name: string): string {
  const m = /\(([^)]+)\)\s*$/.exec(name);
  if (!m || /^base$/i.test(m[1])) return name;
  let x = m[1];
  if (/\.[a-z0-9]{2,4}$/i.test(x)) {
    x = x.replace(/\.[a-z0-9]{2,4}$/i, '');
    const ep = /(^|[._ ])S\d+E\d+[._ ]+/i.exec(x);
    if (ep) x = x.slice(ep.index + ep[0].length) || x;
    x = x.replace(/[._]+/g, ' ').trim();
  }
  return x || name;
}

/** The base's own subtitle tracks kept in the release: "4 English kept as they are". */
export function keptBaseSubs(rows: Row[]): string | null {
  const k = rows.filter((r) => r.kind === 'subtitles' && r.base && r.in_output);
  if (!k.length) return null;
  const langs = [...new Set(k.map((r) => r.lang_name))];
  return `${k.length} of the base kept as they are${langs.length === 1 ? ` (${langs[0]})` : ''}`;
}

/** The status bar's note on Sync: "Sync · 5 of 8 dubs done". */
export function syncNote(fits: FitSummary[]): string {
  if (!fits.length) return 'Sync · no dubs to sync';
  const done = fits.filter((f) => rowState(f) === 'done').length;
  const run = fits.filter((f) => { const s = rowState(f); return s === 'running' || s === 'queued'; }).length;
  return `Sync · ${done} of ${fits.length} ${fits.length === 1 ? 'dub' : 'dubs'} done${run ? ` · ${run} running` : ''}`;
}

/** The heading: "Sync — running", "Sync — 8 dubs done", "Sync — 1 can't be matched". */
export function syncHeading(fits: FitSummary[]): string {
  const st = fits.map((f) => rowState(f));
  if (st.some((s) => s === 'running' || s === 'queued')) return 'Sync — running';
  const bad = st.filter((s) => s === 'cant_match' || s === 'failed').length;
  if (bad) return `Sync — ${bad} ${bad === 1 ? "dub can't" : "dubs can't"} be matched`;
  if (fits.length && st.every((s) => s === 'done')) return `Sync — ${fits.length === 1 ? 'the dub is' : `${fits.length} dubs are`} done`;
  return 'Sync';
}

// ------------------------------------------------------------ What runs

/** The run's options ("What runs"); they apply to the next run.
 * The sync tolerance is the project's, not one of them. */
export interface RunOptions {
  match: boolean;
  speed: 'auto' | 'whole' | 'patches';
  drift: 'auto' | 'frame_copy' | 'retime';
  subs: boolean;
  ads: boolean;
  llm: boolean;
  ends: boolean;
}

export const DEFAULT_RUN: RunOptions = { match: true, speed: 'auto', drift: 'auto', subs: true, ads: true, llm: true, ends: true };

export const SPEED_WORDS: [RunOptions['speed'], string][] = [['auto', 'automatic'], ['whole', 'whole track'], ['patches', 'per section']];
export const DRIFT_WORDS: [RunOptions['drift'], string][] = [['auto', 'automatic'], ['frame_copy', 'frame copy'], ['retime', 'full re-encode']];

/** `analyze_sync` arguments of a dub for these options (the sync
 * tolerance is the project's own). */
export function analyzeArgs(track: string, o: RunOptions): Record<string, unknown> {
  // Ads run in the same job after the match.
  return { track, speed_strategy: o.speed, drift_plan: o.drift, ads: o.ads, llm: o.llm };
}

// ------------------------------------------------------------ sync tolerance

/** The default of a new project and the range. */
export const DEFAULT_TOLERANCE_MS = 40;
export const TOLERANCE_RANGE_MS: [number, number] = [0, 100];

/** Why a typed tolerance can't be (null when it can). */
export function toleranceError(ms: number): string | null {
  if (!Number.isFinite(ms)) return 'Type a number of milliseconds';
  if (ms < TOLERANCE_RANGE_MS[0] || ms > TOLERANCE_RANGE_MS[1]) return 'Use 0 to 100 ms';
  return null;
}

/** Below half the dub's frame plus 2 ms only a full re-encode can meet the
 * tolerance (frame copy places whole frames). `frameMs`: the largest codec
 * frame of the project's dubs. */
export function toleranceNote(ms: number, frameMs: number): string | null {
  const half = frameMs / 2 + 2;
  if (ms >= half - 1e-9) return null;
  return `Below half an audio frame (${half.toFixed(1)} ms): only a full re-encode can meet it`;
}

/** The field's caption. */
export const TOLERANCE_CAPTION = 'Used by the predicted sync, QC and the small-drift plan';

/** The largest codec frame (ms) of the summary's dubs (AAC 48 kHz when none is known). */
export function largestFrameMs(fits: FitSummary[]): number {
  const v = fits.map((f) => f.predicted?.frame_ms ?? 0).filter((x) => x > 0);
  return v.length ? Math.max(...v) : 1024 / 48;
}
