// Settings: one overlay over any screen with
// ten sections — Tools (state, used for or what it blocks,
// where, the one action that fixes it; the DEE folder; qaac's Apple DLLs:
// Get, Extract from an installer…, Add from a folder…), Defaults, Ad
// classifier, Ads corpus, Database IDs, Audio and video, Claude connection,
// This computer, Keyboard shortcuts and About. Esc closes it.

import { askConfirm } from '../ask';
import { useEffect, useState } from 'preact/hooks';
import { call, CallError, copyText, pickPath } from '../bridge';
import { ToleranceField } from '../components/tolerance';
import { DEFAULT_TOLERANCE_MS } from '../syncwords';
import { closeSettings, defaults, loadAppSettings, loadTools, reducedMotion, refresh, run, setAppSettings, setReducedMotion, toast } from '../actions';
import { size, studioRows } from '../logs';
import type { LogLevel } from '../model';
import { get, set, useStore } from '../store';
import { appleWords, badges, deeWords, SECTIONS, toolGlyph, usedFor, whereWords, type SettingsTab } from '../settingswords';
import { ACTION_WORD, appleGetLabel, downloadable, firstRunPlan, installNow, mb, packageRows, toolAction, toolSecondary, toolStatusWords, updatesReady, verifyWords, type PackageRow, type ToolUpdate } from '../words4';
import { LANGS } from '../roles';
import { ShortcutList } from '../components/shortcuts';
import { keyWords, MODE_CHOICES, privacyNotes, testWords, type ClassifierStatus, type ClassifierTest } from '../classifier';

async function safe<T>(f: () => Promise<T>): Promise<T | undefined> {
  try {
    return await f();
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
    return undefined;
  }
}

// ------------------------------------------------------------ tools

async function setOverride(r: PackageRow, path: string | null) {
  for (const t of r.tools) {
    const ok = await safe(() => call('tool_override_set', path ? { tool: t.tool, path } : { tool: t.tool }));
    if (ok === undefined) return;
  }
  toast(path ? `${r.name}: using your copy` : `${r.name}: back to the bundled copy`);
  await loadTools();
}

async function browse(r: PackageRow) {
  const folder = r.folder || r.package === 'dee';
  const [p] = await pickPath(folder ? 'folder' : 'file', r.package === 'dee' ? 'Your DEE 6.7 folder' : `Where is ${r.name}?`);
  if (p) await setOverride(r, p);
}

/** Starts the confirmed installs as one task (Tasks drawer); the rows show
 * its progress. */
async function startInstall(packages: string[], extra: Record<string, unknown> = {}) {
  const r = await safe(() => call<{ job_id: number }>('app_tools_install', { packages, ...extra }));
  if (r === undefined) return false;
  toast(`Getting ${packages.length === 1 ? packages[0] : `${packages.length} tools`} — progress in the list and in Tasks`);
  await refresh();
  return true;
}

async function installFromFile(r: PackageRow) {
  const [p] = await pickPath('file', `The ${r.name} archive you downloaded`);
  if (p) await startInstall([r.package], { from_file: p });
}

async function addAppleDlls() {
  const def = await call<{ folder?: string | null }>('app_tools_apple_folder').catch(() => ({ folder: null }));
  const from = def.folder && await askConfirm({ title: "Copy Apple's audio DLLs?", body: `From ${def.folder}.\n\nOr choose another folder (e.g. the QTfiles64 folder made by qaac's makeportable).`, ok: 'Copy from there', cancel: 'Choose another folder…' })
    ? def.folder
    : (await pickPath('folder', "Folder with Apple's CoreAudio DLLs"))[0];
  if (!from) return;
  const r = await safe(() => call<{ copied: string[] }>('app_tools_apple_dlls', { from }));
  if (r) { toast(`qaac: ${r.copied.length} Apple DLLs added`); await loadTools(); }
}

/** Extract from an installer…: an iTunes installer the user has. */
async function extractAppleDlls() {
  const [exe] = await pickPath('installer', "Apple's iTunes installer (iTunes64Setup.exe)");
  if (!exe) return;
  set((s) => ({ busy: s.busy + 1 }));
  const r = await safe(() => call<{ copied: string[]; itunes_version?: string | null }>('app_tools_apple_dlls', { installer: exe }));
  set((s) => ({ busy: s.busy - 1 }));
  if (r) { toast(`qaac: ${r.copied.length} Apple DLLs taken out of the installer${r.itunes_version ? ` (iTunes ${r.itunes_version})` : ''}`); await loadTools(); }
}

function openUrl(url?: string | null) {
  if (url) safe(() => call('app_open_url', { url }));
}

function Link({ url, children }: { url?: string | null; children: any }) {
  if (!url) return <span class="df-muted">{children}</span>;
  return <a class="acc" href="#" title={url} onClick={(e) => { e.preventDefault(); openUrl(url); }}>{children}</a>;
}

/** One approval for a list of packages: version, source, size, licence,
 * how each is checked; the manual steps (first run). */
