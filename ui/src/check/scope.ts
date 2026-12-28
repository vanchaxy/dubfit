// Which dubs an edit or a decision acts on in Check ("Do it in"), how
// far around a selection Space plays, and the audio a dub's edit list
// removed. Pure, tested in scope.test.ts.

import type { MapPiece } from '../editor/model';

/** Space plays a selection with this much around it. */
export const PLAY_CONTEXT = 2;

/** The span Space plays for a selection `[a, b]`. */
export function playWindow(a: number, b: number, duration?: number): { from: number; to: number } {
  return { from: Math.max(0, a - PLAY_CONTEXT), to: duration ? Math.min(duration, b + PLAY_CONTEXT) : b + PLAY_CONTEXT };
}

/** The dubs ticked in "Do it in": every dub of the moment unless unticked. */
export function doItIn(tracks: string[], unticked: ReadonlySet<string> | string[] = []): string[] {
  const off = new Set(unticked);
  return tracks.filter((t) => !off.has(t));
}

/** The confirmation button: "Silence in 5 dubs · Enter", "Silence in StudioA · Enter". */
export function confirmWords(what: string, tracks: string[], name: (t: string) => string = (t) => t): string {
  if (!tracks.length) return 'Tick a dub first';
  const where = tracks.length === 1 ? name(tracks[0]) : `${tracks.length} dubs`;
  return `${what} in ${where} · Enter`;
}

/** The `edit_range` / `edit_preview` arguments for the dubs an edit acts
 * on: `tracks` for several (one history node), `track` for one. */
export function trackArgs(tracks: string[]): { track?: string; tracks?: string[] } {
  if (tracks.length > 1) return { tracks };
  return tracks.length ? { track: tracks[0] } : {};
}

/** The dubs an edit tool acts on: the ticks of the open moment when the
 * selection is on one of its results; every dub for "All dubs, same base
 * time"; else the selection's own dub. */
export function editTracks(o: { selFit?: string; moment?: string[]; unticked?: string[]; all?: string[]; scopeAll?: boolean }): string[] {
  if (o.moment?.length && (!o.selFit || o.moment.includes(o.selFit))) return doItIn(o.moment, o.unticked);
  if (o.scopeAll && o.all?.length) return o.all;
  return o.selFit ? [o.selFit] : [];
}

export interface Removed { at: number; secs: number; src: { a: number; b: number }; file: { a: number; b: number } }

/** The audio a fit's edit list removed (cuts), from its Dub items on the
 * output, Source-lane and file axes: one mark at the output point where
 * the dub jumps ahead, with the removed stretch on the Source lane (to
 * play it) and in the file. */
export function removedMarks(map: MapPiece[] = []): Removed[] {
  const out: Removed[] = [];
  const v = [...map].sort((x, y) => x.out_a - y.out_a);
  for (let i = 1; i < v.length; i++) {
    const p = v[i - 1], q = v[i];
    const gapOut = q.out_a - p.out_b;
    const gapSrc = q.src_a - p.src_b;
    const secs = gapSrc - gapOut;
    if (secs <= 0.001) continue;
    out.push({ at: q.out_a, secs, src: { a: q.src_a - secs, b: q.src_a }, file: { a: q.file_a - secs, b: q.file_a } });
  }
  return out;
}

/** "▾ 640 ms removed". */
export function removedWords(r: Removed): string {
  return r.secs < 1 ? `▾ ${Math.round(r.secs * 1000)} ms removed` : `▾ ${r.secs.toFixed(2)} s removed`;
}
