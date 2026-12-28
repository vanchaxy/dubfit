// One selection marked on every lane through the match: a range on
// a Result, base or subtitle lane is output time; on a Source lane it is
// mapped through the fit's Dub items (a cut makes the source stretch longer,
// another speed longer or shorter; fills and silence have no source).
// Pure, tested in linkmap.test.ts.

import type { Lane, MapPiece } from './model';

export interface Span { a: number; b: number }

const lerp = (x: number, x0: number, x1: number, y0: number, y1: number) => (x1 === x0 ? y0 : y0 + ((x - x0) * (y1 - y0)) / (x1 - x0));

/** Output → Source lane: one span per Dub item the range touches, merged
 * where they touch on the source. */
export function outToSrc(map: MapPiece[], a: number, b: number): Span[] {
  const out: Span[] = [];
  for (const p of map) {
    const x0 = Math.max(a, p.out_a), x1 = Math.min(b, p.out_b);
    if (x1 <= x0) continue;
    out.push({ a: lerp(x0, p.out_a, p.out_b, p.src_a, p.src_b), b: lerp(x1, p.out_a, p.out_b, p.src_a, p.src_b) });
  }
  return merge(out);
}

/** Output → file seconds of the dub (for the inspector). */
export function outToFile(map: MapPiece[], a: number, b: number): Span[] {
  const out: Span[] = [];
  for (const p of map) {
    const x0 = Math.max(a, p.out_a), x1 = Math.min(b, p.out_b);
    if (x1 <= x0) continue;
    out.push({ a: lerp(x0, p.out_a, p.out_b, p.file_a, p.file_b), b: lerp(x1, p.out_a, p.out_b, p.file_a, p.file_b) });
  }
  return merge(out);
}

/** Source lane → output: the output range the source stretch plays at;
 * source material that was cut maps to nothing. */
export function srcToOut(map: MapPiece[], a: number, b: number): Span[] {
  const out: Span[] = [];
  for (const p of map) {
    const x0 = Math.max(a, p.src_a), x1 = Math.min(b, p.src_b);
    if (x1 <= x0) continue;
    out.push({ a: lerp(x0, p.src_a, p.src_b, p.out_a, p.out_b), b: lerp(x1, p.src_a, p.src_b, p.out_a, p.out_b) });
  }
  return merge(out);
}

/** Touching or overlapping spans (within 1 ms) become one. */
export function merge(v: Span[]): Span[] {
  const s = [...v].sort((x, y) => x.a - y.a);
  const out: Span[] = [];
  for (const x of s) {
    const l = out[out.length - 1];
    if (l && x.a <= l.b + 0.001) l.b = Math.max(l.b, x.b);
    else out.push({ ...x });
  }
  return out;
}

/** The output range(s) a selection on `lane` stands for. */
export function selOutput(lane: Lane | undefined, a: number, b: number, maps: Record<string, MapPiece[]>): Span[] {
  if (lane?.kind === 'source' && lane.fit && maps[lane.fit]) return srcToOut(maps[lane.fit], a, b);
  return [{ a, b }];
}

/** Where the selection's content is on each lane. */
export function linked(lanes: Lane[], selLane: string, a: number, b: number, maps: Record<string, MapPiece[]>): Record<string, Span[]> {
  const from = lanes.find((l) => l.id === selLane);
  const outs = selOutput(from, a, b, maps);
  const res: Record<string, Span[]> = {};
  for (const l of lanes) {
    if (l.id === selLane) continue;
    if (l.kind === 'source') {
      const m = l.fit ? maps[l.fit] : undefined;
      if (!m) continue;
      res[l.id] = merge(outs.flatMap((o) => outToSrc(m, o.a, o.b)));
    } else if (l.kind === 'reference' || l.kind === 'result' || l.kind === 'kept' || l.kind === 'subtitles' || l.kind === 'reencoded') {
      res[l.id] = outs;
    }
  }
  return res;
}

export const spanLen = (v: Span[]) => v.reduce((x, s) => x + (s.b - s.a), 0);
