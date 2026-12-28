import { describe, expect, it } from 'vitest';
import type { LogLine } from './model';
import { AD_CATEGORIES, corpusNote, merge, paused, studioRows, visible } from './logs';

const L = (seq: number, level: LogLine['level'], area: string, message: string, job: number | null = null): LogLine => ({ seq, ts_ms: seq * 1000, level, area, message, job });
const lines = [
  L(1, 'info', 'jobs', 'Render started', 12),
  L(2, 'debug', 'tools', 'ffmpeg resolved'),
  L(3, 'info', 'tools', 'deew exit 1', 12),
  L(4, 'error', 'tools', 'deew: not enough space', 12),
  L(5, 'warn', 'mpv', 'still frames'),
  L(6, 'info', 'mcp', 'request from Claude: jobs_list · ok'),
];
const all = { level: 'debug' as const, areas: [], search: '', job: null };

describe('logs tab', () => {
  it('level shows that level and above; areas and search combine', () => {
    expect(visible(lines, { ...all, level: 'info' }).map((l) => l.seq)).toEqual([1, 3, 4, 5, 6]);
    expect(visible(lines, { ...all, level: 'error' }).map((l) => l.seq)).toEqual([4]);
    expect(visible(lines, { ...all, areas: ['tools'], search: 'DEEW' }).map((l) => l.seq)).toEqual([3, 4]);
    expect(visible(lines, { ...all, areas: ['playback', 'MCP'] }).map((l) => l.seq)).toEqual([5, 6]);
    expect(visible(lines, { ...all, areas: ['tasks'] }).map((l) => l.seq)).toEqual([1]);
  });

  it('a task filter keeps that job only', () => {
    expect(visible(lines, { ...all, job: 12 }).map((l) => l.seq)).toEqual([1, 3, 4]);
  });

  it('paused counts new lines without showing them; merging keeps order', () => {
    const p = paused(lines, { ...all, level: 'info' }, 3);
    expect(p.shown.map((l) => l.seq)).toEqual([1, 3]);
    expect(p.newLines).toBe(3);
    expect(merge(lines.slice(0, 3), lines.slice(2)).map((l) => l.seq)).toEqual([1, 2, 3, 4, 5, 6]);
  });
});

describe('ad corpus', () => {
  it('the quiet note under a decided card', () => {
    expect(corpusNote({ category: 'website_visit', studio: 'StudioA', decision: 'mute', ts_ms: 1 })).toBe('✓ Saved to ad corpus as website promo · StudioA');
    expect(corpusNote({ category: 'none', studio: 'StudioA', decision: 'not_an_ad', ts_ms: 1 })).toBe('✓ Saved to ad corpus as "not an ad" · StudioA — helps measure false alarms');
    // The corpus note's Edit offers every ad category, not "none".
    expect(AD_CATEGORIES.map(([k]) => k)).toContain('telegram_promo');
    expect(AD_CATEGORIES.some(([k]) => k === 'none')).toBe(false);
    expect(corpusNote(null)).toBeNull();
  });

  it('folds studios past the fifth', () => {
    const s = Array.from({ length: 7 }, (_, i) => ({ studio: `S${i}`, entries: 10 - i, not_an_ad: 1 }));
    const r = studioRows(s);
    expect(r.length).toBe(5);
    expect(r[4]).toEqual({ studio: 'Other (3 studios)', entries: 6 + 5 + 4, not_an_ad: 3 });
  });
});
