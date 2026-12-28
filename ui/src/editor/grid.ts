// The editor's time grid follows one track: the track the
// selection is on (the one the selection bar's "on …" names), else the
// lane under the pointer or the focused lane head, else the first dub.
// Its audio frame drives snapping, ←/→ steps, the audio-frame ruler, the
// time field's audio-frame and sample units, the status bar's "Snap: …"
// and the inspector's "N audio frames". An edit in several dubs snaps in
// each dub to its own frames: `snappedEdges` says where, the way
// the core's `compose` snaps. Pure, tested in grid.test.ts.

import type { Lane } from './model';
import { codecWord, ctxOf, type Ctx, type Fps } from '../timefield';

/** What picks the grid's lane. */
export interface GridIn {
  lanes: Lane[];
  /** The selection's lane, else the selected region's. */
  sel?: string | null;
  /** The lane under the pointer, else the focused lane head. */
  pointer?: string | null;
}

/** A lane with its own audio grid. */
const audio = (l: Lane | undefined): boolean => !!l && !!l.rate && !!l.frame_samples;

/** A lane's grid lane: itself when it has audio, a subtitle lane's
 * followed fit, a fit's other lanes' grid, else nothing. */
function gridOf(lanes: Lane[], id: string | null | undefined): Lane | undefined {
  if (!id) return undefined;
  const l = lanes.find((x) => x.id === id);
  if (!l) return undefined;
  if (audio(l)) return l;
  const fit = l.fit ?? l.follows;
  return fit ? lanes.find((x) => x.kind === 'result' && x.fit === fit && audio(x)) : undefined;
}

/** The lane whose frames are the grid now. */
export function gridLane(o: GridIn): Lane | undefined {
  return gridOf(o.lanes, o.sel) ?? gridOf(o.lanes, o.pointer) ?? o.lanes.find((l) => l.kind === 'result' && audio(l));
}

/** The time field's context of a lane: its rate, codec frame and codec,
 * the base video's frame rate. Without a lane: 48 kHz and `fallbackSecs`
 * (the timeline's one frame, for old cores). */
export function laneCtx(l: Lane | undefined, fps: number | Fps | null | undefined, fallbackSecs?: number | null): Ctx {
  if (l && audio(l)) return ctxOf({ rate: l.rate, fps: fps ?? null, frameSamples: l.frame_samples, codec: l.codec ?? null });
  return ctxOf({ rate: 48000, fps: fps ?? null, frameSecs: fallbackSecs || null });
}

/** A lane's audio frame in seconds (`fallback` without one). */
export const frameSecs = (l: Lane | undefined, fallback = 0): number => (l && audio(l) ? l.frame_secs ?? l.frame_samples! / l.rate! : fallback);

/** "audio frames (AAC 21.333 ms)": the status bar's snap words. */
export function snapWords(c: Ctx): string {
  return `audio frames (${codecWord(c.frameSamples, c.codec)} ${((c.frameSamples / c.rate) * 1000).toFixed(3)} ms)`;
}

/** A time snapped as the core snaps an edit in a fit (`compose`): to the
 * nearest sample, then the nearest whole frame. */
export function snapIn(t: number, l: Lane): number {
  const rate = l.rate!;
  const n = l.frame_samples!;
  const s = Math.round(t * rate);
  return (Math.round(s / n) * n) / rate;
}

/** Seconds for the words: "0.192" under a minute, else "10:08.597". */
function secsWord(t: number): string {
  if (t < 60) return String(+t.toFixed(3));
  const ms = Math.round(t * 1000);
  const m = Math.floor(ms / 60000);
  const s = ((ms % 60000) / 1000).toFixed(3).padStart(6, '0');
  return m >= 60 ? `${Math.floor(m / 60)}:${String(m % 60).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

/** One dub's snapped edges for an edit in several dubs. */
export interface SnapRow { name: string; a: number; b: number; words: string; /** Off the edges most dubs land on. */ differs: boolean }

const edgeWords = (a: number, b: number) => `${secsWord(a)}–${secsWord(b)}${b < 60 ? ' s' : ''}`;

/** Every dub's snapped edges for an edit in several dubs (the popover's
 * table), the ones off the most common edges marked; null for one dub or
 * when every dub lands on the same edges. */
export function snappedRows(sel: { a: number; b: number } | null, fits: string[], lanes: Lane[], name: (l: Lane) => string): SnapRow[] | null {
  if (!sel || fits.length < 2) return null;
  const rows = fits
    .map((f) => lanes.find((l) => l.kind === 'result' && l.fit === f))
    .filter((l): l is Lane => audio(l))
    .map((l) => ({ l, a: snapIn(sel.a, l), b: snapIn(sel.b, l) }));
  if (rows.length < 2) return null;
  const key = (r: { a: number; b: number }) => `${Math.round(r.a * 1e6)}|${Math.round(r.b * 1e6)}`;
  const count = new Map<string, number>();
  for (const r of rows) count.set(key(r), (count.get(key(r)) ?? 0) + 1);
  if (count.size === 1) return null;
  // The most common edges (the first such dub's on a tie) are the norm.
  const norm = rows.map(key).reduce((best, k) => ((count.get(k) ?? 0) > (count.get(best) ?? 0) ? k : best), key(rows[0]));
  return rows.map((r) => ({ name: name(r.l), a: r.a, b: r.b, words: edgeWords(r.a, r.b), differs: key(r) !== norm }));
}

/** The snapped edges in one short line: only the dubs off the common
 * edges, then the rest ("StudioB 0–0.209 s · the other 2: 0–0.192 s");
 * null when nothing differs. Never every dub: the table has them all. */
export function snappedEdges(sel: { a: number; b: number } | null, fits: string[], lanes: Lane[], name: (l: Lane) => string): string | null {
  const rows = snappedRows(sel, fits, lanes, name);
  if (!rows) return null;
  const odd = rows.filter((r) => r.differs);
  const rest = rows.filter((r) => !r.differs);
  const tail = rest.length === 1 ? `${rest[0].name} ${rest[0].words}` : `the other ${rest.length}: ${rest[0].words}`;
  return `${odd.map((r) => `${r.name} ${r.words}`).join(' · ')} · ${tail}`;
}
