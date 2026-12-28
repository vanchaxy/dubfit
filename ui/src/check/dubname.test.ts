import { describe, expect, it } from 'vitest';
import { budgetSummary, shortDub } from './dubname';
import type { Budget } from '../editor/model';

describe('short dub names in Check', () => {
  it('the studio, else the name in brackets, never a file name', () => {
    expect(shortDub('Ukrainian MVO (StudioB)')).toBe('StudioB');
    expect(shortDub('Ukrainian DUB (Студія Приклад)')).toBe('Студія Приклад');
    expect(shortDub('Ukrainian DUB (Example.Show.S01E02.Студія.Приклад.mp4)')).toBe('Студія Приклад');
    expect(shortDub('Ukrainian DUB (Example.Show.S01E02.Студія.Приклад.mp4)', 'Студія Приклад')).toBe('Студія Приклад');
    expect(shortDub('English audio — base')).toBe('English audio — base');
    expect(shortDub('Ukrainian MVO (StudioB)', '  ')).toBe('StudioB');
  });
});

const b = (name: string, secs: number | null, pct: number | null, whole = false): Budget =>
  ({ track: name, name: `Ukrainian DUB (${name})`, reencoded_secs: secs, percent: pct, whole_track: whole, text: '' });

describe('the re-encoded total in the status bar', () => {
  it('one total with the dub that re-encodes most, a row per dub behind it', () => {
    const s = budgetSummary([b('StudioA', 0.07, 0.01), b('StudioB', 61.3, 4.27), b('StudioC', 0, 0), b('StudioD', 0.2, 0.01)], (x) => shortDub(x.name));
    expect(s.line).toBe('Re-encoded 61.6 s in 3 dubs · most: StudioB 4.3 %');
    expect(s.rows.map((r) => [r.name, r.words])).toEqual([
      ['StudioA', '0.07 s (0.01 %)'], ['StudioB', '61.30 s (4.27 %)'], ['StudioC', '0.00 s (0.00 %)'], ['StudioD', '0.20 s (0.01 %)'],
    ]);
  });
  it('one dub, a whole track, nothing, still measuring', () => {
    expect(budgetSummary([b('StudioB', 2.5, 0.2)], (x) => shortDub(x.name)).line).toBe('Re-encoded 2.5 s in 1 dub (0.2 %)');
    expect(budgetSummary([b('A', 1, 0.1), b('StudioD', null, null, true)], (x) => shortDub(x.name)).line).toBe('Re-encoded 1 s in 1 dub (0.1 %) · StudioD whole track');
    expect(budgetSummary([b('A', 0, 0)], (x) => shortDub(x.name)).line).toBe('Re-encoded: nothing');
    expect(budgetSummary([b('A', null, null)], (x) => shortDub(x.name)).line).toBe('Re-encoded: nothing · …');
    expect(budgetSummary([], (x) => x.name).line).toBe('Re-encoded: —');
  });
});