function DownloadDialog({ rows, close, first }: { rows: PackageRow[]; close: () => void; first?: boolean }) {
  const s = useStore();
  const plan = firstRunPlan(packageRows(s.tools ?? { tools_dir: '', tools: [], packages: [], blocking: [] }));
  const [pick, setPick] = useState<string[]>(rows.filter((r) => r.package !== 'whisper' || rows.length === 1).map((r) => r.package));
  const [busy, setBusy] = useState(false);
  const [never, setNever] = useState(false);
  // Apple's DLLs for qaac (first run): after the packages, in the same job.
  const apple = first ? plan.apple : null;
  const [appleOn, setAppleOn] = useState(true);
  const qaacOff = rows.some((r) => r.package === 'qaac') && !pick.includes('qaac');
  const withApple = !!apple && appleOn && !qaacOff;
  const bytes = rows.filter((r) => pick.includes(r.package)).reduce((a, r) => a + (r.pkg?.size ?? 0), 0);
  const count = pick.length + (withApple ? 1 : 0);
  const later = () => { if (first && never) dismissFirstRun(); close(); };
  const start = async () => {
    setBusy(true);
    const ok = pick.length
      ? await startInstall(pick, withApple ? { then_apple_dlls: true } : {})
      : await startInstall(['qaac'], { apple_dlls: true });
    if (ok) close();
    setBusy(false);
  };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="dl-title" onKeyDown={(e) => e.key === 'Escape' && !busy && later()}>
      <section class="df-dialog dialog-680">
        <h2 class="df-dialog__title" id="dl-title">{first ? 'Get all missing tools?' : `Download ${pick.length} ${pick.length === 1 ? 'tool' : 'tools'}?`}</h2>
        <p class="m0">{first ? 'Dub Fitter needs these to analyze, render and mux. ' : ''}Each comes from its official release and is checked before it's unpacked; the old copy stays until the new one has started.</p>
        <div class="dlg-scroll">
        <div class="panel">
          {rows.map((r) => {
            const p = r.pkg!;
            const on = pick.includes(r.package);
            return (
              <div class="msg"><input type="checkbox" checked={on} disabled={busy} aria-label={`Download ${r.name}`} onChange={() => setPick(on ? pick.filter((x) => x !== r.package) : [...pick, r.package])} />
                <div class="col grow g2"><b>{r.name} · {p.version}{r.required ? '' : <span class="df-caption"> · optional</span>}</b>
                  <span class="df-mono brk small">{p.url}</span>
                  <span class="df-caption">{mb(p.size)} · licence {p.license} · checked by {verifyWords(p)}</span>
                  {p.verification === 'sha256' && <span class="df-caption df-mono brk">SHA-256 {p.sha256}</span>}
                  {r.package === 'whisper' && <span class="df-caption warn">Large download; speech models are separate.</span>}
                </div></div>
            );
          })}
          {apple && (
            <div class="msg"><input type="checkbox" checked={withApple} disabled={busy || qaacOff} aria-label="Get Apple's audio DLLs for qaac" onChange={() => setAppleOn(!appleOn)} />
              <div class="col grow g2"><b>Apple audio DLLs for qaac · iTunes installer<span class="df-caption"> · optional</span></b>
                <span class="df-mono brk small">{apple.url}</span>
                <span class="df-caption">about 200 MB · Apple's software licence · from {apple.host} only · after qaac; only its audio DLLs are kept, nothing is installed or run · checked by its length, the installer's structure and each DLL's size (Apple's link has no fixed version, so no checksum is pinned)</span>
                {qaacOff && <span class="df-caption warn">Tick qaac to get its DLLs.</span>}
              </div></div>
          )}
        </div>
        {first && plan.manual.length > 0 && <>
          <span class="section-label">Manual steps — can't be downloaded for you</span>
          <div class="panel">
            {plan.manual.map((m, i) => <div class="msg"><span class="glyph warn">{i + 1}</span><div class="col g2"><b>{m.title}</b><span class="df-caption">{m.text} {m.link && <Link url={m.link}>where to get it ↗</Link>}</span></div></div>)}
          </div>
        </>}
        </div>
        <p class="df-caption m0">Total {mb(bytes)}{withApple ? " + about 200 MB from Apple (only the DLLs are kept)" : ''} into the app's tools folder. Your own tool locations are never replaced. Claude can't start downloads.</p>
        <div class="row end">
          {first && <label class="row df-caption"><input type="checkbox" checked={never} onChange={(e) => setNever((e.target as HTMLInputElement).checked)} /> Don't ask at start</label>}
          <span class="sp"></span>
          <button class="df-btn" type="button" disabled={busy} onClick={later}>{first ? 'Later' : 'Cancel'}</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!count || busy} onClick={start}>Download and install {count} {withApple ? (count === 1 ? 'item' : 'items') : count === 1 ? 'tool' : 'tools'}</button>
        </div>
      </section>
    </div>
  );
}

/** Get Apple DLLs: one approval for Apple's installer (its link, about
 * 200 MB, how it is checked), then a task that keeps only the DLLs. */
function AppleDialog({ row, close }: { row: PackageRow; close: () => void }) {
  const a = row.pkg!.apple_dlls!;
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    if (await startInstall(['qaac'], { apple_dlls: true })) close();
    setBusy(false);
  };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="ap-title" onKeyDown={(e) => e.key === 'Escape' && !busy && close()}>
      <section class="df-dialog dialog-680">
        <h2 class="df-dialog__title" id="ap-title">Get Apple's audio DLLs for qaac?</h2>
        <p class="m0">qaac encodes AAC with Apple's CoreAudio, which comes only inside Apple's iTunes installer. The app downloads that installer from Apple, takes out just the audio DLLs into qaac's QTfiles64 folder and deletes the rest. iTunes is not installed and nothing from the installer is run.</p>
        <div class="panel">
          <div class="msg"><span class="glyph acc">↓</span><div class="col grow g2"><b>iTunes for Windows (64-bit) installer — Apple's current version</b>
            <span class="df-mono brk small">{a.url}</span>
            <span class="df-caption">about 200 MB · Apple's software licence · from {a.host} only (every redirect checked) · checked by its complete length, the installer's structure and each DLL's size</span>
            {a.installed && <span class="df-caption">Last time: iTunes {a.installed.itunes_version ?? '?'}, {mb(a.installed.size)}</span>}
          </div></div>
        </div>
        <p class="df-caption m0">Apple's link always gives its newest installer, so no checksum can be pinned. If a download fails, nothing changes; Add Apple DLLs from a folder… still works with an installed iTunes.</p>
        <div class="row end">
          <span class="sp"></span>
          <button class="df-btn" type="button" disabled={busy} onClick={close}>Cancel</button>
          <button class="df-btn df-btn--primary" type="button" disabled={busy} onClick={go}>{appleGetLabel(a)}</button>
        </div>
      </section>
    </div>
  );
}

/** Check for updates → Review updates: what's new per package; installs
 * only what's ticked, after this approval. */
function UpdatesDialog({ rows, close }: { rows: PackageRow[]; close: () => void }) {
  const [pick, setPick] = useState<string[]>(rows.map((r) => r.package));
  const go = async () => { if (await startInstall(pick, { update: true })) close(); };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="up-title" onKeyDown={(e) => e.key === 'Escape' && close()}>
      <section class="df-dialog dialog-680">
        <h2 class="df-dialog__title" id="up-title">{rows.length} {rows.length === 1 ? 'update' : 'updates'} available</h2>
        <div class="panel">
          {rows.map((r) => {
            const u = r.pkg!.update!;
            const on = pick.includes(r.package);
            return (
              <div class="msg"><input type="checkbox" checked={on} aria-label={`Update ${r.name}`} onChange={() => setPick(on ? pick.filter((x) => x !== r.package) : [...pick, r.package])} />
                <div class="col grow g2"><b>{r.name} {u.current} → {u.latest}</b>
                  <span class="df-caption">{u.published?.slice(0, 10)} · {mb(u.size)} · SHA-256 published by GitHub · licence {r.pkg!.license}</span>
                  {u.notes && <span class="df-caption pre-wrap">{u.notes}</span>}
                  <span class="df-mono brk small">{u.url}</span>
                </div></div>
            );
          })}
        </div>
        <p class="df-caption m0">A newer version may behave differently from the one this Dub Fitter was tested with.</p>
        <div class="row end">
          <button class="df-btn" type="button" onClick={close}>Not now</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!pick.length} onClick={go}>Install {pick.length} {pick.length === 1 ? 'update' : 'updates'}</button>
        </div>
      </section>
    </div>
  );
}

