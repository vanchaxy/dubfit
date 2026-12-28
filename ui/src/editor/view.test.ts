import { describe, expect, it } from 'vitest';
import { anyZoomed, clampHeight, dbFrac, dbLines, resetZoom, stepToZoom, stepZoom, withView, zoomFrac, zoomToStep, zoomWords } from './view';
import { rows, totalHeight } from './layout';
import type { Lane } from './model';

describe('vertical zoom', () => {
  it('steps ×1…×32 in half powers of two and clamps', () => {
    let z = 1;
    const seen = [z];
    for (let i = 0; i < 12; i++) seen.push((z = stepZoom(z, 1)));
    expect(seen.slice(0, 11).map(zoomWords)).toEqual(['×1', '×1.4', '×2', '×2.8', '×4', '×5.7', '×8', '×11', '×16', '×23', '×32']);
    expect(z).toBe(32);
    expect(stepZoom(1, -1)).toBe(1);
    expect(stepZoom(8, -1)).toBeCloseTo(5.657, 2);
    expect(zoomToStep(8)).toBe(6);
    expect(stepToZoom(10)).toBe(32);
    expect(zoomFrac(1)).toBe(0);
    expect(zoomFrac(32)).toBe(1);
    expect(zoomWords(100)).toBe('×32');
  });
  it('keeps settings per lane and drops defaults', () => {
    let v = withView({}, 'res:1', { zoom: 8 });
    v = withView(v, 'ref', { db: true });
    expect(v).toEqual({ 'res:1': { zoom: 8 }, ref: { db: true } });
    expect(anyZoomed(v)).toBe(true);
    v = resetZoom(v);
    expect(v).toEqual({ ref: { db: true } });
    expect(anyZoomed(v)).toBe(false);
    expect(withView(v, 'ref', { db: false })).toEqual({});
    expect(withView({}, 'x', { h: 2000 }).x.h).toBe(600);
    expect(clampHeight(10)).toBe(40);
  });
  it('the dB view: −6 / −20 / −40 / −60 dBFS at 0.9 / 0.667 / 0.333 / 0 of the half lane', () => {
    expect([-6, -20, -40, -60, -90].map((d) => +dbFrac(d).toFixed(3))).toEqual([0.9, 0.667, 0.333, 0, 0]);
    const l = dbLines(100, 6);
    // mid 56, half 48
    expect(l.filter((x) => !x.mirror).map((x) => [x.label, x.y])).toEqual([['−6', 13], ['−20', 24], ['−40', 40], ['−60', 56]]);
    expect(l.filter((x) => x.mirror).map((x) => x.y)).toEqual([99, 88, 72]);
  });
});

describe('lane heights and fit lanes to window', () => {
  const lane = (id: string, group: string, kind: Lane['kind'], collapsed = false): Lane =>
    ({ id, group, kind, name: id, role: '', caption: '', audio: 'ready', collapsed });
  const st = { order: [], collapsed: new Set<string>(), expanded: new Set<string>() };
  const two = [lane('ref', 'ref', 'reference'), lane('res:1', 'res:1', 'result')];
  it('two lanes share the whole height in proportion, nothing else moves', () => {
    const r = rows(two, st, 1, { fit: 700 });
    expect(totalHeight(r)).toBe(700);
    expect(r.map((x) => x.h)).toEqual([332, 368]); // 76 : 84
    expect(r[1].y).toBe(332);
    expect(rows(two, st).map((x) => x.h)).toEqual([76, 84]);
  });
  it('collapsed lanes and group rows keep 24 px', () => {
    const ls = [lane('ref', 'ref', 'reference'), lane('src:1', '1', 'source'), lane('res:1', '1', 'result'), lane('keep:2', 'keep:2', 'kept', true)];
    const r = rows(ls, st, 1, { fit: 800 });
    expect(totalHeight(r)).toBe(800);
    expect(r.find((x) => x.kind === 'group')!.h).toBe(24);
    expect(r.find((x) => x.id === 'keep:2')!.h).toBe(24);
    expect(r.filter((x) => x.kind === 'lane' && !x.collapsed).every((x) => x.h > 200)).toBe(true);
  });
  it('lanes never shrink: six lanes taller than the window keep their heights', () => {
    const six = ['a', 'b', 'c', 'd', 'e', 'f'].map((k) => lane(k, k, 'result'));
    expect(rows(six, st, 1, { fit: 300 }).map((x) => x.h)).toEqual([84, 84, 84, 84, 84, 84]);
  });
  it('a dragged height is used as the lane height and weighs its share', () => {
    const r = rows(two, st, 1, { heights: { 'res:1': 210 } });
    expect(r.map((x) => x.h)).toEqual([76, 210]);
    expect(rows(two, st, 1, { heights: { 'res:1': 210 }, fit: 572 }).map((x) => x.h)).toEqual([152, 420]);
  });
});
