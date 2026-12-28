import { describe, expect, it } from 'vitest';
import { clamp, fit, follow, MIN_SPP, rulerLabels, snap, spanWords, tc, ticks, tToX, xToT, zoomAt, zoomTo } from './timemap';
import { groups, move, rows } from './layout';
import { ariaName, isOpen, LOOK, next, wire } from './regions';
import type { Lane } from './model';

describe('time mapping', () => {
  const v = fit(1000, 1420);
  it('maps both ways and fits the film', () => {
    expect(v.start).toBe(0);
    expect(tToX(v, 1420)).toBeCloseTo(1000);
    expect(xToT(v, tToX(v, 601.2))).toBeCloseTo(601.2);
  });
  it('zooms around the pointer down to sub-sample and clamps', () => {
    let z = zoomAt(v, 0.01, 600, 1420);
    expect(tToX(z, 600)).toBeCloseTo(tToX(v, 600));
    for (let i = 0; i < 40; i++) z = zoomAt(z, 0.25, 600, 1420);
    expect(z.spp).toBeCloseTo(MIN_SPP);
    expect(clamp({ ...v, start: -50 }, 1420).start).toBe(0);
    expect(zoomAt(v, 100, 600, 1420).spp).toBeLessThanOrEqual((1420 / 1000) * 1.02);
  });
  it('zooms to a region with 2 s around it and follows the playhead', () => {
    const z = zoomTo(v, 601.2, 631.2, 1420);
    expect(z.start).toBeCloseTo(599.2);
    expect(z.start + z.width * z.spp).toBeCloseTo(633.2);
    const f = follow(z, 700, 1420);
    expect(f.start).toBeLessThan(700);
    expect(f.start + f.width * f.spp).toBeGreaterThan(700);
    expect(follow(z, 610, 1420)).toBe(z);
  });
  it('labels a ruler step under a second with milliseconds, never the same text twice', () => {
    // 2.2 s on 1000 px: a 0.2 s step.
    const fine = rulerLabels({ start: 0, spp: 0.0022, width: 1000 }).map((k) => k.text);
    expect(fine.slice(0, 3)).toEqual(['0:00:00.000', '0:00:00.200', '0:00:00.400']);
    expect(new Set(fine).size).toBe(fine.length);
    const whole = rulerLabels({ start: 595, spp: 0.06, width: 1000 }).map((k) => k.text);
    expect(whole[0]).toBe('0:10:00');
  });
  it('snaps, ticks and words', () => {
    expect(snap(10.0107, 1024 / 48000)).toBeCloseTo(469 * (1024 / 48000));
    expect(snap(1.23456, 0)).toBe(1.23456);
    const t = ticks({ start: 595, spp: 0.06, width: 1000 });
    expect(t[0].t).toBe(600);
    expect(t[1].t - t[0].t).toBe(10);
    expect(tc(601.2)).toBe('0:10:01.200');
    expect(tc(-0.5)).toBe('−0:00:00.500');
    expect(spanWords({ start: 0, spp: 0.06, width: 1000 })).toBe('60 s visible');
    expect(spanWords({ start: 0, spp: 1 / 48000, width: 480 })).toBe('480 samples visible');
  });
});

const lane = (id: string, group: string, kind: Lane['kind'], collapsed = false): Lane =>
  ({ id, group, kind, name: id, role: '', caption: '', audio: 'ready', collapsed }) as Lane;
const lanes: Lane[] = [
  lane('ref:0:3', '0:3', 'reference'),
  lane('src:2:1', '2:1', 'source'),
  lane('res:2:1', '2:1', 'result'),
  lane('enc:2:1', '2:1', 'reencoded', true),
  lane('keep:0:2', '0:2', 'kept', true),
  lane('subs:0:5', '0:5', 'subtitles'),
];

describe('lane layout', () => {
  const st = { order: [], collapsed: new Set<string>(), expanded: new Set<string>() };
  it('groups a fit under a header, collapsed lanes thin, y accumulates', () => {
    const r = rows(lanes, st);
    expect(r.map((x) => x.kind + ':' + x.id)).toEqual([
      'lane:ref:0:3', 'group:2:1', 'lane:src:2:1', 'lane:res:2:1', 'lane:enc:2:1', 'lane:keep:0:2', 'lane:subs:0:5',
    ]);
    expect(r[4].h).toBe(24);
    for (let i = 1; i < r.length; i++) expect(r[i].y).toBe(r[i - 1].y + r[i - 1].h);
  });
  it('collapses a group and reorders', () => {
    const r = rows(lanes, { ...st, collapsed: new Set(['2:1']) });
    expect(r.filter((x) => x.group === '2:1').length).toBe(1);
    const o = move(lanes, [], '0:5', -10);
    expect(groups(lanes, o)[0]).toBe('0:5');
    expect(rows(lanes, { ...st, expanded: new Set(['keep:0:2']) }).find((x) => x.id === 'keep:0:2')!.h).toBe(56);
  });
});

describe('region states', () => {
  it('every state has a text cue', () => {
    for (const s of Object.values(LOOK)) expect(s.word.length).toBeGreaterThan(0);
  });
  it('transitions', () => {
    expect(next('suggested', 'confirm')).toBe('confirmed');
    expect(next('needs', 'reject')).toBe('rejected');
    expect(next('confirmed', 'edit')).toBe('changed');
    expect(next('rejected', 'confirm')).toBeNull();
    expect(next('rejected', 'reset')).toBe('suggested');
    expect(next('suggested', 'reset')).toBeNull();
    expect(isOpen('needs') && isOpen('suggested') && !isOpen('changed')).toBe(true);
    expect(wire('reject')).toBe('rejected');
    expect(ariaName('cut', 'suggested', '0:10:01.200', '0:10:31.200', 'cut 30.0 s')).toBe('Cut, suggested, 0:10:01.200 to 0:10:31.200, cut 30.0 s');
  });
});