const FIRST_RUN_KEY = 'df.tools.firstRun';
function dismissFirstRun() {
  try { localStorage.setItem(FIRST_RUN_KEY, 'never'); } catch { /* storage unavailable */ }
}
let firstRunAsked = false;
/** The smoke test turned it off while the status loaded. */
const firstRunAsked2 = () => !!(window as any).__dfSmokeRunning;

/** At start, once per app run: required tools missing → "Get all missing
 * tools?". */
export function FirstRunTools() {
  const s = useStore();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    smokeHooks.closeFirstRun = () => { firstRunAsked = true; setOpen(false); };
    if (firstRunAsked) return;
    firstRunAsked = true;
    try { if (localStorage.getItem(FIRST_RUN_KEY) === 'never') return; } catch { /* storage unavailable */ }
    (async () => {
      if (!get().tools) await loadTools();
      const t = get().tools;
      if (t && t.blocking.length && !firstRunAsked2() && firstRunPlan(packageRows(t)).downloads.length) setOpen(true);
    })();
  }, []);
  if (!open || !s.tools) return null;
  const plan = firstRunPlan(packageRows(s.tools));
  return <DownloadDialog first rows={plan.downloads.map((d) => d.row)} close={() => setOpen(false)} />;
}

/** The smoke test opens the download confirmation for its screenshot. */
export const smokeHooks: { openDownload: (() => void) | null; closeFirstRun: (() => void) | null } = { openDownload: null, closeFirstRun: null };

