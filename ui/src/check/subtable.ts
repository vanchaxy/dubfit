// Check → Subtitles: the chosen subtitle tracks side by side.
// One column per track, one row per cue start (starts within `join`
// seconds share a row, one cue per column), each cell with its offset to
// the first column's cue; the row at the playhead is highlighted. Pure:
// tested in subtable.test.ts.

import type { Cue } from '../editor/subwords';

export interface SubCol { lane: string; name: string; cues: Cue[] }
export interface SubCell { lane: string; n: number; s: number; e: number; t: string; offset: number | null; flags?: string[]; o?: string; tg?: number }
export interface SubRow { key: string; t: number; cells: (SubCell | null)[]; now: boolean }

/** Rows of the table around `pos`: `before` rows before the playhead's
 * row and `after` after it. */
export function subRows(cols: SubCol[], pos: number, o: { join?: number; before?: number; after?: number } = {}): SubRow[] {
  const join = o.join ?? 1, before = o.before ?? 8, after = o.after ?? 14;
  const all: { col: number; c: Cue }[] = [];
  cols.forEach((col, i) => col.cues.forEach((c) => all.push({ col: i, c })));
  all.sort((x, y) => x.c.s - y.c.s || x.col - y.col);
  const groups: { t: number; cells: (Cue | null)[] }[] = [];
  let open: { t: number; cells: (Cue | null)[] } | null = null;
  for (const { col, c } of all) {
    if (!open || c.s - open.t > join || open.cells[col]) {
      open = { t: c.s, cells: cols.map(() => null) };
      groups.push(open);
    }
    open.cells[col] = c;
  }
  let nowIdx = -1;
  groups.forEach((g, i) => { if (g.t <= pos + 1e-9) nowIdx = i; });
  // The playhead's row only when one of its cues is on screen.
  const nowOn = nowIdx >= 0 && groups[nowIdx].cells.some((c) => c && c.s <= pos && pos < c.e);
  const center = Math.max(0, nowIdx);
  const from = Math.max(0, center - before), to = Math.min(groups.length, center + after + 1);
  return groups.slice(from, to).map((g, k) => {
    const first = g.cells[0];
    return {
      key: `r${from + k}`,
      t: g.t,
      now: nowOn && from + k === nowIdx,
      cells: g.cells.map((c, i) => (c ? { lane: cols[i].lane, n: c.n, s: c.s, e: c.e, t: c.t, flags: c.f, o: c.o, tg: c.tg, offset: first && i > 0 ? c.s - first.s : i === 0 ? 0 : null } : null)),
    };
  });
}

/** An offset in words: "+0.12 s", "−0.08 s", "0.00 s". */
export function offsetWords(d: number | null): string {
  if (d == null) return '';
  if (Math.abs(d) < 0.005) return '0.00 s';
  return `${d > 0 ? '+' : '−'}${Math.abs(d).toFixed(2)} s`;
}

/** The `subtitle_edit` call that shifts the selected cells of one column
 * by `delta` seconds: a `shift` of the cues starting in their
 * range. Refused across columns. */
export function shiftCellsReq(cells: SubCell[], delta: number): { req?: Record<string, unknown>; why?: string } {
  if (!cells.length) return { why: 'Select cues in one column first' };
  if (new Set(cells.map((c) => c.lane)).size > 1) return { why: 'Select cues of one track (one column) to shift them' };
  if (!delta) return { why: 'Type how far to move them' };
  const from = Math.min(...cells.map((c) => c.s)), to = Math.max(...cells.map((c) => c.s));
  return { req: { action: 'shift', from: from - 0.0005, to: to + 0.0005, delta } };
}

/** The `subtitle_edit` call that moves one cue to start at `start`. */
export const moveCellReq = (c: SubCell, start: number) => ({ action: 'move_cue', cue: c.n, delta: start - c.s });

/** The subtitle lanes shown as columns: the ones ticked in the tab that
 * still exist, else the first four. */
export function tableLaneIds(lanes: { id: string; kind: string }[], chosen: string[] | null | undefined): string[] {
  const subs = lanes.filter((l) => l.kind === 'subtitles');
  const ok = (chosen ?? []).filter((id) => subs.some((l) => l.id === id));
  return ok.length ? ok : subs.slice(0, 4).map((l) => l.id);
}
