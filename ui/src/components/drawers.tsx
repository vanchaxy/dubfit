// The drawers from the status bar: Tasks, Logs and History rise over the
// lower part of the screen, one at a time; Esc or a click outside closes; the top
// edge drags to resize.

import { askConfirm, askText } from '../ask';
import { useEffect, useRef, useState } from 'preact/hooks';
import { copyText, call, pickPath } from '../bridge';
import { go, openDrawer, openInLog, run, setDrawerHeight, toast } from '../actions';
import type { Job, JobLog, LogLevel } from '../model';
import { AREA_CHIPS, LEVEL_CLS, LEVEL_WORD, areaChip, clockMs, linesText, paused, visible } from '../logs';
import { SECTION_WORD, SHOWN, counts, hhmm, logNote, logText, mss, resultRoute, retryOf, runStatus, stageChips, startedBy, stateWord, taskList, type TaskFilter } from '../tasks';
import { taskFailure } from '../words4';
import { pace, stepWords, timeWords } from '../jobtiming';
import { clampDrawer, historyRows, type Drawer } from '../shellwords';
import { get, set, useStore } from '../store';

const running = (j: Job) => j.state === 'running' || j.state === 'queued';

function elapsed(j: Job): number {
  return (j.finished_ts ?? Date.now() / 1000) - (j.started_ts ?? j.created_ts);
}

/** The caption under a task's name: stage while running, result or
 * failure in words when finished. */
function taskCaption(j: Job): string {
  if (j.state === 'running' || j.state === 'queued') return j.state === 'queued' ? 'waiting for a free worker' : stepWords(j, get().jobTimes[j.kind]);
  if (j.state === 'succeeded') return !j.message || j.message === 'done' ? 'Done' : j.message;
  return taskFailure(j.kind, j.error, j.state).text;
}

async function retry(j: Job) {
  const r = retryOf(j);
  if (!r) return;
  if ('route' in r) return go(r.route as any);
  await run(r.tool, r.args, 'Started again');
}

/** A stuck task: stop it, then start the same work again. */
async function stopAndRetry(j: Job) {
  await run('job_cancel', { id: j.id }, 'Stopped');
  const r = retryOf({ ...j, state: 'failed' });
  if (r && !('route' in r)) await run(r.tool, r.args, 'Started again');
}

function openResult(j: Job) {
  const r = resultRoute(j);
  if (!r) return;
  if (r.route === 'check' && j.track) set({ selected: j.track });
  if (r.route === 'settings') set({ settingsTab: 'tools' });
  go(r.route as any);
}

function cancelTask(j: Job) {
  void askConfirm({ title: `Stop "${taskName(j)}"?`, ok: 'Stop the task', cancel: 'Keep it running', danger: true }).then((y) => { if (y) run('job_cancel', { id: j.id }, 'Cancelled'); });
}