function ToolsPage() {
  const s = useStore();
  const [dl, setDl] = useState<PackageRow[] | null>(null);
  const [ups, setUps] = useState<PackageRow[] | null>(null);
  const [apple, setApple] = useState<PackageRow | null>(null);
  const [checking, setChecking] = useState(false);
  const [fromFile, setFromFile] = useState(false);
  const st = s.tools;
  useEffect(() => {
    smokeHooks.openDownload = () => {
      const t = get().tools;
      if (!t) return;
      const rows = packageRows(t);
      const can = downloadable(rows);
      setDl(can.length ? can : rows.filter((r) => r.pkg?.installable).slice(0, 2));
    };
    return () => { smokeHooks.openDownload = null; };
  }, []);
  // While an install runs, the rows follow its job; when it ends, re-check.
  const running = s.jobs.some((j) => j.kind === 'tools_install' && (j.state === 'running' || j.state === 'queued'));
  useEffect(() => {
    if (!running) return;
    const t = setInterval(async () => {
      const jobs = await call<{ result: any[] }>('jobs_list').then((r) => r.result).catch(() => null);
      if (!jobs) return;
      set({ jobs });
      if (!jobs.some((j) => j.kind === 'tools_install' && (j.state === 'running' || j.state === 'queued'))) loadTools();
    }, 700);
    return () => clearInterval(t);
  }, [running]);
  if (!st) return <div class="skel">Checking the tools…</div>;
  const rows = packageRows(st);
  const attention = rows.filter((r) => r.status !== 'ok' && (r.required || r.status !== 'missing')).length;
  const blocking = rows.filter((r) => r.required && (r.status === 'missing' || r.status === 'broken'));
  const can = downloadable(rows);
  const ready = updatesReady(rows);
  const noProject = !s.project;
  const checkUpdates = async () => {
    setChecking(true);
    const r = await safe(() => call<{ updates: ToolUpdate[] }>('app_tools_updates'));
    setChecking(false);
    if (!r) return;
    await loadTools();
    const n = r.updates.filter((u) => u.newer && u.installable).length;
    toast(n ? `${n} ${n === 1 ? 'update' : 'updates'} available` : 'Every checked tool is up to date');
  };
  const row = (r: PackageRow) => {
    const now = installNow(s.jobs, r.package);
    const w = toolStatusWords(r, now);
    const act = toolAction(r, now);
    const g = toolGlyph(r);
    const use = usedFor(r);
    const bad = r.required && (r.status === 'missing' || r.status === 'broken');
    const p = r.pkg;
    const u = p?.update;
    const onAct = () => {
      switch (act) {
        case 'cancel': return now && run('job_cancel', { id: now.job }, 'Download cancelled');
        case 'get': case 'retry': case 'redownload': return setDl([r]);
        case 'update': return setUps([r]);
        case 'apple-get': return setApple(r);
        case 'apple': return addAppleDlls();
        case 'from-file': return installFromFile(r);
        case 'dee': return browse(r);
      }
    };
    const label = act === 'update' && u ? `Update to ${u.latest}` : act === 'get' && r.status === 'outdated' ? `Get ${p?.version}` : act === 'apple-get' ? 'Get Apple DLLs' : act === 'dee' ? 'Point to folder…' : act ? ACTION_WORD[act] : '';
    const second = toolSecondary(r, act);
    const state = w.text.replace(/^[✓!×○■↓]\s*/, '');
    return (
      <div class={`toolrow${bad || w.cls === 'err' ? ' toolrow--err' : r.status === 'outdated' || r.status === 'partial' ? ' toolrow--warn' : ''}`} role="row">
        <span class={g.cls} aria-hidden="true">{g.g}</span>
        <span class="col g0"><b>{r.name}</b><span class="df-caption">{p?.license ? p.license.split(/[;(]/)[0].trim() : ''}{p?.license ? ' · ' : ''}<Link url={p?.download_page && r.package === 'dee' ? p.download_page : p?.homepage}>{r.package === 'dee' ? 'where to get it ↗' : p?.github ? 'GitHub ↗' : 'homepage ↗'}</Link></span></span>
        <span class={`col g2 ${w.cls}`}><span>{state}{r.version && r.status !== 'missing' && !now ? <span class="df-muted"> · {r.version}</span> : null}{u?.newer && <span class="df-caption"> → {u.latest}</span>}</span>
          {w.bar !== undefined && <div class="df-bar"><i style={{ width: `${w.bar}%` }}></i></div>}{w.sub && <span class="df-caption">{w.sub}</span>}</span>
        <span class="col g2"><span class={use.blocks ? 'warn' : 'df-muted'}>{use.text}</span>
          {r.caveats.map((c) => <span class={c.warn ? 'df-caption warn' : 'df-caption'}>{c.warn ? '! ' : ''}{c.text}</span>)}
          {(act === 'dee' || act === 'from-file' || act === 'apple' || act === 'apple-get') && p?.instructions && <span class="df-caption">{p.instructions}</span>}</span>
        <span class="df-mono small ell toolrow__where" title={r.override ?? r.path ?? ''}>{whereWords(r, st.tools_dir)}</span>
        <span class="row g4 wrap toolrow__acts">
          {act && <button class={act === 'cancel' ? 'df-btn df-btn--quiet btn-xs' : 'df-btn btn-xs'} type="button" disabled={act === 'dee' && noProject} title={act === 'dee' && noProject ? 'Open a project first: tool locations are saved in the project' : undefined} onClick={onAct}>{label}</button>}
          {second.map((x) => <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => (x === 'apple' ? addAppleDlls() : installFromFile(r))}>{ACTION_WORD[x]}</button>)}
          {act !== 'dee' && act !== 'cancel' && <button class="df-btn df-btn--quiet btn-xs" type="button" disabled={noProject} title={noProject ? 'Open a project first: tool locations are saved in the project' : r.folder ? 'Use your own copy: choose its folder' : 'Use your own copy: choose the program'} onClick={() => browse(r)}>Browse…</button>}
          {r.override && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => setOverride(r, null)}>Reset</button>}
          {r.origin === 'bundled' && <button class="df-btn df-btn--quiet btn-xs" type="button" title="Open its folder" onClick={() => safe(() => call('app_open_folder', { what: 'tools', package: r.package }))}>Folder</button>}
        </span>
      </div>
    );
  };
  const sorted = [...rows.filter((r) => r.required), ...rows.filter((r) => !r.required)];
  const dee = rows.find((r) => r.package === 'dee');
  const qaac = rows.find((r) => r.package === 'qaac');
  const dw = deeWords(dee);
  const aw = appleWords(qaac);
  const fileable = rows.filter((r) => r.pkg && r.package !== 'dee');
  return (
    <>
      <div class="set-head">
        <div class="col g2 grow">
          <div class="row wrap g8">
            <h1 class="h-title-lg m0">Tools</h1>
            {blocking.length === 0 ? <span class="df-chip df-chip--ok"><span class="df-glyph">✓</span>All required tools work</span>
              : <span class="df-chip df-chip--err"><span class="df-glyph">×</span>{blocking.length} required {blocking.length === 1 ? 'tool is' : 'tools are'} missing</span>}
            {attention > 0 && <span class="df-chip df-chip--warn"><span class="df-glyph">!</span>{attention} need attention</span>}
            {ready.length > 0 && <span class="df-chip chip-acc">{ready.length} {ready.length === 1 ? 'update' : 'updates'}</span>}
          </div>
          <span class="df-muted">The app finds each tool only here: your override, else its folder in tools\. Never PATH. Nothing downloads until you approve it.</span>
        </div>
        <button class="df-btn df-btn--primary" type="button" disabled={!can.length || running} onClick={() => setDl(can)}>Get all missing tools{can.length ? ` (${can.length})` : ''}…</button>
        <button class="df-btn" type="button" disabled={checking} onClick={checkUpdates}>{checking ? 'Checking…' : 'Check for updates'}</button>
        <span class="pop-anchor">
          <button class="df-btn" type="button" aria-expanded={fromFile} onClick={() => setFromFile(!fromFile)}>Install from a file…</button>
          {fromFile && (
            <div class="menu set-menu" role="menu" aria-label="Install from a file: which tool" onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); setFromFile(false); } }}>
              {fileable.map((r) => <button class="menu__item" role="menuitem" type="button" onClick={() => { setFromFile(false); installFromFile(r); }}>{r.name}</button>)}
            </div>
          )}
        </span>
        <button class="df-btn df-btn--quiet" type="button" onClick={async () => { set({ tools: null }); await loadTools(); }}>Check all again</button>
      </div>
      {ready.length > 0 && <div class="msg msg-acc"><span class="glyph acc">↑</span><span class="grow"><b>{ready.length} {ready.length === 1 ? 'update' : 'updates'} available:</b> {ready.map((r) => `${r.name} ${r.pkg!.update!.current} → ${r.pkg!.update!.latest}`).join(' · ')}. Installs only after you approve.</span><button class="df-btn btn-sm" type="button" onClick={() => setUps(ready)}>Review updates…</button></div>}
      {noProject && <div class="msg"><span class="glyph acc">i</span><span>Your own tool locations (Browse…, the DEE folder) are saved in the project: open a project to change them. Get and Update work without one.</span></div>}
      <div class="panel ttable" role="table" aria-label="Tool health">
        <div class="toolrow toolrow--head df-caption" role="row"><span></span><span>Tool</span><span>State</span><span>Used for</span><span>Where</span><span></span></div>
        {sorted.map(row)}
      </div>
      <div class="set-cards">
        <section class="df-card" aria-label="Dolby encoder">
          <b>Dolby encoder (DEE 6.7)</b>
          <span class="df-muted">Not downloadable by the app: you point it at your licensed DEE folder; deew and dee_shim come with the app.</span>
          <span class="row g6"><input class="input input--mono grow" readOnly aria-label="DEE folder" value={dee?.override ?? dee?.path ?? ''} placeholder="your DEE folder" />
            <button class="df-btn btn-sm" type="button" disabled={!dee || noProject} title={noProject ? 'Open a project first: tool locations are saved in the project' : 'Choose your DEE 6.7 folder'} onClick={() => dee && browse(dee)}>Browse…</button>
            <button class="df-btn btn-sm" type="button" onClick={async () => { await loadTools(); const d = packageRows(get().tools ?? st).find((r) => r.package === 'dee'); toast(`DEE: ${deeWords(d).text.replace(/^[✓!]\s*/, '')}`, d?.status !== 'ok'); }}>Test</button></span>
          <span class={dw.cls}>{dw.text}</span>
        </section>
        <section class="df-card" aria-label="Apple DLLs for qaac">
          <b>qaac needs Apple's CoreAudio DLLs</b>
          <span class="df-muted">Extracted from the iTunes installer — Apple's download, or one you already have; the app doesn't redistribute them and runs nothing from the installer.</span>
          <span class="row g6 wrap">
            {qaac?.pkg?.apple_dlls && <button class="df-btn btn-sm" type="button" disabled={!qaac || qaac.status === 'missing' || running} onClick={() => qaac && setApple(qaac)}>Get Apple DLLs…</button>}
            <button class="df-btn btn-sm" type="button" disabled={!qaac || qaac.status === 'missing'} onClick={extractAppleDlls}>Extract from an installer…</button>
            <button class="df-btn df-btn--quiet btn-sm" type="button" disabled={!qaac || qaac.status === 'missing'} onClick={addAppleDlls}>Add Apple DLLs from a folder…</button>
            <span class={aw.cls}>{aw.text}</span></span>
        </section>
      </div>
      <span class="df-caption">Tools live in <span class="df-mono">{st.tools_dir}</span>. A location can be a program or a folder; if it goes missing, the tool shows as missing with the reason — the app doesn't fall back silently.</span>
      {dl && <DownloadDialog rows={dl} close={() => setDl(null)} />}
      {ups && <UpdatesDialog rows={ups} close={() => setUps(null)} />}
      {apple && <AppleDialog row={apple} close={() => setApple(null)} />}
    </>
  );
}

// ------------------------------------------------------------ Claude

