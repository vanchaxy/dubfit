// The selection bar's words: what the selection covers — on which
// lanes, and for one dub its range in that dub's file time through the
// fit's time map; the status bar's short selection. Pure, tested
// in selwords.test.ts.

import type { Lane, MapPiece } from './model';
import { outToFile, srcToOut, merge, type Span } from './linkmap';
import { codecWord, format, UNIT_SHORT, type Ctx, type Unit } from '../timefield';
import { snappedEdges } from './grid';

export interface SelLike { a: number; b: number; lane: string }

export const NO_SELECTION = 'none — drag on a lane, or type a start and an end';

/** m:ss.mmm under an hour, else h:mm:ss.mmm (short times). */
export function shortTc(t: number): string {
  const total = Math.round(Math.max(0, t) * 1000);
  const h = Math.floor(total / 3600000);
  const m = Math.floor(total / 60000) % 60;
  const s = Math.floor(total / 1000) % 60;
  const f = String(total % 1000).padStart(3, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${f}` : `${m}:${String(s).padStart(2, '0')}.${f}`;
}

/** The dub file's seconds a selection on `lane` covers (empty when the
 * lane has no map, or the range is all fill or silence). */
export function fileSpans(lane: Lane, a: number, b: number, maps: Record<string, MapPiece[]>): Span[] {
  const m = lane.fit ? maps[lane.fit] : undefined;
  if (!m) return [];
  if (lane.kind === 'source') return merge(srcToOut(m, a, b).flatMap((o) => outToFile(m, o.a, o.b)));
  if (lane.kind === 'result' || lane.kind === 'reencoded') return outToFile(m, a, b);
  return [];
}

export interface SelWordsIn {
  sel: SelLike | null;
  lanes: Lane[];
  maps: Record<string, MapPiece[]>;
  /** Edits on a result apply to every dub at the same base time (used
   * only when `dubs` is not given). */
  scopeAll: boolean;
  /** The dubs an edit on the selection goes to: Check's "Do it in" ticks
   * of the open moment, else every dub for "All dubs, same base time",
   * else the selection's dub (`editFits`). "on N dubs" counts
   * these. */
  dubs?: string[];
  unit: Unit;
  ctx: Ctx;
  /** Lines selected in the Text tab, when the selection came from there. */
  textLines?: number | null;
  /** A lane's name in the words ("StudioA"). */
  name: (l: Lane) => string;
  /** The dubs an edit goes to: with several, each dub's own
   * snapped edges when they differ. */
  fits?: string[];
}

const dubs = (lanes: Lane[]) => lanes.filter((l) => l.kind === 'result').length;

/** How many dubs a selection on `lane` acts on (0: just its own lane). */
function many(o: SelWordsIn, lane: Lane | undefined): number {
  if (lane?.kind !== 'result') return 0;
  const n = o.dubs ? o.dubs.length : o.scopeAll ? dubs(o.lanes) : 0;
  return n > 1 ? n : 0;
}

/** "on StudioA · in its file 10:09.790 – 10:14.430 (4.640 s)", "on the 8
 * dubs' results · same content on every lane", "2 lines selected in Text ·
 * on Студія Приклад"; in samples also the seconds and audio frames. */
export function selOnWords(o: SelWordsIn): string {
  const { sel } = o;
  if (!sel || !(sel.b > sel.a)) return NO_SELECTION;
  const lane = o.lanes.find((l) => l.id === sel.lane);
  const n = many(o, lane);
  const all = dubs(o.lanes);
  let on: string;
  if (!lane) on = 'on the timeline';
  else if (o.textLines) on = `${o.textLines} ${o.textLines === 1 ? 'line' : 'lines'} selected in Text · on ${o.name(lane)}`;
  else if (n && n >= all) on = `on the ${n} dubs' results · same content on every lane`;
  else if (n) on = `on ${n} of the ${all} dubs' results · the ones ticked in “Do it in”`;
  else if (lane.kind === 'reference' || lane.kind === 'kept') on = `on ${o.name(lane)} (base) · the same base time on every lane`;
  else {
    const f = fileSpans(lane, sel.a, sel.b, o.maps);
    const who = `${o.name(lane)}${lane.kind === 'source' ? ' source' : ''}`;
    on = f.length
      ? `on ${who} · in its file ${shortTc(f[0].a)} – ${shortTc(f[f.length - 1].b)} (${(f[f.length - 1].b - f[0].a).toFixed(3)} s)`
      : lane.kind === 'result' ? `on ${who} · no dub audio here (filled or silent)` : `on ${who}`;
  }
  const edges = snappedEdges(sel, o.fits ?? [], o.lanes, o.name);
  if (edges) on = `${on} · snapped: ${edges}`;
  if (o.unit !== 'samples') return on;
  const len = sel.b - sel.a;
  const frames = format(len, 'aframes', o.ctx);
  const on2 = n ? `on ${n} dubs${edges ? ` · snapped: ${edges}` : ''}` : on;
  return `samples at ${+(o.ctx.rate / 1000).toFixed(1)} kHz · ${on2} · = ${len.toFixed(3)} s, ${frames} ${codecWord(o.ctx.frameSamples, o.ctx.codec)} frames`;
}

/** The status bar's selection: "10:08.600 – 10:09.800 · 8 dubs",
 * "0 – 9216 smp (0.192 s) · 5 dubs", "none". */
export function selStatus(o: SelWordsIn): string {
  const { sel } = o;
  if (!sel || !(sel.b > sel.a)) return 'none';
  const lane = o.lanes.find((l) => l.id === sel.lane);
  const n = many(o, lane);
  const where = !lane ? '' : n ? ` · ${n} dubs` : ` · ${o.name(lane)}${lane.kind === 'source' ? ' source' : ''}`;
  if (o.unit === 'hms') return `${shortTc(sel.a)} – ${shortTc(sel.b)}${where}`;
  return `${format(sel.a, o.unit, o.ctx)} – ${format(sel.b, o.unit, o.ctx)} ${UNIT_SHORT[o.unit]} (${(sel.b - sel.a).toFixed(3)} s)${where}`;
}
