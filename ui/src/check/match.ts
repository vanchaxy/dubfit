// Check → Match: the geometry of "base time over file time".
// The base ruler on top, the dub's file time below on the same scale; each
// matched piece of the edit list is a band from its base range to its file
// range (a speed change slants it); a stretch of base with no dub (a fill)
// is a band with nothing below; dub material skipped between two pieces is
// a "removed" piece on the file ruler. Pure: tested in match.test.ts.

import type { MapPiece } from '../editor/model';

/** A fit's section as `sync_edits` gives it. */
export interface Section {
  number: number;
  base_start: number;
  base_end: number;
  file_start: number;
  file_end: number;
  offset: number;
  speed?: number;
  words: string;
}

/** A sync point. */
export interface SyncPoint { id: number; base_t: number; file_t: number; words: string }

/** One hand change to the sync, in words. */
export interface SyncChange { id: number; kind: string; words: string; point?: number }

/** What `sync_edits` returns. */
export interface SyncEdits { track: string; points: SyncPoint[]; edits: SyncChange[]; sections: Section[]; hand_changes: number }

export interface Band {
  kind: 'dub' | 'fill';
  out_a: number;
  out_b: number;
  file_a?: number;
  file_b?: number;
  /** x on the base ruler and on the file ruler (px). */
  top: [number, number];
  bot?: [number, number];
  /** Another speed than the base (its two sides differ in length). */
  slanted: boolean;
  /** The section it belongs to (1-based), when known. */
  section?: number;
}

export interface Removed { file_a: number; file_b: number; x: [number, number]; secs: number; repeat: boolean; at: number }

export interface MatchGeom {
  /** The file time at the view's left edge, and seconds per pixel. */
  f0: number;
  spp: number;
  bands: Band[];
  removed: Removed[];
  /** Anchors as [x on base, x on file]. */
  anchors: [number, number][];
  /** Anchors the matcher ignored (a repeated sound), with their times. */
  ignored: { x: [number, number]; t: number; f: number }[];
  points: { id: number; top: number; bot: number; words: string }[];
}

const EPS = 1e-6;

const ratio = (p: MapPiece) => (p.out_b - p.out_a > EPS ? (p.file_b - p.file_a) / (p.out_b - p.out_a) : 1);

/** The dub file time a base time plays (through the piece that holds it,
 * else the nearest piece's mapping), or null without pieces. */
export function baseToFile(pieces: MapPiece[], t: number): number | null {
  if (!pieces.length) return null;
  const p = pieces.find((x) => x.out_a - EPS <= t && t < x.out_b + EPS);
  if (p) return p.file_a + (t - p.out_a) * ratio(p);
  const before = [...pieces].reverse().find((x) => x.out_b <= t + EPS);
  const q = before ?? pieces[0];
  return q.file_a + (t - q.out_a) * ratio(q);
}

/** The base time a file time plays at, or null when that material is not
 * in the result (removed, or outside every piece). */
export function fileToBase(pieces: MapPiece[], f: number): number | null {
  const p = pieces.find((x) => x.file_a - EPS <= f && f < x.file_b + EPS);
  if (!p) return null;
  const r = ratio(p);
  return p.out_a + (f - p.file_a) / (r || 1);
}

/** A base selection and the file range it covers ("the same
 * selection as the lanes"). */
export function selectionOnFile(pieces: MapPiece[], a: number, b: number): [number, number] | null {
  const x = baseToFile(pieces, a);
  const y = baseToFile(pieces, b);
  return x == null || y == null ? null : [x, y];
}

/** A file selection mapped to base time: each end through its piece, or
 * the nearest piece edge when it lies in removed material. */
export function selectionOnBase(pieces: MapPiece[], fa: number, fb: number): [number, number] | null {
  const edge = (f: number, start: boolean): number | null => {
    const t = fileToBase(pieces, f);
    if (t != null) return t;
    // In a removed piece: the next piece's start (for a start), or the
    // previous piece's end (for an end).
    const next = pieces.filter((p) => p.file_a >= f).sort((p, q) => p.file_a - q.file_a)[0];
    const prev = pieces.filter((p) => p.file_b <= f).sort((p, q) => q.file_b - p.file_b)[0];
    if (start) return next ? next.out_a : prev ? prev.out_b : null;
    return prev ? prev.out_b : next ? next.out_a : null;
  };
  const a = edge(Math.min(fa, fb), true);
  const b = edge(Math.max(fa, fb), false);
  return a == null || b == null || b <= a ? null : [a, b];
}

