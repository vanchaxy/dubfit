import { describe, expect, it } from 'vitest';
import type { Job, ToolRun } from './model';
import { counts, logNote, logText, resultRoute, retryOf, stageChips, startedBy, taskList } from './tasks';

const now = new Date(2026, 10, 28, 12, 0, 0).getTime() / 1000;
const job = (id: number, state: string, o: Partial<Job> = {}): Job => ({
  id, kind: 'analyze', label: `job ${id}`, state, progress: 0.5, message: '', created_ts: now - 600 + id, actor: 'user', ...o,
});

describe('tasks list', () => {
  it('fixed sections, newest first, a finished task on top of Finished today', () => {
    const jobs = [
      job(1, 'succeeded', { started_ts: now - 500, finished_ts: now - 400 }),
      job(2, 'running', { started_ts: now - 300 }),
      job(3, 'queued'),
      job(4, 'running', { started_ts: now - 100 }),
      job(5, 'failed', { started_ts: now - 200, finished_ts: now - 10 }),
      job(6, 'succeeded', { created_ts: now - 86400 * 2, started_ts: now - 86400 * 2, finished_ts: now - 86400 * 2 + 5 }),
    ];
    const l = taskList(jobs, 'all', false, now);
    expect(l.sections.map((s) => s.section)).toEqual(['running', 'queued', 'today', 'earlier']);
    expect(l.sections[0].jobs.map((j) => j.id)).toEqual([4, 2]);
    expect(l.sections[2].jobs.map((j) => j.id)).toEqual([5, 1]);
    expect(l.sections[3].jobs.map((j) => j.id)).toEqual([6]);
    expect(l.shown).toBe(6);
  });

  it('filters with counts and Show all past 50', () => {
    const many = Array.from({ length: 60 }, (_, i) => job(i + 1, i % 10 === 0 ? 'failed' : 'succeeded', { finished_ts: now - 1000 + i, actor: i % 3 === 0 ? 'mcp' : 'user' }));
    many.push(job(99, 'interrupted', { finished_ts: now - 5 }));
    expect(counts(many)).toEqual({ all: 61, running: 0, failed: 7, claude: 20 });
    const l = taskList(many, 'all', false, now);
    expect([l.shown, l.total]).toEqual([50, 61]);
    expect(taskList(many, 'all', true, now).shown).toBe(61);
    expect(taskList(many, 'failed', false, now).total).toBe(7);
    expect(startedBy(many[0])).toBe('Claude');
  });

  it('retry only where a call or step exists; open result by kind', () => {
    expect(retryOf(job(1, 'failed', { track: '2:1' }))).toEqual({ tool: 'analyze_sync', args: { track: '2:1' } });
    expect(retryOf(job(1, 'failed', { kind: 'render' }))).toEqual({ route: 'render' });
    expect(retryOf(job(1, 'succeeded'))).toBeNull();
    expect(retryOf(job(1, 'failed', { kind: 'subsync' }))).toBeNull();
    expect(retryOf(job(1, 'cancelled', { kind: 'season_apply' }))).toBeNull();
    expect(resultRoute(job(1, 'succeeded', { kind: 'mux' }))?.route).toBe('mux');
    expect(resultRoute(job(1, 'failed'))).toBeNull();
  });
});

describe('task details', () => {
  it('stage chips with glyphs, times and the running percent', () => {
    const t0 = 1_000_000;
    const c = stageChips([
      { name: 'decoding reference and dub', state: 'done', started_ms: t0, ended_ms: t0 + 4000 },
      { name: 'sync analysis', state: 'running', started_ms: t0 + 4000 },
    ], 0.62, t0 + 9000);
    expect(c.map((x) => [x.glyph, x.name, x.time])).toEqual([['✓', 'Decoding reference and dub', '0:04'], ['▸', 'Sync analysis', '62 %']]);
    const f = stageChips([{ name: 'encode', state: 'failed', started_ms: t0, ended_ms: t0 + 3000 }], 1, t0);
    expect([f[0].glyph, f[0].cls]).toEqual(['×', 'err']);
  });

  it('the log text has one header per run, then its lines', () => {
    const runs: ToolRun[] = [
      { n: 1, program: 'ffmpeg', command: 'ffmpeg -i a.ac3', started_ms: 0, secs: 3.14, exit_code: 0, outcome: 'ok', lines: [{ stream: 'err', text: 'size=1' }], trimmed: 0 },
      { n: 2, program: 'deew', command: 'deew -i out.wav', started_ms: 0, secs: 2.9, exit_code: 1, outcome: 'failed', lines: [{ stream: 'err', text: '[DEE] ERROR: no space' }], trimmed: 0 },
      { n: 3, program: 'qaac64', command: 'qaac64 x.wav', started_ms: 0, secs: null, exit_code: null, outcome: null, lines: [], trimmed: 0 },
    ];
    expect(logText({ runs, dropped_runs: 0 })).toBe('$ ffmpeg -i a.ac3 (exit 0, 3.1 s)\nsize=1\n$ deew -i out.wav (exit 1, 2.9 s)\n[DEE] ERROR: no space\n$ qaac64 x.wav (running)\n');
    expect(logNote({ runs: runs.slice(0, 2) }, false)).toBe('2 tool runs · deew exit code 1');
    expect(logNote({ runs }, true)).toBe('live · 3 tool runs');
    const long: ToolRun = { ...runs[0], lines: Array.from({ length: 41 }, (_, i) => ({ stream: 'out', text: `l${i}` })), trimmed: 7 };
    expect(logText({ runs: [long], dropped_runs: 2 })).toContain('… 2 earlier tool runs not kept …\n');
    expect(logText({ runs: [long], dropped_runs: 0 })).toContain('l39\n… 7 lines trimmed …\nl40\n');
  });
});