function TasksPanel() {
  const s = useStore();
  if (!s.jobs.length) return <div class="drawer__empty"><div class="empty drawer-note"><span class="h-heading">No tasks yet.</span> Analysis, renders, checks and muxes show here, each with its stages and tool logs. They're kept with the project.</div></div>;
  const list = taskList(s.jobs, s.taskFilter, s.tasksAll);
  const n = counts(s.jobs);
  const flat = list.sections.flatMap((x) => x.jobs);
  const sel = s.jobs.find((j) => j.id === s.taskSel) ?? flat[0] ?? null;
  const onKey = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).tagName === 'BUTTON' && e.key === 'Enter') return;
    const i = sel ? flat.findIndex((j) => j.id === sel.id) : -1;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault(); e.stopPropagation();
      const k = Math.max(0, Math.min(flat.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)));
      if (flat[k]) set({ taskSel: flat[k].id });
    } else if (e.key === 'Enter' && sel) { e.preventDefault(); e.stopPropagation(); openResult(sel); }
    else if (e.key === 'Delete' && sel && running(sel)) { e.preventDefault(); e.stopPropagation(); cancelTask(sel); }
    else if ((e.key === 'r' || e.key === 'R') && sel && retryOf(sel)) { e.preventDefault(); e.stopPropagation(); retry(sel); }
  };
  const F: [TaskFilter, string][] = [['all', 'All'], ['running', 'Running'], ['failed', 'Failed'], ['claude', 'Claude']];
  return (
    <div class="tasks">
      <div class="tasks__list">
        <div class="tasks__bar">
          <span class="seg seg--sm" role="radiogroup" aria-label="Filter tasks">
            {F.map(([k, l]) => <button type="button" role="radio" aria-checked={s.taskFilter === k} class={s.taskFilter === k ? 'on' : ''} onClick={() => set({ taskFilter: k })}>{l} {n[k]}</button>)}
          </span>
          <span class="sp"></span>
          <span class="df-caption">{list.shown < list.total ? `showing ${list.shown} of ${list.total} · ` : ''}kept with the project</span>
          {list.shown < list.total && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => set({ tasksAll: true })}>Show all ({list.total})</button>}
          {s.tasksAll && list.total > SHOWN && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => set({ tasksAll: false })}>Show fewer</button>}
        </div>
        <div class="tk tk--head" aria-hidden="true"><span>State</span><span>Task</span><span>Started by</span><span>Start</span><span>Time</span><span>Progress</span><span></span></div>
        <div class="tasks__rows" role="listbox" aria-label="Tasks" tabIndex={0} onKeyDown={onKey}>
          {!flat.length && <div class="empty drawer-note">No tasks match this filter.</div>}
          {list.sections.map((sec) => (
            <>
              <div class="tk tk--sec" role="presentation">{SECTION_WORD[sec.section]}</div>
              {sec.jobs.map((j) => {
                const w = stateWord(j.state);
                const r = running(j);
                const hist = s.jobTimes[j.kind];
                const left = r ? timeWords(j, Date.now(), hist) : null;
                const p = pace(j, Date.now(), hist);
                const by = startedBy(j);
                const re = retryOf(j);
                const res = resultRoute(j);
                return (
                  <div class={sel?.id === j.id ? 'tk tk--sel' : 'tk'} role="option" aria-selected={sel?.id === j.id} onClick={() => set({ taskSel: j.id })}
                    aria-label={`${taskName(j)}: ${w.word}${r ? `, ${Math.round(j.progress * 100)}%` : ''}`}>
                    <span class={w.cls}><b aria-hidden="true">{w.glyph}</b> {w.word}</span>
                    <span class="ell" title={`${taskName(j)} — ${taskCaption(j)}`}><span class="h-heading">{taskName(j)}</span> <span class="df-caption">{taskCaption(j)}</span></span>
                    <span>{by === 'Claude' ? <span class="df-chip df-chip--info">Claude</span> : <span class="df-caption">{by}</span>}</span>
                    <span class="df-mono df-muted">{j.state === 'queued' ? '—' : hhmm(j.started_ts ?? j.created_ts)}</span>
                    <span class={`df-mono${p.state === 'stuck' ? ' err' : p.state === 'slow' ? ' warn' : ''}`} title={p.words || undefined}>{j.state === 'queued' ? (left || '—') : left ?? mss(elapsed(j))}</span>
                    <span><div class={`df-bar tk__bar ${w.bar}`}><i style={{ width: `${r ? Math.round(j.progress * 100) : j.state === 'succeeded' || j.state === 'failed' ? 100 : Math.round(j.progress * 100)}%` }}></i></div></span>
                    <span class="row g4 end">
                      {r && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={(e) => { e.stopPropagation(); cancelTask(j); }}>Cancel</button>}
                      {p.state === 'stuck' && <span class="err small" title={p.words}>stuck?</span>}
                      {p.state === 'slow' && <span class="warn small" title={p.words}>slow</span>}
                      {p.state === 'stuck' && retryOf({ ...j, state: 'failed' }) && <button class="df-btn df-btn--quiet btn-xs" type="button" title="Stop it and start it again" onClick={(e) => { e.stopPropagation(); void stopAndRetry(j); }}>Retry</button>}
                      {re && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={(e) => { e.stopPropagation(); retry(j); }}>Retry</button>}
                      {res && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={(e) => { e.stopPropagation(); openResult(j); }}>Open result</button>}
                    </span>
                  </div>
                );
              })}
            </>
          ))}
        </div>
      </div>
      {sel && <TaskDetails j={sel} />}
    </div>
  );
}