function ClaudePage() {
  const s = useStore();
  const i = s.info;
  const [port, setPort] = useState(String(i?.mcp_port ?? ''));
  const [show, setShow] = useState(false);
  const on = i?.mcp_enabled !== false && i?.mcp.state !== 'off';
  const apply = async (o: Record<string, unknown>) => {
    const r = await safe(() => call('app_mcp_set', o));
    if (r) set({ info: r as any });
  };
  const [portErr, setPortErr] = useState<string | null>(null);
  const state = i?.mcp.state === 'running' ? `Running on port ${i.mcp_port} — Claude can connect` : i?.mcp.state === 'failed' ? `Not running: ${(i.mcp as any).error}` : 'Off';
  const note = i?.mcp.state === 'running' ? (i.mcp as any).note as string | undefined : undefined;
  // A typed port is test-bound before it is saved (reserved by Windows/WSL, or in use).
  const applyPort = async () => {
    const r = await safe(() => call<{ ok: boolean; error?: string }>('app_port_check', { port: Number(port) }));
    if (!r) return;
    if (!r.ok) { setPortErr(r.error ?? 'This port cannot be used.'); return; }
    setPortErr(null);
    apply({ on: true, port: Number(port) });
  };
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Claude connection</h1>
        <span class="df-muted">Claude (in Claude Code) works on the same project, tasks and approvals as you, through a local connection on this computer only.</span></div></div>
      <div class="set-body">
        <label class="field"><span>Connection</span><span class="row"><input type="checkbox" checked={on} onChange={(e) => apply({ on: (e.target as HTMLInputElement).checked })} /> <span class={i?.mcp.state === 'running' ? 'ok' : i?.mcp.state === 'failed' ? 'err' : 'df-muted'}>{state}</span></span></label>
        <label class="field"><span>Port</span><span class="row"><input class="input input--mono w-port" inputMode="numeric" aria-label="Port" value={port} onInput={(e) => setPort((e.target as HTMLInputElement).value)} />
          <button class="df-btn btn-sm" type="button" disabled={!/^\d{4,5}$/.test(port)} onClick={applyPort}>Apply and restart</button></span></label>
        {portErr && <span class="df-caption err" role="alert">{portErr}</span>}
        {note && <span class="df-caption warn" role="status">{note}</span>}
        <div class="field"><span>Access key</span><span class="row"><span class="df-mono">{show ? i?.mcp_token : '•'.repeat(Math.min(24, i?.mcp_token?.length ?? 0))}</span>
          <button class="df-btn df-btn--quiet btn-sm" type="button" aria-pressed={show} onClick={() => setShow(!show)}>{show ? 'Hide' : 'Show'}</button>
          <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => { copyText(i?.mcp_token ?? ''); toast('Access key copied'); }}>Copy</button></span></div>
        <div class="field"><span>Connect Claude Code</span><span class="row"><button class="df-btn df-btn--primary" type="button" onClick={() => { copyText(i?.claude_command ?? ''); toast('Connection command copied — paste it in a terminal'); }}>Copy connection command</button>
          <span class="df-caption">Runs <span class="df-mono">claude mcp add</span> with this port and key.</span></span></div>
        <label class="field"><span>Self-approval</span><span class="col g2"><span class="row"><input type="checkbox" checked={!!i?.allow_claude_approve} onChange={async (e) => { const r = await safe(() => call('app_allow_claude_approve', { on: (e.target as HTMLInputElement).checked })); if (r) set({ info: r as any }); }} /> Let Claude approve its own renders and muxes</span>
          <span class="df-caption warn">Off by default. When on, Claude can render and write files without asking you. Downloads always need you.</span></span></label>
      </div>
    </>
  );
}

// ------------------------------------------------------------ audio / video

function AudioPage() {
  const s = useStore();
  const [devs, setDevs] = useState<string[] | null>(null);
  useEffect(() => { call<{ devices: string[] }>('app_audio_devices').then((r) => setDevs(r.devices)).catch(() => setDevs([])); }, []);
  const mpv = s.tools?.tools.find((t) => t.tool === 'libmpv');
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Audio and video</h1><span class="df-muted">Where playback goes, and the video in Check.</span></div></div>
      <div class="set-body">
        <label class="field"><span>Output device</span>
          <select class="input" value={s.info?.audio?.chosen ?? ''} onChange={async (e) => { const v = (e.target as HTMLSelectElement).value; const r = await safe(() => call('app_audio_device', { name: v || null })); if (r) set({ info: r as any }); }}>
            <option value="">System default</option>
            {(devs ?? []).map((d) => <option value={d}>{d}</option>)}
          </select></label>
        <div class="field"><span>Playing on</span><span>{s.info?.audio?.device ?? '—'}</span></div>
        <label class="field"><span>Video preview</span><span class="row"><input type="checkbox" checked={s.info?.video_preview !== false} onChange={async (e) => { const r = await safe(() => call('app_video_preview', { on: (e.target as HTMLInputElement).checked })); if (r) set({ info: r as any }); }} /> Show the video in Check</span></label>
        <label class="field" title="Under the page, menus and dialogs that open over the video stay visible. Turn it off if the video stays black on your PC; it then covers the page there."><span>Video layer</span><span class="row"><input type="checkbox" checked={s.info?.video_under_page !== false} onChange={async (e) => { const r = await safe(() => call('app_video_layer', { under: (e.target as HTMLInputElement).checked })); if (r) set({ info: r as any }); }} /> Video under the page (menus draw over it) · applies when the editor opens the video</span></label>
        <div class="field"><span>Player library</span>{mpv?.status === 'ok' ? <span class="ok">✓ Ready</span>
          : <span class="row"><span class="df-muted">Video preview unavailable: player library missing — still frames are shown instead.</span><button class="df-btn btn-sm" type="button" onClick={() => set({ settingsTab: 'tools' })}>Settings → Tools</button></span>}</div>
      </div>
    </>
  );
}

// ------------------------------------------------------------ defaults

// ------------------------------------------------------------ ad classifier

/** Settings → Ad classifier: off / preset / custom URL, model,
 * the key (saved to the OS secret store, never shown again), Test, the
 * privacy and cost notes. Saved through `app_*` calls only. */
