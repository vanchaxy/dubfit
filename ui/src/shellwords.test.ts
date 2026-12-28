import { describe, expect, it } from 'vitest';
import type { Activity, Approval, Job, LogLine, Workflow } from './model';
import { approvalRows, arrivalToast, openDialogs, backgroundWork, clampDrawer, firstRoute, historyRows, logsEntry, routeOf, sixSteps, statusLeft, stepKey, stepOf, tasksEntry, toggleDrawer } from './shellwords';

/** An episode in Check as `workflow_status` gives it. */
const example: Workflow = {
  current: 5,
  steps: [
    { id: 'base', name: 'Base', state: 'done', text: 'Example Show S01E01 BDRip' },
    { id: 'sources', name: 'Sources', state: 'done', text: '1 base · 10 files' },
    { id: 'roles', name: 'Track roles', state: 'done', text: '21 tracks out · confirmed' },
    { id: 'analyze', name: 'Analyze', state: 'done', text: '8 dubs · 10 subtitle tracks' },
    { id: 'review', name: 'Review', state: 'needs_you', text: '3 open of 11', count: 3 },
    { id: 'render', name: 'Render + QC', state: 'needs_rerun', text: '8 rendered · 5 changed since' },
    { id: 'mux', name: 'Mux', state: 'not_started', text: 'waits for Check' },
  ],
};

describe('six steps from seven', () => {
  it('maps the seven steps to the six lines', () => {
    const s = sixSteps(example);
    expect(s.map((x) => `${x.n} ${x.name}`)).toEqual(['1 Base and sources', '2 Track roles', '3 Sync', '4 Check', '5 Render + QC', '6 Mux']);
    expect(s.map((x) => x.route)).toEqual(['intake', 'roles', 'sync', 'check', 'render', 'mux']);
    expect(s.map((x) => x.sub)).toEqual(['1 base · 10 files', '21 tracks out · confirmed', '8 dubs · 10 subtitle tracks', '3 open of 11', '8 rendered · 5 changed since', 'waits for Check']);
    expect(s.map((x) => x.glyph)).toEqual(['✓', '✓', '✓', '●', '!', '○']);
    expect(s.map((x) => x.word)).toEqual(['done', 'done', 'done', 'open', 'needs a look', 'not started']);
  });

  it('base and sources: the less advanced state; the base line until a base is chosen', () => {
    const fresh: Workflow = { current: 1, steps: [
      { id: 'base', name: 'Base', state: 'not_started', text: "Choose the release whose video you'll keep" },
      { id: 'sources', name: 'Sources', state: 'not_started', text: 'Add dubs and subtitles' },
      ...example.steps.slice(2).map((x) => ({ ...x, state: 'not_started' as const, text: '—' })),
    ] };
    const s = sixSteps(fresh);
    expect(s[0].sub).toBe("Choose the release whose video you'll keep");
    expect(s[0].glyph).toBe('○');
    expect(s[1].sub).toBe('waiting');
    const half = { ...fresh, steps: [{ ...fresh.steps[0], state: 'done' as const }, { ...fresh.steps[1], state: 'needs_you' as const }, ...fresh.steps.slice(2)] };
    expect(sixSteps(half)[0]).toMatchObject({ state: 'needs_you', sub: 'Add dubs and subtitles' });
    const blocked = { ...fresh, steps: [{ ...fresh.steps[0], state: 'blocked' as const, text: 'This file has no video.' }, { ...fresh.steps[1], state: 'done' as const }, ...fresh.steps.slice(2)] };
    expect(sixSteps(blocked)[0]).toMatchObject({ glyph: '×', word: 'blocked', sub: 'This file has no video.' });
  });

  it('a running step shows its percent once, live from the jobs', () => {
    const w: Workflow = { ...example, steps: example.steps.map((x) => (x.id === 'analyze' ? { ...x, state: 'in_progress' as const, text: 'In progress · 0 % · 2 of 14 done', progress: 0 } : x)) };
    const job = (kind: string, state: string, progress: number) => ({ id: 1, kind, label: '', state, progress, message: '', created_ts: 0, actor: 'user' }) as Job;
    const s = sixSteps(w, [job('analyze', 'running', 0.5), job('ads', 'running', 0.3), job('ads', 'queued', 0)]);
    expect(s[2].sub).toBe('2 of 14 done');
    expect(s[2].progress).toBeCloseTo(0.4);
    expect(sixSteps(w)[2]).toMatchObject({ sub: '2 of 14 done', progress: 0 });
  });

  it("the core's step lines use the six steps' names", () => {
    const w: Workflow = { current: 5, steps: [
      ...['base', 'sources', 'roles', 'analyze', 'review'].map((id) => ({ id, name: id, state: 'done' as const, text: 'ok' })),
      { id: 'render', name: 'Render + QC', state: 'not_started', text: 'Waits for Review' },
      { id: 'mux', name: 'Mux', state: 'not_started', text: 'Next: Analyze 2 tracks' },
    ] };
    const s = sixSteps(w);
    expect(s[4].sub).toBe('Waits for Check');
    expect(s[5].sub).toBe('Next: Sync 2 tracks');
  });

  it('without a project every step waits for one', () => {
    expect(sixSteps(null).every((x) => x.glyph === '○' && x.sub === 'open a project')).toBe(true);
  });

  it('Ctrl+1 … Ctrl+6 go to the steps; Ctrl+7 does nothing', () => {
    expect(['1', '2', '3', '4', '5', '6'].map(stepKey)).toEqual(['intake', 'roles', 'sync', 'check', 'render', 'mux']);
    expect(stepKey('7')).toBeNull();
    expect(stepKey('0')).toBeNull();
  });

  it('the old routes open their current step', () => {
    expect(['base', 'sources', 'analyze', 'review'].map(routeOf)).toEqual(['intake', 'intake', 'sync', 'check']);
    // The editor is Check's timeline now.
    expect(routeOf('editor')).toBe('check');
    expect(stepOf('check')).toBe(4);
    expect([1, 2, 3, 4, 5, 6, 7].map(routeOf)).toEqual(['intake', 'intake', 'roles', 'sync', 'check', 'render', 'mux']);
    expect(stepOf('settings')).toBeNull();
    expect(routeOf('nonsense')).toBe('home');
    expect(firstRoute(null)).toBe('intake');
    expect(firstRoute(example)).toBe('roles');
  });
});