/** The selected task: stages, result or failure, the live tool log. */
function TaskDetails({ j }: { j: Job }) {
  const [log, setLog] = useState<JobLog | null>(null);
  const live = running(j);
  useEffect(() => {
    let stop = false;
    let t: ReturnType<typeof setTimeout> | null = null;
    const load = async () => {
      const l = await call<JobLog>('job_log', { id: j.id }).catch(() => null);
      if (stop) return;
      setLog(l);
      if (live) t = setTimeout(load, 1000);
    };
    setLog(null);
    load();
    return () => { stop = true; if (t) clearTimeout(t); };
  }, [j.id, live, j.state]);
  const w = stateWord(j.state);
  const stages = stageChips(log?.stages ?? j.stages ?? [], j.progress);
  const fail = j.state === 'failed' || j.state === 'interrupted' ? taskFailure(j.kind, j.error, j.state) : null;
  const res = resultRoute(j);
  const text = log ? logText(log) : '';
  const save = async () => {
    const [p] = await pickPath('save_text', 'Save the task log', `${taskName(j).replace(/[\\/:*?"<>|]/g, '').slice(0, 60) || 'task'}.log.txt`);
    if (p) await run('app_save_text', { path: p, text }, 'Log saved');
  };
  return (
    <section class="tdet" aria-label="Task details">
      <div class="tdet__head"><span class={w.cls}><b>{w.glyph}</b></span><span class="h-heading ell">{taskName(j)}{j.state === 'failed' ? ' — failed' : ''}</span><span class="sp"></span>
        <span class="df-mono df-muted">{hhmm(j.started_ts ?? j.created_ts)} · {mss(elapsed(j))}</span></div>
      {stages.length > 0 && <div class="tdet__stages">{stages.map((x, i) => (
        <><span class={x.running ? 'stage stage--run' : x.cls === 'err' ? 'stage stage--fail' : 'stage'}><b class={x.cls}>{x.glyph}</b>{x.name} <span class="df-mono df-muted">{x.time}</span></span>{i < stages.length - 1 && <span class="df-muted stage__arrow">→</span>}</>
      ))}</div>}
      {fail && <div class="tdet__fail"><span class="glyph err">×</span><div class="col g2"><b>{fail.text}</b>
        {fail.action && <span><button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => go(fail.action!.route as any)}>{fail.action.label}</button></span>}
        {j.error && <details><summary class="df-caption">The tool's own message</summary><pre class="df-mono small brk m0">{j.error}</pre></details>}</div></div>}
      {!fail && <div class="tdet__result"><span>{taskCaption(j)}</span>{res && <a class="acc nowrap" href="#" onClick={(e) => { e.preventDefault(); openResult(j); }}>{res.label}</a>}</div>}
      <div class="tdet__logbar"><span class="section-label">Tool log</span><span class="df-caption">{logNote(log, live)}</span><span class="sp"></span>
        <button class="df-btn df-btn--quiet btn-xs" type="button" disabled={!text} onClick={() => { copyText(text); toast('Log copied'); }}>Copy</button>
        <button class="df-btn df-btn--quiet btn-xs" type="button" disabled={!text} onClick={save}>Save log…</button>
        <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => openInLog(j.id)}>Open in log</button></div>
      <div class="tdet__log df-mono" role="log" aria-live={live ? 'polite' : 'off'}>
        {log?.dropped_runs ? <div class="df-muted">… {log.dropped_runs} earlier tool runs not kept …</div> : null}
        {(log?.runs ?? []).map((r) => (
          <>
            <div class="acc" title={r.command}>$ {r.command} ({runStatus(r)})</div>
            {r.lines.map((l, k) => <>{k === 40 && r.trimmed > 0 && <div class="df-muted">… {r.trimmed} lines trimmed …</div>}<div class={l.stream === 'err' ? 'tdet__err' : ''}>{l.text}</div></>)}
          </>
        ))}
        {log && !log.runs.length && <div class="df-muted">{live ? 'No tool has run yet.' : 'This task ran no external tools.'}</div>}
      </div>
    </section>
  );
}

