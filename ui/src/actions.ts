// Everything that changes state: calls into the core, then refreshes what
// the screens read.

import { cleanNaming } from './naming';
import { call, CallError, pickFiles, pickProject } from './bridge';
import type { Action, Activity, AppInfo, AppSettings, Approval, Job, LogLine, OutputPreview, PoolSource, RenderOverview, ReviewList, Summary, TrackRoles, Workflow } from './model';
import { merge } from './logs';
import { get, savePref, set, type Drawer, type Route, type ThemePref } from './store';
import { arrivalToast, clampDrawer, firstRoute, openDialogs, routeOf, toggleDrawer } from './shellwords';
import { trackLabel, type SeasonInfo, type ToolsStatus } from './words4';
import { shortDub } from './check/dubname';
import type { SettingsTab } from './settingswords';
import type { Glance } from './homewords';

export function toast(text: string, error = false, approval?: number) {
  set({ toast: { text, error, approval } });
  const t = text;
  setTimeout(() => {
    if (get().toast?.text === t) set({ toast: null });
  }, error ? 8000 : approval != null ? 6000 : 3500);
}

async function busy<T>(f: () => Promise<T>): Promise<T | undefined> {
  set((s) => ({ busy: s.busy + 1 }));
  try {
    return await f();
  } catch (e) {
    const m = e instanceof CallError ? e.message : String(e);
    if (!(e instanceof CallError && e.kind === 'no_project')) toast(m, true);
    return undefined;
  } finally {
    set((s) => ({ busy: s.busy - 1 }));
  }
}

let refreshing: Promise<void> | null = null;
let again = false;

/** Re-reads the project views (coalesced). */
/** Only the steps of the top bar (`workflow_status`), at once on a job or
 * history event: not queued behind a full refresh that may wait on slower
 * calls. */
export async function refreshWorkflow(): Promise<void> {
  if (!get().project) return;
  const workflow = await call<Workflow>('workflow_status').catch(() => null);
  if (workflow) set({ workflow });
}

export function refresh(): Promise<void> {
  if (refreshing) {
    again = true;
    return refreshing;
  }
  refreshing = (async () => {
    do {
      again = false;
      await refreshOnce();
    } while (again);
    refreshing = null;
  })();
  return refreshing;
}

async function refreshOnce() {
  const info = await call<AppInfo>('app_info').catch(() => null);
  const project = info?.project ?? null;
  if (info?.season) await loadSeasonInfo();
  else if (get().season) set({ season: null });
  if (!project) {
    const approvals = info?.season ? await call<{ result: Approval[] }>('approvals_list').then((r) => r.result).catch(() => [] as Approval[]) : [];
    // This process's tasks (a tools install runs without a project).
    const jobs = await call<{ result: Job[] }>('jobs_list').then((r) => r.result).catch(() => [] as Job[]);
    set((s) => ({ info, project: null, workflow: null, roles: null, pool: [], activity: null, loaded: true, approvals, jobs, dialog: openDialogs(s.dialog, approvals) }));
    if (get().route === 'season') await loadSeason();
    if (get().settings) await loadTools();
    return;
  }
  void call<{ kinds: Record<string, import('./jobtiming').KindTimes> }>('job_times').then((r) => set({ jobTimes: r.kinds ?? {} })).catch(() => null);
  const [workflow, roles, pool, activity, jobs, approvals] = await Promise.all([
    call<Workflow>('workflow_status').catch(() => null),
    call<TrackRoles>('track_roles').catch(() => null),
    call<{ sources: PoolSource[] }>('pool_list').then((p) => p.sources).catch(() => [] as PoolSource[]),
    call<Activity>('app_activity').catch(() => null),
    call<{ result: Job[] }>('jobs_list').then((r) => r.result).catch(() => [] as Job[]),
    call<{ result: Approval[] }>('approvals_list').then((r) => r.result).catch(() => [] as Approval[]),
  ]);
  set((s) => {
    const first = !s.loaded || s.project !== project;
    return {
      info, project, workflow, roles, pool, activity, jobs, approvals,
      // Only the dialogs the user opened; a request never opens by itself.
      dialog: openDialogs(s.dialog, approvals),
      loaded: true,
      route: first && (s.route === 'home' || stepRoute(s.route)) ? firstRoute(workflow) : s.route,
    };
  });
  await loadStep();
}