function ClassifierPage({ onMode }: { onMode: (mode: string) => void }) {
  const [st, setSt] = useState<ClassifierStatus | null>(null);
  const [form, setForm] = useState<{ mode: string; preset: string; base_url: string; model: string } | null>(null);
  const [key, setKey] = useState('');
  const [replacing, setReplacing] = useState(false);
  const [test, setTest] = useState<{ busy: boolean; r?: ClassifierTest }>({ busy: false });
  const apply = (v: ClassifierStatus) => {
    setSt(v);
    onMode(v.mode);
    setForm({ mode: v.mode, preset: v.provider === 'custom' ? (v.presets[0]?.id ?? 'openai') : v.provider, base_url: v.mode === 'custom' ? (v.base_url ?? '') : '', model: v.mode === 'preset' && v.model === v.presets.find((p) => p.id === v.provider)?.default_model ? '' : (v.model ?? '') });
  };
  useEffect(() => { call<ClassifierStatus>('ad_classifier_status').then(apply).catch(() => setSt(null)); }, []);
  if (!st || !form) return <div class="skel">Reading the classifier settings…</div>;
  const preset = st.presets.find((p) => p.id === form.preset);
  const save = async (patch: Partial<typeof form>) => {
    const n = { ...form, ...patch };
    setForm(n);
    setTest({ busy: false });
    const r = await safe(() => call<ClassifierStatus>('app_ad_classifier_set', n));
    if (r) apply(r);
  };
  const saveKey = async (k: string | null) => {
    const r = await safe(() => call<ClassifierStatus>('app_ad_classifier_key', { key: k }));
    setKey('');
    if (r) { apply(r); setReplacing(false); toast(k ? `Key saved in ${r.key_store}` : 'Key removed'); }
  };
  const runTest = async () => {
    setTest({ busy: true });
    const r = await safe(() => call<ClassifierTest>('app_ad_classifier_test', form));
    setTest({ busy: false, r });
  };
  const local = form.mode === 'preset' ? !!preset?.local : st.local;
  const showKeyInput = form.mode !== 'off' && !(form.mode === 'preset' && preset && !preset.needs_key) && (!st.key_set || replacing);
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Ad classifier</h1><span class="df-muted">An optional second opinion on ad and promo candidates. The keyword classifier stays the default and the offline fallback. When Claude drives the app it classifies itself.</span></div></div>
      <div class="set-body">
      <div class="df-options" role="radiogroup" aria-label="Ad classifier">
        {MODE_CHOICES.map((m) => (
          <div class={form.mode === m.mode ? 'df-option df-option--on' : 'df-option'} role="radio" aria-checked={form.mode === m.mode} tabIndex={0}
            onClick={() => form.mode !== m.mode && save({ mode: m.mode })} onKeyDown={(e) => { if ((e.key === ' ' || e.key === 'Enter') && form.mode !== m.mode) { e.preventDefault(); save({ mode: m.mode }); } }}>
            <span class="df-radio"></span><div class="col g0"><b>{m.title}</b><span class="df-caption">{m.note}</span></div>
          </div>
        ))}
      </div>
      {form.mode === 'preset' && (
        <label class="field"><span>Provider</span>
          <select class="input" value={form.preset} onChange={(e) => save({ preset: (e.target as HTMLSelectElement).value, model: '' })}>
            {st.presets.map((p) => <option value={p.id}>{p.label}</option>)}</select></label>
      )}
      {form.mode !== 'off' && (
        <>
          <label class="field"><span>Address</span>
            {form.mode === 'preset'
              ? <input class="input df-mono" value={preset?.base_url ?? ''} readOnly />
              : <input class="input df-mono" value={form.base_url} placeholder="https://… /v1 (http:// only for localhost)" onChange={(e) => save({ base_url: (e.target as HTMLInputElement).value.trim() })} />}</label>
          <label class="field"><span>Model</span>
            <input class="input df-mono" value={form.model} placeholder={form.mode === 'preset' ? (preset?.default_model ?? '') : 'model name'} onChange={(e) => save({ model: (e.target as HTMLInputElement).value.trim() })} /></label>
          <label class="field"><span>API key</span>
            {showKeyInput ? (
              <span class="row g4">
                <input class="input df-mono" type="password" autoComplete="off" spellcheck={false} value={key} placeholder={keyWords(st)} onInput={(e) => setKey((e.target as HTMLInputElement).value)} />
                <button class="df-btn" type="button" disabled={!key.trim()} onClick={() => saveKey(key)}>Save key</button>
                {replacing && <button class="df-btn" type="button" onClick={() => { setKey(''); setReplacing(false); }}>Cancel</button>}
              </span>
            ) : (
              <span class="row g4"><span class="df-caption">{keyWords({ ...st, mode: form.mode as ClassifierStatus['mode'], needs_key: !!preset?.needs_key })}</span>
                {st.key_set && <><button class="df-btn" type="button" onClick={() => setReplacing(true)}>Replace</button><button class="df-btn" type="button" onClick={() => saveKey(null)}>Remove</button></>}</span>
            )}</label>
          <div class="row g4"><button class="df-btn" type="button" disabled={test.busy} onClick={runTest}>{test.busy ? 'Testing…' : 'Test connection'}</button>
            {test.r && <span class={test.r.ok ? 'ok' : 'warn'}>{testWords(test.r)}</span>}
            {!test.r && st.problem && <span class="df-caption warn">{st.problem}</span>}</div>
        </>
      )}
      {privacyNotes({ mode: form.mode as ClassifierStatus['mode'], local, provider_label: preset?.label ?? st.provider_label, base_url: form.mode === 'custom' ? form.base_url : preset?.base_url }).map((n) => (
        <div class="msg"><span class={`glyph ${n.kind === 'warn' ? 'warn' : 'acc'}`}>{n.kind === 'warn' ? '!' : 'i'}</span><span>{n.text}</span></div>
      ))}
      {form.mode === 'preset' && preset?.terms_url && <span class="df-caption">Provider terms and data retention: <Link url={preset.terms_url}>{preset.terms_url.replace(/^https:\/\//, '')}</Link></span>}
      </div>
    </>
  );
}

function DefaultsPage() {
  const s = useStore();
  const [d, setD] = useState<Record<string, any>>(defaults());
  const save = (k: string, v: unknown) => {
    const n = { ...d, [k]: v === '' ? undefined : v };
    setD(n);
    try { localStorage.setItem('df.defaults', JSON.stringify(n)); } catch { /* storage unavailable */ }
  };
  const applyNow = async () => {
    const o: Record<string, unknown> = Object.fromEntries(Object.entries(d).filter(([, v]) => v !== undefined));
    // "The real encoder" is no override: say so, or the project keeps the stand-in.
    if (o.encoder === undefined) o.encoder = 'real';
    if (o.release_tag === undefined) o.release_tag = '';
    if (await safe(() => call('project_settings_set', o))) { toast('Applied to this project'); refresh(); }
  };
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Defaults</h1><span class="df-muted">Used for new projects. Apply them to the open project with the button below.</span></div></div>
      <div class="set-body">
        <label class="field"><span>Original language when unclear</span>
          <select class="input" value={d.original_lang ?? ''} onChange={(e) => save('original_lang', (e.target as HTMLSelectElement).value)}>
            <option value="">Guess from the base</option>{LANGS.map(([c, n]) => <option value={c}>{n}</option>)}</select></label>
        <label class="field"><span>Speech recognition model</span>
          <select class="input" value={d.whisper_model ?? ''} onChange={(e) => save('whisper_model', (e.target as HTMLSelectElement).value)}>
            <option value="">Medium (default)</option><option value="large-v3">Large v3 (slower, better)</option><option value="small">Small (faster)</option></select></label>
        <label class="field"><span>Bridges at joins</span>
          <select class="input" value={d.bridges === undefined ? '' : d.bridges ? 'on' : 'off'} onChange={(e) => { const v = (e.target as HTMLSelectElement).value; save('bridges', v === '' ? undefined : v === 'on'); }}>
            <option value="">Automatic (on for AAC)</option><option value="on">Always</option><option value="off">Never</option></select></label>
        <label class="field"><span>Encoder for new projects</span>
          <select class="input" value={d.encoder === 'fake' ? 'fake' : ''} onChange={(e) => save('encoder', (e.target as HTMLSelectElement).value || undefined)}>
            <option value="">The real encoder (qaac, Dolby, eac3to)</option><option value="fake">Test stand-in — not for release</option></select></label>
        <div class="field"><span>Sync tolerance</span>
          <ToleranceField label="For new projects" ms={typeof d.sync_tolerance_ms === 'number' ? d.sync_tolerance_ms : DEFAULT_TOLERANCE_MS} frameMs={1024 / 48} onSet={(v) => save('sync_tolerance_ms', v)} /></div>
        <label class="field"><span>Release tag (optional)</span>
          <span class="col g2"><input class="input" value={d.release_tag ?? ''} placeholder="empty — no tag" onChange={(e) => save('release_tag', (e.target as HTMLInputElement).value.trim())} />
            <span class="df-caption">Suggested at the end of the release name (“…-Tag”). pages/33 makes the tag optional: leave it empty for none.</span></span></label>
        {d.encoder === 'fake' && <span class="df-caption warn">The stand-in copies frames instead of encoding. Renders made with it are labelled and must never be released.</span>}
        <div class="row"><button class="df-btn" type="button" disabled={!s.project} title={s.project ? 'One undo step in the open project' : 'Open a project first'} onClick={applyNow}>Apply to the open project</button></div>
      </div>
    </>
  );
}

// ------------------------------------------------------------ ads

function CorpusPage() {
  const s = useStore();
  const [st, setSt] = useState<{ enabled: boolean; entries: number; not_an_ad: number; folder?: string | null; studios: { studio: string; entries: number; not_an_ad: number }[] } | null>(null);
  const load = () => call<any>('ads_corpus_stats').then(setSt).catch(() => setSt(null));
  useEffect(() => { load(); loadAppSettings(); }, []);
  const a = s.appSettings;
  const exportZip = async () => {
    const [p] = await pickPath('save_zip', 'Export the ad corpus', 'ad-corpus.zip');
    if (!p) return;
    const r = await safe(() => call<{ files: number }>('app_corpus_export', { path: p }));
    if (r) toast(`Exported ${r.files} studio ${r.files === 1 ? 'file' : 'files'}`);
  };
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Ads corpus</h1><span class="df-muted">The ad-text corpus and Claude's operator sessions.</span></div></div>
      <div class="set-body">
        <span class="section-label">Ad-text corpus</span>
        <p class="df-caption m0">Every confirmed or rejected ad and promo is kept with its transcript, category, decision and who made it, so detection can be measured and improved on real Ukrainian promos. It stays on this computer.</p>
        <label class="field"><span>Keep the ad corpus</span><span class="row"><input type="checkbox" checked={a?.ads_corpus !== false} onChange={async (e) => { await setAppSettings({ ads_corpus: (e.target as HTMLInputElement).checked }); load(); }} />
          <span class="df-caption">{st ? `${st.entries} ${st.entries === 1 ? 'entry' : 'entries'}` : ''}</span></span></label>
        {st && st.studios.length > 0 && (
          <div class="corpus-table">
            <div class="msg"><span class="section-label">Studio</span><span class="section-label">Entries</span><span class="section-label">Not an ad</span></div>
            {studioRows(st.studios).map((x) => <div class="msg"><span class="ell">{x.studio}</span><span class="df-mono">{x.entries}</span><span class="df-mono">{x.not_an_ad}</span></div>)}
          </div>
        )}
        {st && !st.studios.length && <span class="df-caption">No entries yet. Your ad and promo decisions in Check are saved here.</span>}
        <div class="row"><button class="df-btn" type="button" onClick={() => run('app_open_folder', { what: 'corpus' })}>Open corpus folder</button>
          <button class="df-btn" type="button" disabled={!st?.entries} onClick={exportZip}>Export…</button></div>
        <span class="section-label">Operator sessions</span>
        <label class="field"><span>Claude's requests</span><span class="row"><input type="checkbox" checked={a?.mcp_session_log !== false} onChange={(e) => setAppSettings({ mcp_session_log: (e.target as HTMLInputElement).checked })} />
          Log every Claude request per project, so a session can be replayed</span></label>
        <span class="df-caption">Kept in the project file (the newest 5000 requests). Keys and tokens in a request are never stored.</span>
      </div>
    </>
  );
}