const job = (id: number, state: string, progress = 0, kind = 'render', label = 'Studio D'): Job => ({ id, kind, label, state, progress, message: '', created_ts: 1, actor: 'gui' });
const log = (seq: number, level: LogLine['level']): LogLine => ({ seq, ts_ms: seq, level, area: 'tools', message: 'm' } as LogLine);

describe('the status bar per screen', () => {
  const time = { playhead: '0:10:08.900', selection: '10:08.600 – 10:09.800 · 8 dubs', snap: 'audio frames', hearing: 'base + StudioA' };
  it('Playhead, Selection, Snap and Hearing only where there is a timeline', () => {
    expect(statusLeft('check', true, time)).toEqual({ kind: 'time', time });
    for (const r of ['intake', 'roles', 'sync', 'render', 'mux', 'season', 'settings', 'home'] as const) {
      expect(statusLeft(r, true, time).kind).toBe('note');
    }
  });
  it("otherwise the screen's note", () => {
    expect(statusLeft('roles', true, null)).toEqual({ kind: 'note', note: 'Every change here is one undo step' });
    expect(statusLeft('intake', true, null)).toEqual({ kind: 'note', note: 'Probing reads each file once; demuxed streams are cached for Sync' });
    expect(statusLeft('intake', false, null)).toEqual({ kind: 'note', note: 'No project open' });
    expect(statusLeft('settings', false, null).kind).toBe('note');
    expect(statusLeft('render', true, null, 'Rendering 2 dubs')).toEqual({ kind: 'note', note: 'Rendering 2 dubs' });
  });
  it('Tasks, Logs and the background work', () => {
    expect(tasksEntry([job(1, 'running', 0.61), job(2, 'queued'), job(3, 'succeeded')])).toBe('Tasks · 2 running');
    expect(tasksEntry([job(3, 'failed')])).toBe('Tasks');
    expect(logsEntry([log(1, 'warn'), log(2, 'info')], 0)).toEqual({ text: '1 warning', cls: 'warn' });
    expect(logsEntry([log(1, 'warn'), log(2, 'error'), log(3, 'error')], 0)).toEqual({ text: '2 errors', cls: 'err' });
    expect(logsEntry([log(1, 'warn')], 1).text).toBe('');
    expect(backgroundWork([job(1, 'running', 0.61)], (j) => `Render · ${j.label}`)).toBe('▸ Render · Studio D 61 %');
    expect(backgroundWork([job(1, 'running', 0.61), job(2, 'running', 0.4)], (j) => j.label)).toBe('▸ Studio D 61 % · +1');
    expect(backgroundWork([job(2, 'queued')], (j) => j.label)).toBe('○ waiting for a free worker');
    expect(backgroundWork([], (j) => j.label)).toBeNull();
  });
});

describe('drawers', () => {
  it('one open at a time; the open one closes; Esc closes', () => {
    expect(toggleDrawer(null, 'tasks')).toBe('tasks');
    expect(toggleDrawer('tasks', 'logs')).toBe('logs');
    expect(toggleDrawer('logs', 'logs')).toBeNull();
  });
  it('the height stays between 160 px and the window minus 160 px; 45 % by default', () => {
    expect(clampDrawer(null, 1000)).toBe(450);
    expect(clampDrawer(40, 1000)).toBe(160);
    expect(clampDrawer(5000, 1000)).toBe(840);
    expect(clampDrawer(400.4, 768)).toBe(400);
    expect(clampDrawer(300, 200)).toBe(160);
  });
});