function LogsPanel() {
  const s = useStore();
  const v = s.logView;
  const view = (p: Partial<typeof v>) => set((st) => ({ logView: { ...st.logView, ...p } }));
  const box = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const frozen = s.logPaused;
  const { shown, newLines } = frozen === null ? { shown: visible(s.logs, v), newLines: 0 } : paused(s.logs, v, frozen);
  const last = s.logs.length ? s.logs[s.logs.length - 1].seq : 0;
  const pause = () => set({ logPaused: last });
  const resume = () => set({ logPaused: null });
  useEffect(() => {
    if (frozen === null && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [shown.length, frozen]);
  const onScroll = () => {
    const b = box.current;
    if (!b) return;
    const atEnd = b.scrollHeight - b.scrollTop - b.clientHeight < 8;
    if (!atEnd && frozen === null) pause();
  };
  const onKey = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).tagName === 'INPUT') return;
    if (e.key === ' ') { e.preventDefault(); e.stopPropagation(); frozen === null ? pause() : resume(); }
    else if (e.key === 'End') { e.preventDefault(); resume(); }
    else if (e.key === 'f' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); e.stopPropagation(); search.current?.focus(); }
  };
  const L: [LogLevel, string][] = [['error', 'Error'], ['warn', 'Warning'], ['info', 'Info'], ['debug', 'Debug']];
  return (
    <div class="logs" onKeyDown={onKey}>
      <div class="logs__bar">
        <span class="seg seg--sm" role="radiogroup" aria-label="Level">
          {L.map(([k, l]) => <button type="button" role="radio" aria-checked={v.level === k} class={v.level === k ? 'on' : ''} onClick={() => view({ level: k })}>{l}</button>)}
        </span>
        <span class="row g4" role="group" aria-label="Areas">
          {AREA_CHIPS.map(([a]) => { const on = v.areas.includes(a); return <button type="button" aria-pressed={on} class={on ? 'areachip on' : 'areachip'} onClick={() => view({ areas: on ? v.areas.filter((x) => x !== a) : [...v.areas, a] })}>{a}</button>; })}
          {v.job !== null && <button type="button" class="areachip on" title="Show every task's lines" onClick={() => view({ job: null })}>task {v.job} ×</button>}
        </span>
        <input ref={search} class="input logs__search" type="search" placeholder="Search the log" aria-label="Search the log" value={v.search} onInput={(e) => view({ search: (e.target as HTMLInputElement).value })} />
        <span class="sp"></span>
        {frozen !== null
          ? <><span class="df-chip df-chip--warn">Paused · {newLines} new {newLines === 1 ? 'line' : 'lines'}</span><button class="df-btn btn-xs" type="button" onClick={resume}>Resume</button></>
          : <><span class="df-caption"><span class="ok">●</span> live</span><button class="df-btn df-btn--quiet btn-xs" type="button" onClick={pause}>Pause</button></>}
        <button class="df-btn df-btn--quiet btn-xs" type="button" disabled={!shown.length} onClick={() => { copyText(linesText(shown)); toast(`${shown.length} log lines copied`); }}>Copy</button>
        <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => run('app_open_folder', { what: 'logs' })}>Open log folder</button>
      </div>
      {!s.logs.length
        ? <div class="empty drawer-note"><span class="h-heading">No log lines yet.</span> Startup, tool runs, tasks, Claude requests, project saves and errors appear here. Level: {s.appSettings?.log_level ?? 'info'} (change it in Settings → About).</div>
        : <div class="logs__lines df-mono" ref={box} onScroll={onScroll} role="log" tabIndex={0} aria-label="App log">
          {!shown.length && <div class="df-muted logs__none">No lines match.</div>}
          {shown.map((l) => (
            <div class={l.level === 'error' ? 'logln logln--err' : 'logln'} title={l.message}>
              <span class="df-muted">{clockMs(l.ts_ms)}</span><span class={LEVEL_CLS[l.level]}>{LEVEL_WORD[l.level]}</span><span class="areachip">{areaChip(l.area)}</span><span class="logln__msg">{l.message}</span>
            </div>
          ))}
        </div>}
    </div>
  );
}