/** The open season's groups, episodes and templates (top bar switcher). */
export async function loadSeasonInfo() {
  const info = await call<{ season: SeasonInfo }>('season_info').then((r) => r.season).catch(() => null);
  if (!info) return set({ season: null });
  set((s) => ({ season: { status: s.season?.status ?? null, info, template: s.season?.template ?? null } }));
}

/** The dashboard: season_status (opens every episode project) and the
 * active template. */
export async function loadSeason() {
  if (!get().info?.season) return;
  const [status, info, template] = await Promise.all([
    call('season_status').catch(() => null),
    call<{ season: SeasonInfo }>('season_info').then((r) => r.season).catch(() => null),
    call('template_get', {}).catch(() => null),
  ]);
  if (!info) return set({ season: null });
  set({ season: { status, info, template: template?.template ?? template } });
}

/** Settings → Tools. */
export async function loadTools() {
  const tools = await call<ToolsStatus>('tools_status').catch(() => null);
  set({ tools });
}

/** Loads what the current step screen shows. */
export async function loadStep(route = get().route) {
  if (route === 'season') return loadSeason();
  if (route === 'home') return loadRecent();
  if (!get().project) return;
  if (route === 'sync') {
    // Review items too: the banner of a decision shared by several dubs.
    const [summary, review] = await Promise.all([
      call<Summary>('analysis_summary').catch(() => null),
      call<ReviewList>('review_items').catch(() => get().review),
    ]);
    set({ summary, review });
  } else if (route === 'check') {
    const [review, summary] = await Promise.all([
      call<ReviewList>('review_items').catch(() => null),
      call<Summary>('analysis_summary').catch(() => null),
    ]);
    set({ review, summary });
  } else if (route === 'render') {
    // Review items too: a check line links to its Check moment.
    const [renderOv, review] = await Promise.all([
      call<RenderOverview>('render_overview').catch(() => null),
      call<ReviewList>('review_items').catch(() => get().review),
    ]);
    set({ renderOv, review });
  } else if (route === 'mux') {
    await loadPreview();
  }
}

/** The final-output preview for the naming form's values. */
export async function loadPreview() {
  const naming = cleanNaming(get().naming);
  const [p, renderOv] = await Promise.all([
    call<OutputPreview>('output_preview', { naming }).then((x) => ({ x, e: null as string | null })).catch((e) => ({ x: null, e: String(e.message ?? e) })),
    call<RenderOverview>('render_overview').catch(() => null),
  ]);
  set({ preview: p.x, previewError: p.e, renderOv });
}

/** Runs a tool, refreshes, and reports errors as a toast. */
export async function run<T = any>(tool: string, args: Record<string, unknown> = {}, done?: string): Promise<T | undefined> {
  const r = await busy(() => call<T>(tool, args));
  if (r !== undefined && done) toast(done);
  await refresh();
  return r;
}

export async function addFiles(paths?: string[]) {
  const ps = paths ?? (await pickFiles('sources'));
  for (const p of ps) {
    await run('source_add', { path: p, auto_include: true });
  }
}

export async function chooseBase() {
  const ps = await pickFiles('base');
  if (ps[0]) {
    const before = get().pool.length;
    await run('source_add', { path: ps[0], auto_include: true });
    const base = get().pool.find((s) => s.base);
    if (before > 0 && base && base.path !== ps[0]) {
      const added = get().pool.find((s) => s.path === ps[0]);
      if (added) await run('base_set', { id: added.id });
    }
  }
}

export async function openProject(path?: string) {
  const p = path ?? (await pickProject(false));
  if (!p) return;
  const r = await busy(() => call('project_open', { path: p }));
  if (r !== undefined) rememberRecent(p);
  set({ loaded: false });
  await refresh();
}

/** Settings → Defaults, remembered for new projects. */
export function defaults(): Record<string, unknown> {
  try {
    return JSON.parse(localStorage.getItem('df.defaults') ?? '{}') ?? {};
  } catch {
    return {};
  }
}

export async function newProject() {
  const p = await pickProject(true);
  if (!p) return;
  const r = await busy(() => call('project_create', { path: p, settings: defaults() }));
  if (r !== undefined) rememberRecent(p);
  set({ loaded: false });
  await refresh();
}

export function recent(): string[] {
  try {
    return JSON.parse(localStorage.getItem('df.recent') ?? '[]');
  } catch {
    return [];
  }
}

function rememberRecent(p: string) {
  savePref('recent', [p, ...recent().filter((x) => x !== p)].slice(0, 8));
}

/** The seasons opened or made here (newest first). */
export function recentSeasons(): string[] {
  try {
    return JSON.parse(localStorage.getItem('df.seasons') ?? '[]');
  } catch {
    return [];
  }
}