/** The geometry of the window `[a, b]` (base seconds) over `width` px. */
export function matchGeom(
  pieces: MapPiece[],
  a: number,
  b: number,
  width: number,
  opts: { sections?: Section[]; anchors?: [number, number][]; ignored?: [number, number][]; points?: SyncPoint[] } = {},
): MatchGeom {
  const spp = (b - a) / Math.max(1, width);
  const f0 = baseToFile(pieces, a) ?? a;
  const xb = (t: number) => (t - a) / spp;
  const xf = (f: number) => (f - f0) / spp;
  const inView = (x0: number, x1: number) => x1 > a - EPS && x0 < b + EPS;
  const secOf = (t: number) => opts.sections?.find((s) => s.base_start - EPS <= t && t < s.base_end - EPS)?.number;
  const bands: Band[] = [];
  const sorted = [...pieces].sort((p, q) => p.out_a - q.out_a);
  let cur = a;
  for (const p of sorted) {
    if (p.out_a > cur + EPS && inView(cur, p.out_a)) {
      bands.push({ kind: 'fill', out_a: cur, out_b: p.out_a, top: [xb(Math.max(cur, a)), xb(Math.min(p.out_a, b))], slanted: false });
    }
    if (inView(p.out_a, p.out_b)) {
      const s = Math.max(p.out_a, a), e = Math.min(p.out_b, b);
      const r = ratio(p);
      const fs = p.file_a + (s - p.out_a) * r, fe = p.file_a + (e - p.out_a) * r;
      bands.push({
        kind: 'dub', out_a: p.out_a, out_b: p.out_b, file_a: p.file_a, file_b: p.file_b,
        top: [xb(s), xb(e)], bot: [xf(fs), xf(fe)], slanted: Math.abs(r - 1) > 1e-6, section: secOf((p.out_a + p.out_b) / 2),
      });
    }
    cur = Math.max(cur, p.out_b);
  }
  if (cur < b - EPS) bands.push({ kind: 'fill', out_a: cur, out_b: b, top: [xb(Math.max(cur, a)), xb(b)], slanted: false });
  const removed: Removed[] = [];
  for (let i = 0; i + 1 < sorted.length; i++) {
    const p = sorted[i], q = sorted[i + 1];
    if (Math.abs(p.out_b - q.out_a) > 1e-3) continue;
    const gap = q.file_a - p.file_b;
    if (Math.abs(gap) < 1e-4 || !inView(p.out_b - 0.001, q.out_a + 0.001)) continue;
    const [fa, fb] = gap > 0 ? [p.file_b, q.file_a] : [q.file_a, p.file_b];
    removed.push({ file_a: fa, file_b: fb, x: [xf(fa), xf(fb)], secs: Math.abs(gap), repeat: gap < 0, at: p.out_b });
  }
  const anchors: [number, number][] = [];
  for (const [f, t] of opts.anchors ?? []) if (t >= a && t <= b) anchors.push([xb(t), xf(f)]);
  const ignored = (opts.ignored ?? []).filter(([, t]) => t >= a && t <= b).map(([f, t]) => ({ x: [xb(t), xf(f)] as [number, number], t, f }));
  const points = (opts.points ?? []).filter((p) => p.base_t >= a - 1 && p.base_t <= b + 1).map((p) => ({ id: p.id, top: xb(p.base_t), bot: xf(p.file_t), words: p.words }));
  return { f0, spp, bands, removed, anchors, ignored, points };
}

/** Strong anchors the edit list follows, and the ones the matcher ignored:
 * an anchor whose file time is more than `tol` s from where the map puts that base time is an outlier — the same sound
 * found again elsewhere (a repeated sting, music). */
export const OUTLIER_SECS = 0.3;
export function splitAnchors(anchors: [number, number][], pieces: MapPiece[], tol = OUTLIER_SECS): { used: [number, number][]; ignored: [number, number][] } {
  const used: [number, number][] = [], ignored: [number, number][] = [];
  for (const x of anchors) {
    const f = baseToFile(pieces, x[1]);
    (f == null || Math.abs(f - x[0]) <= tol ? used : ignored).push(x);
  }
  return { used, ignored };
}