function HistoryPanel() {
  const s = useStore();
  const rows = historyRows(s.activity);
  const checkpoint = async () => {
    const l = await askText({ title: 'Add a checkpoint', body: 'A named point in History you can go back to.', ok: 'Add', text: { label: 'Name', required: true } });
    if (l) run('checkpoint', { label: `Checkpoint: ${l}` }, 'Checkpoint added');
  };
  const back = (id: number, text: string) => run('revert', { node: id }, `Back to: ${text}`);
  return (
    <div class="hist-drawer">
      <div class="hist-drawer__bar"><span class="df-caption">Every change, newest first · who made it · going back never deletes anything</span><span class="sp"></span>
        <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={checkpoint}>Checkpoint…</button></div>
      <div class="hist-drawer__rows" role="list" aria-label="History" tabIndex={0}>
        {!rows.length && <div class="empty drawer-note">No changes yet. Every change you, Claude or the app makes shows here, and each can be undone.</div>}
        {rows.map((r) => (
          <>
            <div class={r.current ? 'hrow hrow--current' : 'hrow'} role="listitem">
              <span class="df-mono df-muted">{r.time}</span>
              <span class="ell" title={r.items.map((x) => x.text).join(' · ')}>
                <span class={`who who--${r.who.toLowerCase()}`}>{r.who}</span>{r.checkpoint && <span class="df-chip">Checkpoint</span>} {r.current && <b>Now · </b>}{r.text}
              </span>
              {r.act === 'Undo the session'
                ? <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={async () => { if (await askConfirm({ title: `Undo Claude's session (${r.items.length} changes)?`, body: 'It is one change you can redo.', ok: 'Undo the session' })) run('revert', { batch: r.batch }, "Claude's session undone"); }}>Undo the session</button>
                : r.act ? <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => back(r.id, r.text)}>Go back here</button> : <span class="df-caption">now</span>}
            </div>
            {(r.branches ?? []).map((b) => (
              <div class="hist-branch df-caption">↳ You undid and changed course here — {b.changes} {b.changes === 1 ? 'change' : 'changes'} on the other branch, starting “{b.first}”. <a class="acc" href="#" onClick={(e) => { e.preventDefault(); run('revert', { node: b.tip }, `Switched to the other branch: ${b.tip_text}`); }}>Go to that branch</a></div>
            ))}
          </>
        ))}
        {(s.activity?.other_branch_nodes ?? 0) > 0 && <div class="df-caption hist-note">{s.activity!.other_branch_nodes} changes are on other branches (you undid and changed course). Going back never deletes them.</div>}
      </div>
    </div>
  );
}

const TITLES: Record<Drawer, string> = { tasks: 'Tasks', logs: 'Logs', history: 'History' };