// ------------------------------------------------------------ about

function AboutPage() {
  const s = useStore();
  const [info, setInfo] = useState<{ version: string; platform: string; bytes: number; files: number; keep_days: number; folder?: string | null } | null>(null);
  const [hide, setHide] = useState(true);
  const [recentOnly, setRecentOnly] = useState(true);
  const [saving, setSaving] = useState(false);
  useEffect(() => { call<any>('app_log_info').then(setInfo).catch(() => setInfo(null)); loadAppSettings(); }, []);
  const lv = s.appSettings?.log_level ?? 'info';
  const L: [LogLevel, string][] = [['error', 'Error'], ['warn', 'Warning'], ['info', 'Info'], ['debug', 'Debug']];
  const report = async () => {
    const d = new Date();
    const name = `dubfit-debug-${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}.zip`;
    const [p] = await pickPath('save_zip', 'Save the debug report', name);
    if (!p) return;
    setSaving(true);
    const r = await safe(() => call<{ files: string[]; bytes: number }>('app_debug_report', { path: p, hide_paths: hide, days: recentOnly ? 2 : 7 }));
    setSaving(false);
    if (r) toast(`Debug report saved (${r.files.length} files, ${size(r.bytes)})`);
  };
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">About Dub Fitter</h1><span class="df-muted">{info ? `version ${info.version} · ${info.platform}` : ''}</span></div></div>
      <div class="set-body">
        <div class="field"><span>Log level</span><span class="col g2">
          <span class="seg" role="radiogroup" aria-label="Log level">{L.map(([k, l]) => <button type="button" role="radio" aria-checked={lv === k} class={lv === k ? 'on' : ''} onClick={() => setAppSettings({ log_level: k })}>{l}</button>)}</span>
          <span class="df-caption">Changes at once, no restart. Debug logs every tool line and is large.</span></span></div>
        <div class="field"><span>Log files</span><span class="row"><span class="df-caption">{info ? `kept ${info.keep_days} days · ${size(info.bytes)}` : '—'}</span>
          <button class="df-btn btn-sm" type="button" onClick={() => run('app_open_folder', { what: 'logs' })}>Open log folder</button></span></div>
        <span class="section-label">Debug report</span>
        <span>Recent logs, app and tool versions, and tool health, for a bug report. No media is included.</span>
        <label class="row g8"><input type="checkbox" checked={hide} onChange={(e) => setHide((e.target as HTMLInputElement).checked)} /><span>Hide folder paths (replaced with &lt;folder&gt;)</span></label>
        <label class="row g8"><input type="checkbox" checked={recentOnly} onChange={(e) => setRecentOnly((e.target as HTMLInputElement).checked)} /><span>Include the last 2 days of logs (off: 7 days)</span></label>
        <div class="row"><button class="df-btn df-btn--primary" type="button" disabled={saving} onClick={report}>{saving ? 'Saving…' : 'Save debug report…'}</button><span class="df-caption">zip</span></div>
        <div class="msg"><span class="glyph ok">✓</span><span>The Claude connection token and API keys are never written to logs or reports.</span></div>
      </div>
    </>
  );
}

