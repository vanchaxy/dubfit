import { describe, expect, it } from 'vitest';
import type { Lane } from './model';
import { frameSecs, gridLane, laneCtx, snapIn, snappedEdges, snappedRows, snapWords } from './grid';
import { format, parse, step, unitSecs } from '../timefield';
import { nudgeEdge } from './nav';
import { selOnWords, selStatus } from './selwords';

// The dubs differ in codec and rate; the base is Opus.
const audio = (id: string, kind: Lane['kind'], name: string, fit: string | undefined, rate: number, n: number, codec: string): Lane => ({
  id, group: fit ?? 'base', kind, name, role: '', caption: '', audio: 'ready', collapsed: false, fit,
  rate, frame_samples: n, frame_secs: n / rate, codec,
});
const lanes: Lane[] = [
  audio('ref:0:1', 'reference', 'Japanese', undefined, 48000, 960, 'opus'),
  audio('src:a1', 'source', 'StudioA', 'a1', 48000, 1536, 'eac3'),
  audio('res:a1', 'result', 'StudioA', 'a1', 48000, 1536, 'eac3'),
  audio('res:p1', 'result', 'ПрикладПродакшн', 'p1', 48000, 1024, 'aac'),
  audio('res:b1', 'result', 'StudioB', 'b1', 44100, 1024, 'aac'),
  { id: 'subs:5:3', group: '5:3', kind: 'subtitles', name: 'Ukrainian Forced', role: '', caption: '', audio: 'none', collapsed: false, follows: 'b1' },
];
const name = (l: Lane) => l.name;

describe('the grid follows the selected track', () => {
  it('the selection\'s lane, else the pointer\'s, else the first dub', () => {
    expect(gridLane({ lanes, sel: 'res:b1' })?.id).toBe('res:b1');
    expect(gridLane({ lanes, sel: 'res:b1', pointer: 'res:a1' })?.id).toBe('res:b1');
    expect(gridLane({ lanes, pointer: 'ref:0:1' })?.id).toBe('ref:0:1');
    expect(gridLane({ lanes })?.id).toBe('res:a1');
    // A subtitle lane: the dub it follows.
    expect(gridLane({ lanes, sel: 'subs:5:3' })?.id).toBe('res:b1');
  });

  it('each codec\'s frame: E-AC-3 32 ms, AAC 21.333 ms, AAC 44.1 kHz 23.220 ms, Opus 20 ms', () => {
    const ms = (id: string) => +(frameSecs(lanes.find((l) => l.id === id)) * 1000).toFixed(3);
    expect([ms('res:a1'), ms('res:p1'), ms('res:b1'), ms('ref:0:1')]).toEqual([32, 21.333, 23.22, 20]);
    expect(snapWords(laneCtx(lanes[3], null))).toBe('audio frames (AAC 21.333 ms)');
    expect(snapWords(laneCtx(lanes[2], null))).toBe('audio frames (E-AC-3 32.000 ms)');
    expect(snapWords(laneCtx(lanes[4], null))).toBe('audio frames (AAC 23.220 ms)');
    // Without per-lane facts (an old core): 48 kHz and the timeline's frame.
    expect(laneCtx(undefined, null, 0.032).frameSamples).toBe(1536);
  });

  it('the time field\'s units on a 44.1 kHz AAC dub', () => {
    const c = laneCtx(lanes[4], 23.976);
    expect(c.rate).toBe(44100);
    expect(unitSecs('aframes', c)).toBeCloseTo(1024 / 44100, 12);
    expect(format(1, 'samples', c)).toBe('44100');
    expect(format(1024 * 9 / 44100, 'aframes', c)).toBe('9');
    expect(parse('9216smp', 'hms', c)).toEqual({ secs: Math.round((9216 / 44100) * 1e9) / 1e9 });
    expect(step(0, 'aframes', c, 1)).toBeCloseTo(0.02322, 5);
    // The selection bar in samples says 44.1 kHz and AAC frames.
    const w = selOnWords({ sel: { a: 0, b: 1024 * 9 / 44100, lane: 'res:b1' }, lanes, maps: {}, scopeAll: false, unit: 'samples', ctx: c, name });
    expect(w).toBe('samples at 44.1 kHz · on StudioB · no dub audio here (filled or silent) · = 0.209 s, 9 AAC frames');
    expect(selStatus({ sel: { a: 0, b: 1024 * 9 / 44100, lane: 'res:b1' }, lanes, maps: {}, scopeAll: false, unit: 'samples', ctx: c, name })).toBe('0 – 9216 smp (0.209 s) · StudioB');
  });

  it('←/→ step the grid track\'s frames and land on them', () => {
    // A selection made on AAC 48 kHz (9 frames = 0.192 s) moved to the
    // E-AC-3 dub: the end steps onto its 32 ms frames.
    const f = frameSecs(lanes[2]);
    expect(nudgeEdge({ a: 0, b: 0.2133333 }, 'b', 1, f).b).toBeCloseTo(0.224, 9);
    expect(nudgeEdge({ a: 0, b: 0.2133333 }, 'b', -1, f).b).toBeCloseTo(0.192, 9);
  });
});

describe('one edit in several dubs snaps in each', () => {
  it('each dub\'s snapped edges when they differ', () => {
    expect(snapIn(0.192, lanes[4])).toBeCloseTo(8 * 1024 / 44100, 12);
    const w = snappedEdges({ a: 0, b: 0.2 }, ['a1', 'p1', 'b1'], lanes, name);
    // Only the dubs off the common edges, then the rest in one.
    expect(w).toBe('StudioB 0–0.209 s · the other 2: 0–0.192 s');
    expect(snappedRows({ a: 0, b: 0.2 }, ['a1', 'p1', 'b1'], lanes, name)?.map((r) => [r.name, r.words, r.differs])).toEqual([
      ['StudioA', '0–0.192 s', false], ['ПрикладПродакшн', '0–0.192 s', false], ['StudioB', '0–0.209 s', true],
    ]);
    // One dub, or every dub on the same edges: nothing to say.
    expect(snappedEdges({ a: 0, b: 0.2 }, ['p1'], lanes, name)).toBeNull();
    expect(snappedEdges({ a: 0, b: 0.192 }, ['a1', 'p1'], lanes, name)).toBeNull();
    // Over a minute: m:ss.mmm.
    expect(snappedEdges({ a: 608.6, b: 609.8 }, ['a1', 'b1'], lanes, name)).toBe('StudioB 10:08.595–10:09.802 · StudioA 10:08.608–10:09.792');
    // In the selection bar.
    expect(selOnWords({ sel: { a: 0, b: 0.2, lane: 'res:a1' }, lanes, maps: {}, scopeAll: true, unit: 'hms', ctx: laneCtx(lanes[2], null), name, fits: ['a1', 'p1', 'b1'] }))
      .toBe("on the 3 dubs' results · same content on every lane · snapped: StudioB 0–0.209 s · the other 2: 0–0.192 s");
  });
});