/** "ignored: the same sound at 1:02.300 in the base and 0:14.100 in the file". */
export const ignoredWords = (t: number, f: number, tc: (x: number) => string) => `ignored: the same sound at ${tc(t)} in the base and ${tc(f)} in the file`;

/** "279 strong · 2 ignored". */
export const anchorCount = (used: number, ignored: number) => `${used} strong${ignored ? ` · ${ignored} ignored` : ''}`;

/** The anchors of `editor_timeline` are [Source-lane s, output s]; the
 * Source lane is the file shifted by the first piece's offset. */
export function anchorsInFileTime(anchors: [number, number][] | undefined, pieces: MapPiece[]): [number, number][] {
  if (!anchors?.length || !pieces.length) return [];
  const d = pieces[0].file_a - pieces[0].src_a;
  return anchors.map(([s, t]) => [s + d, t]);
}

/** The dub's sync in words for the left column: "2 · late 2.790 s,
 * then late 3.430 s", the removed total, the speed. */
export function syncWords(sections: Section[], pieces: MapPiece[]): { sections: string; removed: string; speed: string } {
  const n = sections.length;
  const list = sections.slice(0, 3).map((s) => s.words).join(', then ') + (n > 3 ? `, … (${n - 3} more)` : '');
  const sorted = [...pieces].sort((p, q) => p.out_a - q.out_a);
  let total = 0, count = 0, first: number | null = null;
  for (let i = 0; i + 1 < sorted.length; i++) {
    const p = sorted[i], q = sorted[i + 1];
    if (Math.abs(p.out_b - q.out_a) > 1e-3) continue;
    const gap = q.file_a - p.file_b;
    if (gap > 1e-4) { total += gap; count++; first ??= p.out_b; }
  }
  const sp = sections.find((s) => s.speed && Math.abs(s.speed - 1) > 1e-6);
  return {
    sections: n ? `${n} · ${list}` : 'none matched',
    removed: count ? `${total.toFixed(2)} s${count > 1 ? ` in ${count} places` : ''}${first != null ? ` from ${mmss(first)}` : ''}` : 'nothing',
    speed: sp ? `×${sp.speed!.toFixed(4)} in places` : 'same as the base',
  };
}

function mmss(t: number): string {
  const m = Math.floor(t / 60), s = t - m * 60;
  return `${m}:${s.toFixed(1).padStart(4, '0')}`;
}

/** The section a click at base time `t` picks. */
export function sectionAt(sections: Section[], t: number): Section | null {
  return sections.find((s) => s.base_start - EPS <= t && t < s.base_end - EPS) ?? null;
}

/** The section boundary nearest base time `t` within `tol` seconds. */
export function boundaryNear(sections: Section[], t: number, tol: number): number | null {
  let best: number | null = null;
  for (const s of sections) {
    for (const x of [s.base_start, s.base_end]) {
      if (Math.abs(x - t) <= tol && (best == null || Math.abs(x - t) < Math.abs(best - t))) best = x;
    }
  }
  return best;
}

/** The `sync_edit` / `sync_rematch` / `analyze_sync` call of each Match
 * tool, with its arguments. */
export type MatchCall = { tool: 'sync_edit' | 'sync_rematch' | 'analyze_sync'; args: Record<string, unknown> };

export const matchCalls = {
  shift: (track: string, at: number, delta: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'offset', section_at: at, delta } }),
  offset: (track: string, at: number, offset: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'offset', section_at: at, offset } }),
  boundary: (track: string, at: number, to: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'boundary', at, to } }),
  point: (track: string, base_t: number, file_t: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'point_add', base_t, file_t } }),
  pointRemove: (track: string, id: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'point_remove', id } }),
  split: (track: string, at: number): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'split', at } }),
  again: (track: string, start: number, end: number): MatchCall => ({ tool: 'sync_rematch', args: { track, start, end } }),
  resetPreview: (track: string): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'reset', preview: true } }),
  reset: (track: string): MatchCall => ({ tool: 'sync_edit', args: { track, op: 'reset' } }),
  against: (track: string, reference: string): MatchCall => ({ tool: 'analyze_sync', args: { track, reference, ads: false } }),
  wide: (track: string): MatchCall => ({ tool: 'analyze_sync', args: { track, search: 'wide', ads: false } }),
};
