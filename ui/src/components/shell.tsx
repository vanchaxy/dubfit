// The app shell: the top
// bar with the six steps, Undo / Redo, Approvals, Claude, theme, ? and
// Settings; the status bar with the timeline's playhead or the screen's
// note, the background work and the drawer entries; the top bar's
// popovers (Claude, the approvals list), the Details panel and the
// approval dialogs.

import type { ComponentChildren } from 'preact';
import { copyText } from '../bridge';
import { useEffect, useRef, useState } from 'preact/hooks';
import { approve, closeSettings, deny as deny_, go, openApproval, openDrawer, openSettings, run, setTheme, toggleDetails, undo, redo } from '../actions';
import { clock } from '../shellwords';
import type { Approval, RenderFit } from '../model';
import { renderApproval, secs } from '../words';
import { renderDialog } from '../renderwords';
import { canMux, muxApproveArgs, muxDialog, muxNote } from '../muxwords';
import { SeasonSwitch } from '../screens/season';
import { EditorTimeStatus } from '../screens/check';
import { approvalRows, backgroundWork, logsEntry, settingsNote, sixSteps, statusLeft, stepOf, tasksEntry, type Drawer } from '../shellwords';
import { taskName } from './drawers';
import { syncNote } from '../syncwords';
import { episodeState, seasonLine, type EpisodeRow } from '../words4';
import { get, set, useStore, type ThemePref } from '../store';
import { pace, stepWords, timeWords } from '../jobtiming';

export function projectName(): string {
  const s = get();
  const base = s.roles?.groups.find((g) => g.base);
  if (base) return base.title.split(' · ')[0];
  const p = s.project ?? '';
  return p.split(/[\\/]/).pop()?.replace(/\.dubfit$/, '') ?? '';
}

/** Claude's status in a word: off, ready (server running), active. */
export function claudeStatus(): { word: string; on: boolean } {
  const s = get();
  const m = s.info?.mcp;
  if (!m || m.state === 'off') return { word: 'Claude off', on: false };
  if (m.state === 'failed') return { word: 'Claude unavailable', on: false };
  const last = s.activity?.claude.last_ts ?? 0;
  const busy = (s.activity?.claude.jobs.length ?? 0) > 0;
  if (busy || Date.now() / 1000 - last < 600) return { word: 'Claude connected', on: true };
  return { word: 'Claude ready', on: true };
}

const THEME_NEXT: Record<ThemePref, ThemePref> = { system: 'dark', dark: 'light', light: 'system' };
const THEME_GLYPH: Record<ThemePref, string> = { system: '◐', dark: '●', light: '○' };