describe('History rows', () => {
  const t = (h: number, m: number) => new Date(2026, 11, 1, h, m).getTime() / 1000;
  const act: Activity = {
    other_branch_nodes: 0, approvals_pending: 0, claude: { changes: [], jobs: [], requests: [] },
    history: [
      { id: 9, ts: t(14, 1), actor: 'you', text: 'Render 5 dubs approved', current: true },
      { id: 8, ts: t(13, 58), actor: 'you', text: 'Silence 0–192 ms in 5 dubs', current: false },
      { id: 7, ts: t(13, 24), actor: 'claude', text: 'Marker at 22:10', current: false, batch: 'b1' },
      { id: 6, ts: t(13, 23), actor: 'claude', text: 'Gain −3 dB', current: false, batch: 'b1' },
      { id: 5, ts: t(13, 22), actor: 'claude', text: 'Fill at 22:01', current: false, batch: 'b1' },
      { id: 4, ts: t(12, 0), actor: 'claude', text: 'Role change', current: false, batch: 'b0' },
      { id: 3, ts: t(11, 28), actor: 'auto', text: 'Sync · 8 dubs', current: false },
      { id: 2, ts: t(11, 0), actor: 'you', text: 'Checkpoint: before sync', current: false, checkpoint: true },
    ],
  };
  it('who made each change and how to go back to it', () => {
    const r = historyRows(act);
    expect(r.map((x) => x.who)).toEqual(['You', 'You', 'Claude', 'Claude', 'App', 'You']);
    expect(r.map((x) => x.act)).toEqual([null, 'Go back here', 'Undo the session', 'Go back here', 'Go back here', 'Go back here']);
    expect(r[0].time).toBe('14:01');
    expect(r[2]).toMatchObject({ batch: 'b1', time: '13:22–13:24', text: 'Session: 3 changes — Fill at 22:01 …' });
    // A one-change session is a plain row.
    expect(r[3]).toMatchObject({ id: 4, batch: null, text: 'Role change' });
    expect(r[5]).toMatchObject({ checkpoint: true, text: 'before sync' });
  });
  it('no activity, no rows', () => {
    expect(historyRows(null)).toEqual([]);
  });
});

describe('the approvals list', () => {
  const ap = (id: number, state: string, actor: string, plain: any, ts: number): Approval => ({ id, op: 'x', kinds: [], summary: '', plain, actor, state, created_ts: ts });
  it('pending first with who and "waiting", then the decided ones newest first', () => {
    const rows = approvalRows([
      ap(1, 'denied', 'mcp', { what: 'delete' }, new Date(2026, 11, 1, 12, 2).getTime() / 1000),
      ap(2, 'approved', 'gui', { what: 'render_batch', renders: new Array(8).fill({}) }, new Date(2026, 11, 1, 13, 40).getTime() / 1000),
      ap(3, 'pending', 'gui', { what: 'mux' }, 300),
      ap(4, 'pending', 'mcp', { what: 'render_batch', renders: new Array(5).fill({}) }, 400),
    ]);
    expect(rows.map((r) => `${r.glyph} ${r.what} · ${r.sub}`)).toEqual([
      '! Mux the release file · you · waiting',
      '! Render 5 dubs · Claude · waiting',
      '✓ Render 8 dubs · you · approved 13:40',
      '× Clear the project cache · Claude · denied 12:02',
    ]);
    expect(rows.filter((r) => r.pending).length).toBe(2);
  });
});

describe('approvals never open by themselves', () => {
  const ap = (id: number, actor: string, state = 'pending', plain: any = { what: 'render_batch', renders: [{}, {}, {}, {}, {}] }): Approval =>
    ({ id, op: 'render_all', kinds: ['render'], summary: '', plain, actor, state, created_ts: id });

  it('keeps only the dialogs the user opened, while pending, after a refresh', () => {
    const list = [ap(1, 'user'), ap(2, 'mcp'), ap(3, 'user', 'approved')];
    expect(openDialogs([], list)).toEqual([]);
    expect(openDialogs([ap(1, 'user'), ap(3, 'user')], list).map((a) => a.id)).toEqual([1]);
    // Its latest data replaces what the dialog had.
    const newer = { ...ap(1, 'user'), summary: 'new' };
    expect(openDialogs([ap(1, 'user')], [newer])[0].summary).toBe('new');
  });

  it('shows a toast for a request that arrived by itself, none for the user\'s own', () => {
    expect(arrivalToast(ap(2, 'mcp'), [])).toBe('Claude asks to render 5 dubs');
    expect(arrivalToast(ap(4, 'user', 'pending', { what: 'mux' }), [])).toBe('Waiting for your approval: mux the release file');
    expect(arrivalToast(ap(4, 'user'), [4])).toBeNull();
    expect(arrivalToast(ap(5, 'mcp', 'denied'), [])).toBeNull();
  });
});