// ------------------------------------------------------------ Database IDs

function IdsPage() {
  const s = useStore();
  const [ids, setIds] = useState<Record<string, string> | null>(null);
  const load = () => call<{ settings: Record<string, any> }>('project_info').then((r) => setIds({ imdb: r.settings.imdb ?? '', tmdb: r.settings.tmdb ?? '', tvdb: r.settings.tvdb ?? '' })).catch(() => setIds(null));
  useEffect(() => { if (s.project) load(); else setIds(null); }, [s.project]);
  const F: [string, string, string][] = [['imdb', 'IMDB', 'tt…'], ['tmdb', 'TMDB', 'tv/… or movie/…'], ['tvdb', 'TVDB', 'series/…']];
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Database IDs</h1><span class="df-muted">Of the open project: written into the release file as global tags. Prefilled from the base's own tags, never fetched; also on Mux → Naming.</span></div></div>
      <div class="set-body">
        {!s.project && <div class="msg"><span class="glyph acc">i</span><span>Open a project first: the IDs belong to a project.</span></div>}
        {s.project && ids && F.map(([k, l, ph]) => (
          <label class="field"><span>{l}</span>
            <input class="input input--mono" value={ids[k]} placeholder={ph} aria-label={l}
              onChange={async (e) => { const v = (e.target as HTMLInputElement).value.trim(); await run('project_settings_set', { [k]: v || null }); load(); }} /></label>
        ))}
        {s.project && <span class="df-caption">Each change is one undo step in the project. Leave a field empty for none.</span>}
      </div>
    </>
  );
}

// ------------------------------------------------------------ this computer

function ComputerPage() {
  const [rm, setRm] = useState(reducedMotion());
  return (
    <>
      <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">This computer</h1><span class="df-muted">How the app looks and moves on this PC; not saved in projects.</span></div></div>
      <div class="set-body">
        <label class="field"><span>Reduce motion</span><span class="row"><input type="checkbox" checked={rm} onChange={(e) => { const v = (e.target as HTMLInputElement).checked; setRm(v); setReducedMotion(v); }} /> No animated zoom, scrolling or progress shimmer (the system setting also turns this on)</span></label>
        <div class="field"><span>Scaling</span><span class="col g2"><span>Follows Windows' display scale (Settings → System → Display → Scale).</span>
          <span class="df-caption">The screens fit 1366×768 at 100 %; at a larger scale, panels scroll inside rather than the page.</span></span></div>
      </div>
    </>
  );
}

// ------------------------------------------------------------ the overlay

/** Settings over the current screen: the ten sections on the
 * left with their badges, the open one on the right. Esc closes it. */
export function SettingsScreen() {
  const s = useStore();
  const [mode, setMode] = useState<string | null>(null);
  useEffect(() => { call<ClassifierStatus>('ad_classifier_status').then((r) => setMode(r.mode)).catch(() => setMode(null)); }, []);
  const b = badges({ tools: s.tools, classifier: mode, project: !!s.project, mcp: s.info?.mcp.state ?? null });
  const pick = (k: SettingsTab) => { set({ settingsTab: k }); if (k === 'tools' || k === 'audio') loadTools(); };
  const back = s.route === 'home' ? 'Home' : s.route === 'season' ? 'the season' : s.route === 'rulecheck' ? 'the MKV check' : s.project ? 'the project' : 'Home';
  return (
    <div class="settings-over" role="dialog" aria-label="Settings">
      <nav class="settings-nav" aria-label="Settings sections">
        <div class="settings-nav__head"><b>Settings</b><span class="sp"></span><span class="df-caption">Esc closes</span></div>
        {SECTIONS.map(({ id, title }) => (
          <button class={s.settingsTab === id ? 'snav on' : 'snav'} type="button" aria-current={s.settingsTab === id ? 'page' : undefined} onClick={() => pick(id)}>
            <span class="grow ell">{title}</span>{b[id] && <span class={`snav__badge ${b[id]!.cls}`}>{b[id]!.text}</span>}</button>
        ))}
        <span class="sp"></span>
        <span class="df-caption settings-nav__note">Opened from ⚙ on every screen. The project stays open behind it; changes apply at once and are one undo step where they touch the project.</span>
        <button class="snav acc" type="button" onClick={closeSettings}>← Back to {back}</button>
      </nav>
      <div class="settings-page">
        {s.settingsTab === 'tools' && <ToolsPage />}
        {s.settingsTab === 'defaults' && <DefaultsPage />}
        {s.settingsTab === 'classifier' && <ClassifierPage onMode={setMode} />}
        {s.settingsTab === 'corpus' && <CorpusPage />}
        {s.settingsTab === 'ids' && <IdsPage />}
        {s.settingsTab === 'audio' && <AudioPage />}
        {s.settingsTab === 'claude' && <ClaudePage />}
        {s.settingsTab === 'computer' && <ComputerPage />}
        {s.settingsTab === 'keys' && (
          <>
            <div class="set-head"><div class="col g2"><h1 class="h-title-lg m0">Keyboard shortcuts</h1><span class="df-muted">Press ? anywhere to see them. Single keys can be changed (a key already in use is refused and says by what); Ctrl shortcuts are fixed.</span></div></div>
            <div class="set-body set-body--wide"><ShortcutList editable /></div>
          </>
        )}
        {s.settingsTab === 'about' && <AboutPage />}
      </div>
    </div>
  );
}