/** The open drawer over the lower part of the screen. */
export function Drawers() {
  const s = useStore();
  const d = s.drawer;
  const box = useRef<HTMLElement>(null);
  const [winH, setWinH] = useState(typeof window === 'undefined' ? 1000 : window.innerHeight);
  useEffect(() => {
    const r = () => setWinH(window.innerHeight);
    window.addEventListener('resize', r);
    return () => window.removeEventListener('resize', r);
  }, []);
  // Focus moves in on open and back to the status bar entry on close.
  const opener = useRef<string | null>(null);
  useEffect(() => {
    if (d) {
      opener.current = d;
      const body = box.current?.querySelector('.drawer__body');
      const el = body?.querySelector<HTMLElement>('[role=listbox], [role=log], [role=list]') ?? body?.querySelector<HTMLElement>('button, input') ?? box.current;
      el?.focus();
    } else if (opener.current) {
      document.getElementById(`sb-${opener.current}`)?.focus();
      opener.current = null;
    }
  }, [d]);
  // A click outside the drawer and the status bar closes it.
  useEffect(() => {
    if (!d) return;
    const down = (e: PointerEvent) => {
      const t = e.target as HTMLElement | null;
      if (!t || box.current?.contains(t) || t.closest('.statusbar-app, .scrim, .popover')) return;
      openDrawer(null);
    };
    document.addEventListener('pointerdown', down, true);
    return () => document.removeEventListener('pointerdown', down, true);
  }, [d]);
  if (!d) return null;
  const h = clampDrawer(s.drawerH, winH);
  const grab = (e: PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const y0 = e.clientY;
    const move = (m: PointerEvent) => setDrawerHeight(h + (y0 - m.clientY), false);
    const up = (u: PointerEvent) => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      setDrawerHeight(h + (y0 - u.clientY));
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };
  const key = (e: KeyboardEvent) => {
    const k = e.key === 'ArrowUp' ? 24 : e.key === 'ArrowDown' ? -24 : 0;
    if (k) { e.preventDefault(); setDrawerHeight(h + k); }
  };
  const n = counts(s.jobs);
  const q = s.jobs.filter((j) => j.state === 'queued').length;
  const summary = d === 'tasks' ? `${n.running ? `${n.running} running` : 'nothing running'}${q ? ` · ${q} queued` : ''} · Esc`
    : d === 'logs' ? `${s.logs.length} lines kept · Esc` : 'Esc';
  return (
    <section class="drawer" ref={box} style={{ height: `${h}px` }} aria-label={`${TITLES[d]} drawer`} tabIndex={-1}
      onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); openDrawer(null); } }}>
      <div class="drawer__grip" role="separator" aria-orientation="horizontal" aria-label="Resize the drawer (drag, or arrow keys)" aria-valuenow={h} tabIndex={0}
        title="Drag to resize · double-click: the default height" onPointerDown={grab} onDblClick={() => set({ drawerH: null })} onKeyDown={key}><span></span></div>
      <div class="drawer__head">
        <span class="drawer__tabs" role="tablist">
          {(['tasks', 'logs', 'history'] as Drawer[]).map((x) => (
            <button type="button" role="tab" aria-selected={d === x} class={d === x ? 'drawer__tab on' : 'drawer__tab'} onClick={() => openDrawer(x, true)}>{TITLES[x]}</button>
          ))}
        </span>
        <span class="sp"></span>
        <span class="df-caption">{summary}</span>
        <button class="tbtn tbtn--xs" type="button" aria-label="Close the drawer (Esc)" onClick={() => openDrawer(null)}>×</button>
      </div>
      <div class="drawer__body" role="tabpanel">
        {d === 'tasks' && <TasksPanel />}
        {d === 'logs' && <LogsPanel />}
        {d === 'history' && <HistoryPanel />}
      </div>
    </section>
  );
}

/** A task's name in words. */
export function taskName(j: Job): string {
  const l = j.label.replace(/\s*\b\d+:\d+\b/g, '').trim();
  const k: Record<string, string> = { analyze: 'Analyzing', render: 'Rendering', qc: 'Checks', mux: 'Muxing', subsync: 'Subtitle sync', ads: 'Detecting ads and promos', speech: 'Speech timeline', tools_install: 'Getting tools' };
  return k[j.kind] ? `${k[j.kind]}${l && !l.toLowerCase().startsWith(j.kind) ? ' — ' + l : ''}` : l || j.kind;
}