/** The top bar: on every screen. */
export function TopBar() {
  const s = useStore();
  const undoL = s.activity?.undo;
  const redoL = s.activity?.redo;
  const pending = s.approvals.filter((a) => a.state === 'pending').length;
  const c = claudeStatus();
  const steps = sixSteps(s.project ? s.workflow : null, s.jobs);
  const cur = stepOf(s.route);
  const pop = (p: 'claude' | 'approvals') => set((st) => ({ popover: st.popover === p ? null : p, drawer: null }));
  return (
    <header class="topbar">
      <button class={s.route === 'home' ? 'topbar__app on' : 'topbar__app'} type="button" title="Home: projects and seasons" onClick={() => go('home')}>Dub Fitter</button>
      {(s.project || s.season) && <span class="df-faint">/</span>}
      {s.season ? <SeasonSwitch /> : s.project && <span class="topbar__project ell" title={s.project}>{projectName()}</span>}
      <nav class="topsteps" aria-label="Steps">
        {steps.map((st) => {
          const on = cur === st.n;
          return (
            <a class={`topstep topstep--${st.state}${on ? ' on' : ''}${s.project ? '' : ' off'}`} href="#" aria-current={on ? 'step' : undefined}
              aria-disabled={!s.project} title={`${st.n} ${st.name}: ${st.word} — ${st.sub} (Ctrl+${st.n})`}
              aria-label={`${st.n} ${st.name}: ${st.word}. ${st.sub}`}
              onClick={(e) => { e.preventDefault(); if (s.project) go(st.route); }}>
              <span class="topstep__name"><span class="topstep__g" aria-hidden="true">{st.glyph}</span> {st.n} {st.name}</span>
              <span class="topstep__sub">{st.state === 'in_progress' && st.progress != null ? `${Math.round(st.progress * 100)} % · ` : ''}{st.sub}</span>
            </a>
          );
        })}
      </nav>
      <span class="sp"></span>
      <button class="tb tb--undo" type="button" disabled={!undoL} title={undoL ? `Undo: ${undoL} (Ctrl+Z)` : 'Nothing to undo'} aria-label={undoL ? `Undo: ${undoL} (Ctrl+Z)` : 'Nothing to undo'} onClick={undo}>
        ↶ <span class="ell">{undoL ? `Undo: ${undoL}` : 'Undo'}</span>
      </button>
      <button class="tb tb--icon" type="button" disabled={!redoL} title={redoL ? `Redo: ${redoL} (Ctrl+Y)` : 'Nothing to redo'} aria-label={redoL ? `Redo: ${redoL} (Ctrl+Y)` : 'Nothing to redo'} onClick={redo}>↷</button>
      <button class={s.popover === 'approvals' ? 'tb on' : 'tb'} type="button" aria-expanded={s.popover === 'approvals'} aria-label={`Approvals: ${pending} waiting`} onClick={() => pop('approvals')}>
        Approvals <b class={pending ? 'tb__count tb__count--on' : 'tb__count'}>{pending}</b>
      </button>
      <button class={s.popover === 'claude' ? 'tb tb--plain on' : 'tb tb--plain'} type="button" aria-expanded={s.popover === 'claude'} title={c.on ? 'Claude is connected over MCP — open the Claude panel' : `${c.word} — open the Claude panel`} onClick={() => pop('claude')}>
        <span class={c.on ? 'ok' : 'df-faint'} aria-hidden="true">●</span> Claude<span class="sr-only">: {c.word}</span>
      </button>
      <button class="tb tb--icon" type="button" aria-label={`Theme: ${s.theme}`} title={`Theme: ${s.theme} (System / Dark / Light)`} onClick={() => setTheme(THEME_NEXT[s.theme])}>{THEME_GLYPH[s.theme]}</button>
      <button class="tb tb--icon" type="button" aria-label="Keyboard shortcuts and help (?)" title="Keyboard shortcuts and help (?)" onClick={() => set({ sheet: true })}>?</button>
      <button class={s.settings ? 'tb tb--strong on' : 'tb tb--strong'} type="button" aria-pressed={s.settings} title="Settings, over this screen (Esc closes)" onClick={() => (s.settings ? closeSettings() : openSettings())}>⚙ Settings</button>
      {s.popover === 'approvals' && <Popover label="Approvals"><ApprovalsList /></Popover>}
      {s.popover === 'claude' && <Popover label="Claude"><ClaudeBody /></Popover>}
    </header>
  );
}

/** A popover under the top bar's right end: above everything (the video
 * too), Esc or a click outside closes it. */
function Popover({ label, children }: { label: string; children: ComponentChildren }) {
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    box.current?.focus();
    const down = (e: PointerEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && !box.current?.contains(t) && !t.closest('.topbar .tb')) set({ popover: null });
    };
    document.addEventListener('pointerdown', down, true);
    return () => document.removeEventListener('pointerdown', down, true);
  }, []);
  return (
    <section class="popover" ref={box} role="dialog" aria-label={label} tabIndex={-1}
      onKeyDown={(e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); set({ popover: null }); } }}>
      {children}
    </section>
  );
}

/** The approvals list: pending first with Open, then the decided ones. */
function ApprovalsList() {
  const s = useStore();
  const rows = approvalRows(s.approvals);
  const open = (id: number) => openApproval(id);
  return (
    <>
      <div class="popover__head"><b>Approvals</b><span class="sp"></span><span class="df-caption">{rows.filter((r) => r.pending).length} waiting</span></div>
      <div class="popover__scroll">
        {!rows.length && <div class="aprow"><span class="df-caption">No requests. Renders and muxes wait here until you approve them.</span></div>}
        {rows.map((r) => (
          <div class="aprow">
            <span class={r.cls} aria-hidden="true">{r.glyph}</span>
            <span class="grow"><b>{r.what}</b><span class="df-caption aprow__sub">{r.sub}</span></span>
            {r.pending && <button class="df-btn btn-xs" type="button" onClick={() => open(r.id)}>Open</button>}
          </div>
        ))}
      </div>
      <div class="aprow df-faint">Claude can't approve its own requests unless you allow it in Settings → Claude.</div>
    </>
  );
}