export function rememberSeason(p: string) {
  savePref('seasons', [p, ...recentSeasons().filter((x) => x !== p)].slice(0, 8));
}

/** Forgets a project or season (Home's Remove on a file that is gone). */
export function forgetRecent(p: string) {
  savePref('recent', recent().filter((x) => x !== p));
  savePref('seasons', recentSeasons().filter((x) => x !== p));
  set((s) => ({ recentGlance: s.recentGlance?.filter((g) => g.path !== p) ?? null }));
}

/** Home's recent rows: what each is and where it stands. */
export async function loadRecent() {
  const paths = [...new Set([...recentSeasons(), ...recent()])];
  if (!paths.length) return set({ recentGlance: [] });
  const r = await call<{ recent: Glance[] }>('app_recent', { paths }).catch(() => null);
  set({ recentGlance: r?.recent ?? paths.map((p) => ({ path: p, kind: p.endsWith('.dubseason') ? 'season' : 'film', name: p.split(/[\\/]/).pop() ?? p, folder: '', open: 0, muxed: false, episodes: 0 })) });
}

/** Opens a route; old names and step numbers open their current step.
 * `settings` opens Settings over the current screen. */
export function go(to: Route | string | number) {
  const r = routeOf(to);
  if (r === 'settings') return openSettings();
  set({ route: r, popover: null, settings: false });
  loadStep(r);
}

/** Settings over the current screen: the screen below keeps its
 * state; `tab` opens that section. */
export function openSettings(tab?: SettingsTab) {
  set((s) => ({ settings: true, settingsTab: tab ?? s.settingsTab, popover: null, drawer: null, sheet: false }));
  loadAppSettings();
  loadTools();
}

export function closeSettings() {
  set({ settings: false });
}

/** Whether a route is one of the step screens (or Check's editor view). */
export function stepRoute(r: Route): boolean {
  return r !== 'home' && r !== 'season' && r !== 'settings' && r !== 'rulecheck';
}

export async function undo() {
  if (get().activity?.undo) await run('undo');
}
export async function redo() {
  if (get().activity?.redo) await run('redo');
}

/** A warning's or hint's action: a core tool, or a UI-local one. */
export async function runAction(a: Action) {
  if (a.tool === 'ui_add_files') return addFiles();
  if (a.tool === 'ui_focus') {
    set({ selected: String(a.args.track ?? ''), focusField: String(a.args.field ?? ''), inspectorOpen: true, route: 'roles' });
    return;
  }
  await run(a.tool, a.args);
}

export function setTheme(t: ThemePref) {
  savePref('theme', t);
  set({ theme: t });
  applyTheme();
}

const media = typeof window !== 'undefined' ? window.matchMedia('(prefers-color-scheme: light)') : null;
export function applyTheme() {
  const t = get().theme;
  const resolved = t === 'system' ? (media?.matches ? 'light' : 'dark') : t;
  document.documentElement.dataset.theme = resolved;
  document.documentElement.classList.toggle('reduced-motion', reducedMotion());
}

/** The reduced-motion option (Settings → Defaults), on top of the system
 * setting. */
export function reducedMotion(): boolean {
  try {
    return localStorage.getItem('df.reducedMotion') === 'true';
  } catch {
    return false;
  }
}

export function setReducedMotion(on: boolean) {
  savePref('reducedMotion', on);
  applyTheme();
}
media?.addEventListener('change', applyTheme);

export function toggleDetails() {
  const d = !get().details;
  savePref('details', d);
  set({ details: d });
}

/** Opens a drawer from the status bar, or closes it when it is the open
 * one; `null` closes whatever is open. */
export function openDrawer(d: Drawer | null, force = false) {
  set((s) => ({ drawer: d === null ? null : force ? d : toggleDrawer(s.drawer, d), popover: null }));
}

/** Resizes the drawers; `save` keeps the height for next time. */
export function setDrawerHeight(h: number, save = true) {
  const v = clampDrawer(h, typeof window === 'undefined' ? 1080 : window.innerHeight);
  if (save) savePref('drawerH', v);
  set({ drawerH: v });
}

/** The Logs drawer filtered to a task's lines ("Open in log"). */
export function openInLog(job: number) {
  set((s) => ({ logView: { ...s.logView, job, level: s.logView.level === 'error' ? 'info' : s.logView.level }, logPaused: null }));
  openDrawer('logs', true);
}

