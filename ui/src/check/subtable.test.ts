import { describe, expect, it } from 'vitest';
import type { Cue } from '../editor/subwords';
import { moveCellReq, offsetWords, shiftCellsReq, subRows, tableLaneIds, type SubCol } from './subtable';

const cue = (n: number, s: number, e: number, t: string): Cue => ({ n, s, e, t });
const full: SubCol = { lane: 'subs:3:2', name: 'Ukrainian Full (HBO)', cues: [cue(1, 10, 12, 'А'), cue(2, 15, 17, 'Б'), cue(3, 20, 22, 'В')] };
const studioA: SubCol = { lane: 'subs:4:2', name: 'StudioA', cues: [cue(1, 10.12, 12, 'а'), cue(2, 14.92, 17, 'б'), cue(3, 30, 31, 'г')] };

describe('Subtitles side by side', () => {
  it('one row per cue start, starts within 1 s share a row, offsets to the first column', () => {
    const rows = subRows([full, studioA], 15.5);
    expect(rows.map((r) => r.t)).toEqual([10, 14.92, 20, 30]);
    expect(rows[0].cells[1]!.offset).toBeCloseTo(0.12, 6);
    expect(offsetWords(rows[0].cells[1]!.offset)).toBe('+0.12 s');
    expect(offsetWords(rows[1].cells[1]!.offset)).toBe('−0.08 s');
    expect(rows[1].cells[0]!.offset).toBe(0);
    // A row the first column has no cue in: no offset.
    expect(rows[3].cells[0]).toBeNull();
    expect(rows[3].cells[1]!.offset).toBeNull();
    // The row at the playhead.
    expect(rows.filter((r) => r.now).map((r) => r.t)).toEqual([14.92]);
    expect(subRows([full, studioA], 18).some((r) => r.now)).toBe(false);
  });

  it('two cues of one track never share a row; the table follows the playhead', () => {
    const dense: SubCol = { lane: 'x', name: 'x', cues: [cue(1, 1, 1.3, 'a'), cue(2, 1.4, 1.8, 'b')] };
    expect(subRows([dense], 1.5).length).toBe(2);
    const many: SubCol = { lane: 'm', name: 'm', cues: Array.from({ length: 100 }, (_, i) => cue(i + 1, i * 3, i * 3 + 2, `${i}`)) };
    const rows = subRows([many], 150.5, { before: 2, after: 3 });
    expect(rows.map((r) => r.cells[0]!.n)).toEqual([49, 50, 51, 52, 53, 54]);
    expect(rows.find((r) => r.now)!.cells[0]!.n).toBe(51);
  });

  it('a column selection gives the cues for subtitle_edit', () => {
    const rows = subRows([full, studioA], 15.5);
    const sel = [rows[0].cells[1]!, rows[1].cells[1]!];
    expect(shiftCellsReq(sel, 0.2).req).toEqual({ action: 'shift', from: 10.12 - 0.0005, to: 14.92 + 0.0005, delta: 0.2 });
    expect(shiftCellsReq([rows[0].cells[0]!, rows[0].cells[1]!], 0.2).why).toContain('one column');
    expect(shiftCellsReq([], 0.2).why).toBeTruthy();
    expect(moveCellReq(rows[1].cells[1]!, 15)).toEqual({ action: 'move_cue', cue: 2, delta: 15 - 14.92 });
    // A cell carries its edited mark and original text.
    const edited: SubCol = { lane: 'subs:5:2', name: 'e', cues: [{ n: 1, s: 10, e: 12, t: 'Нова', o: 'Стара', tg: 2 }] };
    const c = subRows([edited], 10)[0].cells[0]!;
    expect([c.t, c.o, c.tg]).toEqual(['Нова', 'Стара', 2]);
    expect(subRows([full], 10)[0].cells[0]!.o).toBeUndefined();
    // The columns: the ticked lanes still there, else the first four.
    const ls = ['a', 'b', 'c', 'd', 'e'].map((id) => ({ id, kind: 'subtitles' }));
    expect(tableLaneIds(ls, ['e', 'gone'])).toEqual(['e']);
    expect(tableLaneIds(ls, ['gone'])).toEqual(['a', 'b', 'c', 'd']);
  });
});
