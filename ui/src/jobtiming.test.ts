import { describe, expect, it } from 'vitest';
import { detailWords, pace, secondsLeft, stepWords, timeWords, type TimingJob } from './jobtiming';

const now = 1_000_000_000;
const job = (x: Partial<TimingJob> = {}): TimingJob => ({ kind: 'analyze', state: 'running', progress: 0.5, message: 'Ads', created_ts: now / 1000 - 600, started_ts: now / 1000 - 600, ...x });

describe('task timing', () => {
  it('words a tool’s progress', () => {
    expect(detailWords({ tool: 'whisper', done: 312, total: 1500, unit: 's', rate: 4.6, at_ms: now })).toBe('whisper 312 of 1500 s · 4.6 audio s/s');
    expect(detailWords({ tool: 'qaac', fraction: 0.45, at_ms: now })).toBe('qaac 45 %');
    expect(detailWords({ tool: 'ffmpeg', done: 120.4, unit: 's', at_ms: now })).toBe('ffmpeg 120 s');
    expect(detailWords(null)).toBe('');
  });
  it('time left: live, the tool’s rate, the history, queued', () => {
    expect(secondsLeft(job(), now)).toBe(600);
    expect(secondsLeft(job({ progress: 0.6, detail: { tool: 'whisper', done: 300, total: 1500, unit: 's', rate: 1, at_ms: now } }), now)).toBe(1200);
    expect(secondsLeft(job({ progress: 0.02, started_ts: now / 1000 - 60 }), now, { median_secs: 400, runs: 5 })).toBe(340);
    expect(secondsLeft(job({ state: 'queued' }), now, { median_secs: 400, runs: 5 })).toBe(400);
    expect(secondsLeft(job({ progress: 0.01 }), now)).toBeNull();
    expect(timeWords(job(), now)).toBe('10 min · about 10 min left');
    expect(timeWords(job({ state: 'queued' }), now, { median_secs: 360, runs: 3 })).toBe('usually ~6 min');
  });
  it('slow while still reporting, stuck after 5 min of nothing', () => {
    const recent = { at_ms: now - 5_000 };
    expect(pace(job({ detail: { tool: 'whisper', rate: 1.2, ...recent } }), now, { median_secs: 300, runs: 5, rates: { whisper: 4.5 } }).state).toBe('slow');
    expect(pace(job({ detail: { tool: 'whisper', rate: 4.2, ...recent } }), now, { median_secs: 900, runs: 5, rates: { whisper: 4.5 } }).state).toBe('ok');
    expect(pace(job({ updated_ms: now - 20_000 }), now, { median_secs: 200, runs: 4 }).state).toBe('slow');
    const st = pace(job({ updated_ms: now - 7 * 60_000, started_ts: now / 1000 - 900 }), now);
    expect(st).toEqual({ state: 'stuck', words: 'No progress for 7 min — maybe stuck' });
    expect(pace(job({ state: 'succeeded', updated_ms: 0 }), now).state).toBe('ok');
  });
  it('says the step and x of ~y', () => {
    expect(stepWords(job({ stages: [{ name: 'a' }, { name: 'b' }, { name: 'Ads' }], detail: { tool: 'whisper', done: 312, total: 1500, unit: 's', rate: 4.6, at_ms: now } }), { median_secs: 1, runs: 3, stages: 7 }))
      .toBe('Ads · step 3 of ~7 · whisper 312 of 1500 s · 4.6 audio s/s');
    expect(stepWords(job({ stages: [] }))).toBe('Ads · step 1');
  });
});