let logPolling = false;
/** Polls `log_recent` (every second while the Logs drawer is open, every 3 s
 * otherwise, for its error count). */
export function startLogPoll() {
  if (logPolling) return;
  logPolling = true;
  const tick = async () => {
    const s = get();
    const after = s.logs.length ? s.logs[s.logs.length - 1].seq : 0;
    const r = await call<{ lines: LogLine[] }>('log_recent', { after, lines: 2000, level: 'trace' }).catch(() => null);
    if (r?.lines.length) set((st) => ({ logs: merge(st.logs, r.lines) }));
    const open = get().drawer === 'logs';
    if (open) {
      const last = get().logs.length ? get().logs[get().logs.length - 1].seq : 0;
      if (last !== get().logSeen) set({ logSeen: last });
    }
    setTimeout(tick, open ? 1000 : 3000);
  };
  tick();
}

/** App settings (Settings → About, Ads). */
export async function loadAppSettings() {
  const appSettings = await call<AppSettings>('app_settings').catch(() => null);
  set({ appSettings });
}

export async function setAppSettings(p: Partial<AppSettings>) {
  const r = await call<AppSettings>('app_settings_set', p).catch((e) => { toast(e.message ?? String(e), true); return null; });
  if (r) set({ appSettings: r });
}

/** Forwards front-end errors and unhandled rejections to the app log. */
export function installErrorForwarding() {
  if (typeof window === 'undefined') return;
  const send = (message: string, where: string) => { call('app_log', { level: 'error', message, where }).catch(() => {}); };
  window.addEventListener('error', (e) => send(`${e.message}${e.error?.stack ? `\n${e.error.stack}` : ''}`, `${e.filename ?? ''}:${e.lineno ?? ''}`));
  window.addEventListener('unhandledrejection', (e) => {
    const r: any = e.reason;
    send(`unhandled rejection: ${r?.message ?? String(r)}${r?.stack ? `\n${r.stack}` : ''}`, '');
  });
}

export async function approve(a: Approval, args: Record<string, unknown> = {}) {
  await run('approve', { id: a.id, ...args }, 'Approved — the task starts');
}

/** Opens an approval's dialog (the user's click: from the list, a toast
 * or the request just made). */
export function openApproval(id: number) {
  const a = get().approvals.find((x) => x.id === id);
  if (a && a.state === 'pending') set((st) => ({ popover: null, toast: null, dialog: [...st.dialog.filter((d) => d.id !== a.id), a] }));
}

/** A gated request made by the user's own click (Render…, Mux…): its
 * dialog opens at once. */
export async function askApproval<T = any>(tool: string, args: Record<string, unknown> = {}): Promise<T | undefined> {
  set((s) => ({ asking: s.asking + 1 }));
  try {
    const r = await run<any>(tool, args);
    if (r?.status === 'pending_approval' && r.approval_id != null) openApproval(r.approval_id);
    return r;
  } finally {
    set((s) => ({ asking: s.asking - 1 }));
  }
}

/** A request that arrived by itself (Claude, a season run): the count in
 * the top bar and a toast with Open, never a dialog. */
export function approvalArrived(a: Approval) {
  const own = get().asking > 0 && a.actor !== 'mcp';
  const t = arrivalToast(a, own ? [a.id] : []);
  if (t) toast(t, false, a.id);
}
export async function deny(a: Approval) {
  await run('deny', { id: a.id }, a.actor === 'mcp' ? 'Denied — Claude is told' : 'Denied');
}

/** A track's name for headers: without the file it came from, unless that
 * is what tells it apart ("Ukrainian MVO (StudioA)"). */
export function trackHead(name: string): string {
  return trackLabel(name, get().roles?.groups.find((g) => g.base)?.file_name);
}

/** A dub's short name in Check: its studio
 * from Track roles, else the name in brackets ("StudioB"); `track` is the
 * track id or a lane's fit. A base or subtitle lane keeps its head. */
export function dubName(name: string, track?: string | null): string {
  const studio = track ? get().roles?.groups.flatMap((g) => g.rows).find((r) => r.track === track)?.studio : null;
  return shortDub(trackHead(name), studio);
}

/** A lane's name in Check's words: a dub's lanes by its short name, a base
 * or subtitle track by its head. */
export function laneName(l: { name: string; kind: string; fit?: string }): string {
  return l.fit && (l.kind === 'result' || l.kind === 'source' || l.kind === 'reencoded') ? dubName(l.name, l.fit) : trackHead(l.name);
}