function ClaudeBody() {
  const s = useStore();
  const cl = s.activity?.claude;
  const c = claudeStatus();
  const pending = s.approvals.filter((a) => a.state === 'pending');
  const sessions = cl?.sessions ?? [];
  const open = (a: Approval) => openApproval(a.id);
  return (
    <div class="claude-pop">
      <div class="claude-pop__sec">
        <div class="row"><span class={c.on ? 'dot' : 'dot dot--off'}></span><span class="h-heading">{c.word}</span>
          <span class="df-caption">{cl?.changes.length ? `${cl.changes.length} recent changes by Claude` : 'no changes by Claude yet'}</span></div>
        <p class="df-caption m0 clamp2" title={s.info?.mcp.state === 'failed' ? (s.info.mcp as any).error : ''}>
          {s.info?.mcp.state === 'failed'
            ? `The connection could not start. ${(s.info.mcp as any).error ?? ''} Change the port in Settings → Claude connection.`
            : s.info?.mcp.state === 'off' ? 'Not connected — turn the connection on in Settings → Claude connection.'
            : "Claude works on the same project, tasks and approvals as you. It can't approve its own renders or muxes."}
        </p>
        <div class="row wrap g6">
          <button class="df-btn btn-sm" type="button" onClick={() => copyText(s.info?.claude_command ?? '')}>Copy connection command</button>
          {sessions[0] && <button class="df-btn df-btn--danger btn-sm" type="button" title={sessions[0].texts.join(' · ')} onClick={() => { if (confirm(`Undo the ${sessions[0].changes} ${sessions[0].changes === 1 ? 'change' : 'changes'} of Claude's latest session? It is one change you can redo.`)) run('revert', { batch: sessions[0].batch }, "Claude's session undone"); }}>Undo Claude's latest session ({sessions[0].changes})</button>}
        </div>
        {sessions.length > 1 && <span class="df-caption">{sessions.length - 1} earlier {sessions.length === 2 ? 'session' : 'sessions'} — undo them from History.</span>}
      </div>
      <div class="claude-pop__sec">
        <div class="claude-pop__head"><span class="section-label">Recent activity</span></div>
        <div class="claude-pop__scroll">
          {(cl?.jobs ?? []).map((x) => (
            <div class="hist"><span class="df-mono df-muted">now</span><span><span class="df-chip df-chip--info">Claude</span> Running: {x.label} · {Math.round(x.progress * 100)}%</span><span></span></div>
          ))}
          {(cl?.changes ?? []).slice(0, 12).map((x) => (
            <div class="hist"><span class="df-mono df-muted">{clock(x.ts)}</span><span><span class="df-chip df-chip--info">Claude</span> {x.text}</span>
              {/marker|listen/i.test(x.text) ? <a class="acc" href="#" onClick={(e) => { e.preventDefault(); go('check'); }}>Show on timeline</a> : <span></span>}</div>
          ))}
          {!cl?.changes.length && !cl?.jobs.length && <div class="hist"><span></span><span class="df-caption">Nothing yet.</span><span></span></div>}
        </div>
      </div>
      <div class="claude-pop__sec">
        <div class="claude-pop__head"><span class="section-label">Waiting for approval</span>{pending.length ? <span class="df-badge">{pending.length}</span> : null}</div>
        <div class="claude-pop__scroll">
          {pending.map((a) => {
            const p = a.plain ?? {};
            const what = p.what === 'render_batch' ? `render ${(p.renders ?? []).length} tracks` : p.what === 'render' && p.render ? `render ${p.render.name}` : p.what === 'mux' ? 'mux the release file' : a.op.replace(/_/g, ' ');
            return (
              <div class="msg"><span class="glyph warn">!</span><div class="col g4 grow">
                <span>{a.actor === 'mcp' ? <><span class="df-chip df-chip--info">Claude</span> asks to</> : <><span class="df-chip">You</span> asked to</>} {what}.</span>
                <div class="row g4"><button class="df-btn btn-sm" type="button" onClick={() => open(a)}>Open request</button>
                  <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => deny_(a)}>Deny</button></div>
              </div></div>
            );
          })}
          {!pending.length && <div class="msg"><span class="df-caption">No requests. Renders and muxes wait here until you approve them.</span></div>}
        </div>
      </div>
    </div>
  );
}

/** The first running task's percent, for the bar under its status-bar item. */
function workPct(jobs: { state: string; progress: number }[]): number | null {
  const j = jobs.find((x) => x.state === 'running');
  return j ? Math.round(Math.max(0, Math.min(1, j.progress)) * 100) : null;
}

