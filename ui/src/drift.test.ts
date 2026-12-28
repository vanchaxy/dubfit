import { describe, expect, it } from 'vitest';
import { driftSentence, frameFixCard, frameFixOption, partBars, pausesCard, planCards, type DriftPlans } from './drift';
import { acceptLine, optionLabel, reviewCard } from './words';
import type { ReviewItem } from './model';

const plans = (o: Partial<DriftPlans> = {}, fc: Partial<DriftPlans['frame_copy']> = {}): DriftPlans => ({
  ratio: 0.999957343, ppm: -42.7, drift_ms: 108.1, runtime_secs: 2530,
  cause: { rounded: '0.959', exact: '0.959040959', text: 'speed corrected 0.959 → 0.959040959 (rounded conversion)' },
  limit_ms: 20, choice: 'auto', picked: 'frame_copy', reason: '',
  frame_copy: {
    worst_ms: 19.2, reach_ms: 20, meets_limit: true, corrections: 1, drop: true, frame_ms: 32, reencoded_secs: 9.04, percent: 0.357,
    parts: [
      { segment: 0, start_secs: 2.6, end_secs: 519, drift_ms: 44, worst_ms: 19.2, fixes: 1 },
      { segment: 1, start_secs: 520.6, end_secs: 1073, drift_ms: 21, worst_ms: 11, fixes: 0 },
      { segment: 2, start_secs: 1074.6, end_secs: 1587, drift_ms: 17, worst_ms: 22, fixes: 0 },
    ],
    ...fc,
  },
  retime: { num: 999957343, den: 1000000000, worst_ms: 0.2, reencoded_secs: 2530, percent: 100 },
  ...o,
});

const item = (o: Partial<ReviewItem>): ReviewItem => ({
  key: 'review:7', track: '2:1', track_name: 'Ukrainian DUB', state: 'suggested', start_secs: 400, end_secs: 520, kind: 'review',
  template: 'frame_fix', numbers: {}, options: [], counts: true, ...o,
});

describe('small drift plans', () => {
  it('plan cards: numbers, suggested and the limit chip', () => {
    const d = plans();
    expect(driftSentence(d)).toBe('Drifts 43 ppm, about 108 ms over 42:10 — converted with 0.959 instead of 0.959040959 (rounded conversion).');
    const [fc, rt] = planCards(d);
    expect(fc.numbers).toBe('Worst sync 19 ms · 1 frame correction in silence · 9.0 s re-encoded (0.36 %)');
    expect(fc).toMatchObject({ on: true, suggested: true, chip: { ok: true, text: 'within 20 ms' } });
    expect(fc.caption).toContain('(part 1), one 32 ms frame is dropped at a silent point');
    expect(rt.numbers).toBe('Exact speed 0.959040959 · sync < 1 ms · 42:10 re-encoded (100 %)');
    expect(rt).toMatchObject({ on: false, suggested: false });
    // Over the limit: the retime is the pick; forced choices are not "suggested".
    const over = planCards(plans({ picked: 'retime', limit_ms: 10 }, { worst_ms: 19.2, meets_limit: false }));
    expect(over[0].chip).toEqual({ ok: false, text: 'over 10 ms' });
    expect(over[1]).toMatchObject({ on: true, suggested: true });
    expect(planCards(plans({ choice: 'frame_copy' }))[0].suggested).toBe(false);
    // Without a known cause the exact ratio is the measured one.
    expect(planCards(plans({ cause: null }))[1].numbers).toContain('Exact speed 0.999957343');
  });
  it('parts: bars and fixes', () => {
    const b = partBars(plans());
    expect(b.map((x) => x.text)).toEqual(['drift 44 ms → worst ±19 ms · 1 frame fix', 'drift 21 ms → worst ±11 ms', 'drift 17 ms → worst ±22 ms']);
    expect(b[0].before).toBe('100.00%');
    expect(b[2].over).toBe(true);
    expect(b[0].range).toBe('0:03–8:39');
    expect(b[0].limit).toBe('45.45%');
  });
});

describe('frame corrections and pauses', () => {
  const ff = item({
    numbers: { part: 1, frame_ms: 32, at_secs: 461.3, drift_ms: 44, worst_ms: 19, without_ms: 28, quiet_secs: 0.9, drop: true },
    options: [
      { name: 'at_1', recommended: true, possible: true, detail: 'drop one frame at 0:07:41.300 · quiet 0.9 s · worst 19 ms' },
      { name: 'at_2', recommended: false, possible: true, detail: 'drop one frame at 0:05:12.040 · quiet 1.4 s · worst 21 ms' },
    ],
  });
  it('frame correction card words', () => {
    expect(frameFixCard(ff)).toEqual({
      found: 'Part 1 drifts 44 ms, too far for the frame grid. One frame (32 ms) is dropped at 0:07:41.300, in 0.9 s of quiet.',
      why: 'Without it, part 1 ends 28 ms out of sync. Nothing is re-encoded: a whole frame is skipped.',
    });
    const c = reviewCard(ff);
    expect(c.title.startsWith('Frame correction · ')).toBe(true);
    expect(c.options.map((o) => o.label)).toEqual(['0:07:41.300 · quiet 0.9 s · worst 19 ms', '0:05:12.040 · quiet 1.4 s · worst 21 ms']);
    expect(optionLabel(ff, ff.options[0])).toBe('0:07:41.300 · quiet 0.9 s · worst 19 ms');
    expect(acceptLine(ff)).toBe('Drop one frame at 7:41.3 (worst sync 19 ms)');
    expect(frameFixOption()).toBe('Another quiet point');
    const ins = frameFixCard(item({ numbers: { part: 2, frame_ms: 32, at_secs: 10, drop: false } }));
    expect(ins.found).toContain('One silence frame (32 ms) is inserted at 0:00:10.000');
    expect(ins.why).toContain('a whole frame is added');
  });
  it('act-break pause card', () => {
    const p = (k: number, state: ReviewItem['state']) => item({ key: `fill@${k}-${k + 1}`, template: 'fill', kind: 'fill', state, start_secs: k, end_secs: k + 1.6, numbers: { pause: true, black_secs: 1.6 } });
    expect(pausesCard([item({})])).toBeNull();
    const c = pausesCard([p(100, 'confirmed'), p(600, 'confirmed'), item({})])!;
    expect(c.title).toBe('2 act-break pauses');
    expect(c.text).toBe('Black frames on the base (about 1.6 s each) where the dub has nothing. Filled from the original.');
    expect(c.caption).toContain('Auto-accepted');
    expect(c.keys).toEqual([{ track: '2:1', key: 'fill@100-101' }, { track: '2:1', key: 'fill@600-601' }]);
    expect(pausesCard([p(100, 'suggested')])!.caption).toContain('Reverted');
    expect(reviewCard(p(100, 'confirmed')).found).toContain('Act-break pause: black frames on the base');
  });
});