const DRAWER_WORD: Record<Drawer, string> = { tasks: 'Tasks', logs: 'Logs', history: 'History' };

/** The status bar: on every screen. */
export function StatusBar() {
  const s = useStore();
  const seasonNote = s.route === 'season' && s.season?.status ? `Season open · ${seasonLine((s.season.status.episodes ?? []).map((r: EpisodeRow) => episodeState(r, s.seasonJobs[r.id]).state))}` : null;
  const left = statusLeft(s.route, !!s.project, null, s.route === 'sync' && s.summary ? syncNote(s.summary.tracks.filter((t) => t.kind === 'audio')) : s.route === 'mux' ? muxNote(s.muxTab, s.preview) : seasonNote);
  const work = backgroundWork(s.jobs, taskName);
  // The running task's step, elapsed and time left, slow or stuck.
  const runJob = s.jobs.find((j) => j.state === 'running');
  const runTime = runJob ? timeWords(runJob, Date.now(), s.jobTimes[runJob.kind]) : '';
  const runPace = runJob ? pace(runJob, Date.now(), s.jobTimes[runJob.kind]) : null;
  const logs = logsEntry(s.logs, s.drawer === 'logs' ? Infinity : s.logSeen);
  const entry = (d: Drawer, label: ComponentChildren) => (
    <button id={`sb-${d}`} class={s.drawer === d ? 'sb sb--on' : 'sb'} type="button" aria-pressed={s.drawer === d} aria-label={`${DRAWER_WORD[d]} drawer`} onClick={() => openDrawer(d)}>{label} <span aria-hidden="true">{s.drawer === d ? '▾' : '▴'}</span></button>
  );
  return (
    <footer class="statusbar-app" aria-label="Status bar">
      {s.settings ? <span class="ell sb-note">{settingsNote(s.route)}</span> : s.route === 'check' && s.project ? <EditorTimeStatus /> : left.kind === 'note' && <span class="ell sb-note">{left.note}</span>}
      <span class="sp"></span>
      {work && <button class={`sb sb--work ell${runPace?.state === 'stuck' ? ' err' : runPace?.state === 'slow' ? ' warn' : ''}`} type="button" title={[runJob ? stepWords(runJob, s.jobTimes[runJob.kind]) : '', runPace?.words ?? '', 'Open the Tasks drawer'].filter(Boolean).join('\n')} onClick={() => openDrawer('tasks', true)}>{work}{runTime && ` · ${runTime}`}{runPace && runPace.state !== 'ok' && ` · ${runPace.state === 'stuck' ? 'stuck?' : 'slow'}`}
        {/* The running task's progress stays inside its own item. */}
        {workPct(s.jobs) != null && <span class="sb-work__bar" aria-hidden="true"><i style={{ width: `${workPct(s.jobs)}%` }}></i></span>}</button>}
      {entry('tasks', tasksEntry(s.jobs))}
      {entry('logs', <>Logs{logs.text && <> · <span class={logs.cls}>{logs.text}</span></>}</>)}
      {entry('history', 'History')}
      <button class={s.details ? 'sb sb--on' : 'sb'} type="button" aria-pressed={s.details} title="Internals for the selection" onClick={toggleDetails}>Details <span class="df-mono sb-key">Ctrl+D</span></button>
    </footer>
  );
}

export function DetailsPanel({ data }: { data: unknown }) {
  const s = useStore();
  if (!s.details) return null;
  return (
    <aside class="details" aria-label="Details panel">
      <div class="panel__head"><span class="h-heading">Details · selection</span><span class="df-caption">internals live only here</span><span class="sp"></span>
        <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => copyText(JSON.stringify(data, null, 2))}>Copy JSON</button>
        <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={toggleDetails}>Close</button></div>
      <div class="details__kv df-mono">
        <span class="df-muted">project</span><span class="brk">{s.project}</span>
        <span class="df-muted">MCP</span><span class="brk">{s.info?.mcp.state === 'running' ? (s.info.mcp as any).url : s.info?.mcp.state}</span>
      </div>
      <pre class="details__json df-mono">{JSON.stringify(data, null, 2)}</pre>
    </aside>
  );
}

function clockOf(ts?: number | null): string {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

/** The approval dialogs: the request
 * in words from its plain description, who asked and when; the exact
 * commands under Details. Focus starts on Deny so a stray Enter never
 * approves; Esc denies, Ctrl+Enter approves; Decide later keeps it
 * pending. Claude can never approve here. */
export function ApprovalDialog() {
  const s = useStore();
  const a = s.dialog[s.dialog.length - 1];
  const deny = useRef<HTMLButtonElement>(null);
  const [left, setLeft] = useState<string[]>([]);
  const [reason, setReason] = useState('');
  useEffect(() => {
    deny.current?.focus();
    setLeft([]);
    setReason(a?.plain?.what === 'mux' ? muxDialog(a.plain).reason : '');
  }, [a?.id]);
  if (!a) return null;
  const claude = a.actor === 'mcp';
  const p = a.plain ?? {};
  const mux = p.what === 'mux' ? muxDialog(p) : null;
  const close = () => set((st) => ({ dialog: st.dialog.filter((d) => d.id !== a.id) }));
  const blocked = !!mux && !canMux(mux, reason);
  const ok = async () => {
    if (blocked) return;
    close();
    if (mux) { approve(a, muxApproveArgs(mux, reason)); return; }
    const all = ((p.renders ?? []) as RenderFit[]).map((f) => f.track);
    if (p.what !== 'render_batch' || !left.length) { approve(a); return; }
    // Some dubs left out: the request is replaced by one for the rest,
    // approved at once by this same click.
    const keep = all.filter((t) => !left.includes(t));
    await deny_(a);
    if (!keep.length) return;
    const r = await run<any>('render_all', { tracks: keep });
    if (r?.status === 'pending_approval') await run('approve', { id: r.approval_id }, `Approved — rendering ${keep.length} ${keep.length === 1 ? 'dub' : 'dubs'}`);
  };
  const no = () => { close(); deny_(a); };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape') { e.preventDefault(); no(); }
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); ok(); }
  };
  const from = claude ? 'request from Claude' : p.what === 'mux' ? 'from 6 · Mux' : p.what === 'render' || p.what === 'render_batch' ? 'from 5 · Render + QC' : 'your request';
  let title = '', body: ComponentChildren = null, rows: [string, ComponentChildren][] = [], approveWord = 'Approve', wide = false;
  if (p.what === 'render_batch') {
    const fs = (p.renders ?? []) as RenderFit[];
    const d = renderDialog(fs, left);
    title = claude ? `Claude asks: ${d.title}` : d.title;
    approveWord = d.button;
    wide = fs.length > 6;
    const over = fs.some((f) => f.overwrites && !left.includes(f.track));
    body = (
      <>
        <div class="ap-rend" role="group" aria-label="Dubs to render">
          {d.rows.map((r) => {
            const on = !left.includes(r.track);
            return (
              <label class="ap-rend__row">
                <input type="checkbox" checked={on} aria-label={`Render ${r.name}`} onChange={() => setLeft(on ? [...left, r.track] : left.filter((t) => t !== r.track))} />
                <span class="ell">{r.name} <span class="df-muted">· {r.why}</span></span>
                <span class={`df-mono ${r.costly ? 'warn' : 'df-muted'}`}>{r.cost}</span>
              </label>
            );
          })}
        </div>
        <p class="m0">In all <b class={d.total ? 'warn' : 'ok'}>{d.totalWords}</b>; the rest copied. Into the project's work folder{over ? '; the last renders of these dubs are replaced' : ''}. Untick a dub to leave it out.</p>
      </>
    );
  } else if (p.what === 'render' && p.render) {
    const f = p.render as RenderFit;
    title = claude ? `Claude asks to render ${f.name}` : `Render ${f.name}?`;
    approveWord = 'Render';
    body = <p class="m0">{renderApproval(f)}</p>;
    const pl = f.plan;
    rows = [
      ['Dub', `${f.name}${f.format ? ` → ${f.format}` : ''}`],
      ['Re-encoded', <span class={pl?.reencoded_secs ? 'warn' : 'ok'}>{pl?.whole_track ? 'the whole track, once' : pl?.reencoded_secs ? `${secs(pl.reencoded_secs)} in ${(pl.pieces ?? []).length} ${(pl.pieces ?? []).length === 1 ? 'piece' : 'pieces'}` : 'nothing'}</span>],
      ['Encoder', <span class={f.encoder?.stand_in ? 'warn' : ''}>{f.encoder?.words ?? '—'}</span>],
      ['Output', <span class="df-mono small">{f.output_name ?? '—'}</span>],
      ['Overwrites', f.overwrites ? <span><span class="warn">!</span> Yes — the previous render{f.rendered?.ts ? ` from ${clockOf(f.rendered.ts)}` : ''}</span> : 'No — a new file'],
    ];
  } else if (mux) {
    title = claude ? 'Claude asks to mux the release file' : 'Mux the release file?';
    approveWord = 'Mux';
    body = (
      <>
        <div class="ap-file"><span class="df-mono brk">{p.file_name}</span>
          <span class="df-caption">{mux.folder ? `into ${mux.folder} · ` : ''}{mux.overwrites ? <span class="warn">! the file exists and is replaced</span> : 'a new file, nothing is overwritten'}</span></div>
        <div class="ap-rows">{mux.rows.map((r) => <><span class="df-muted">{r.label}</span><span class={r.cls}>{r.text}</span></>)}</div>
        {mux.needsReason && (
          <label class="col g4"><span class="err">A failing check blocks the mux unless you give a reason (it goes into the mux report)</span>
            <input class={`input ap-reason${reason.trim() ? '' : ' ap-reason--need'}`} placeholder="Why mux anyway?" aria-label="Reason" value={reason}
              onInput={(e) => setReason((e.target as HTMLInputElement).value)} /></label>
        )}
      </>
    );
  } else if (p.what === 'overwrite') {
    title = claude ? 'Claude asks to replace a file' : 'Replace the file?';
    body = <p class="m0"><span class="warn">!</span> <span class="df-mono">{p.file_name}</span> exists and is replaced.</p>;
  } else if (p.what === 'delete') {
    title = claude ? "Claude asks to delete the project's cache" : "Delete the project's cache?";
    body = <p class="m0">{p.text}</p>;
  } else {
    const what = a.kinds.includes('mux') ? 'mux the release file' : a.kinds.includes('render') ? 'render' : a.kinds.includes('delete') ? 'delete files' : a.op.replace(/_/g, ' ');
    title = claude ? `Claude asks to ${what}` : `Approve: ${what}?`;
    body = <p class="m0">Nothing runs until you approve. The exact plan is under Details.</p>;
  }
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="ap-title" onKeyDown={onKey}>
      <section class={mux ? 'df-dialog dialog-620' : wide ? 'df-dialog dialog-560' : 'df-dialog dialog-460'}>
        <div class="row">{claude ? <span class="df-chip df-chip--info">Claude</span> : <span class="df-chip">You</span>}
          <span class="df-caption">{from}{a.created_ts ? ` · ${clockOf(a.created_ts)}` : ''}</span></div>
        <h2 class="df-dialog__title" id="ap-title">{title}</h2>
        {body}
        {rows.length > 0 && <dl class="df-kv m0">{rows.map(([k, v]) => <><dt>{k}</dt><dd>{v}</dd></>)}</dl>}
        <details class="ap-details"><summary class="df-caption">Details — the exact commands{mux ? ' (mkvmerge, then mkvpropedit)' : ''}</summary><pre class="approval__plan df-mono">{a.summary}</pre></details>
        {claude && <p class="df-caption m0">Claude can't approve its own requests{s.info?.allow_claude_approve ? '' : ' — "Let Claude approve its own renders" is off in Settings → Claude'}.</p>}
        <div class="row end">
          <button class="df-btn df-btn--quiet" type="button" title="Closes this; the request waits in Approvals" onClick={close}>Decide later</button>
          <button class="df-btn" type="button" ref={deny} onClick={no}>{claude ? 'Deny — tell Claude' : 'Deny'} <span class="df-kbd">Esc</span></button>
          <button class="df-btn df-btn--primary" type="button" disabled={blocked} title={blocked ? 'A check failed: give a reason first' : ''} onClick={ok}>{approveWord} <span class="df-kbd">Ctrl+Enter</span>{blocked ? ' (needs a reason)' : ''}</button>
        </div>
        {mux && <div class="df-caption">After Mux: progress in the status bar and on Mux (no window), then "After the mux" with the file read back.</div>}
      </section>
    </div>
  );
}

export function Toast() {
  const s = useStore();
  const t = s.toast;
  if (!t) return null;
  if (t.approval != null) {
    // A request that arrived by itself: Open shows its dialog.
    return <div class="toast toast--ask" role="status"><span class="warn">! </span>{t.text}
      <button class="df-btn btn-sm" type="button" onClick={() => openApproval(t.approval!)}>Open</button></div>;
  }
  return <div class={t.error ? 'toast toast--err' : 'toast'} role="status">{t.error ? '× ' : '✓ '}{t.text}</div>;
}

