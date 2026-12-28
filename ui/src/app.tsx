// The shell: top bar with the six steps, the current screen with
// its inspector, the status bar and its drawers, the Details panel and the
// approval dialogs; keyboard shortcuts.

import { MediaInfoDialog } from './components/mediainfo';
import { AskDialog } from './components/askdialog';
import { useEffect } from 'preact/hooks';
import { addFiles, applyTheme, approvalArrived, closeSettings, go, installErrorForwarding, openDrawer, redo, refresh, refreshWorkflow, startLogPoll, toggleDetails, undo } from './actions';
import { onApiEvent, onFileDrop } from './bridge';
import { ApprovalDialog, DetailsPanel, StatusBar, Toast, TopBar } from './components/shell';
import { Drawers } from './components/drawers';
import { stepKey } from './shellwords';
import { ownsUndo } from './keys';
import { confirmAll, confirmSelected, moveSelected, moveSelection, selectedRow, TrackRolesScreen } from './screens/roles';
import { Home, RuleCheckScreen } from './screens/home';
import { IntakeScreen } from './screens/intake';
import { SyncScreen } from './screens/sync';
import { syncProgress } from './syncrun';
import { SeasonScreen, seasonJobEvent } from './screens/season';
import { FirstRunTools, SettingsScreen } from './screens/settings';
import { escClosesSettings } from './settingswords';
import { ShortcutSheet } from './components/shortcuts';
import { CheckScreen, checkKey, openGoto } from './screens/check';
import { addChapter, ed } from './editor/state';
import { RenderScreen } from './screens/render';
import { MuxScreen } from './screens/mux';
import { get, set, useStore } from './store';
import { installSmoke } from './smoke';

function Screen() {
  const s = useStore();
  if (s.route === 'season') return <SeasonScreen />;
  if (s.route === 'rulecheck') return <RuleCheckScreen />;
  if (!s.project || s.route === 'home') return <Home />;
  switch (s.route) {
    case 'intake': return <IntakeScreen />;
    case 'roles': return <TrackRolesScreen />;
    case 'sync': return <SyncScreen />;
    case 'check': return <CheckScreen />;
    case 'render': return <RenderScreen />;
    case 'mux': return <MuxScreen />;
    default: return <Home />;
  }
}

function inEditable(t: EventTarget | null): boolean {
  const e = t as HTMLElement | null;
  return !!e && (e.tagName === 'INPUT' || e.tagName === 'TEXTAREA' || e.tagName === 'SELECT' || e.isContentEditable);
}


function onKey(e: KeyboardEvent) {
  const s = get();
  // An open question takes every key itself.
  if (s.ask) return;
  const ctrl = e.ctrlKey || e.metaKey;
  const step = ctrl && !e.shiftKey && !e.altKey ? stepKey(e.key) : null;
  if (step && s.project) { e.preventDefault(); go(step); return; }
  if (ctrl && e.key.toLowerCase() === 'd') { e.preventDefault(); toggleDetails(); return; }
  // Esc closes the top bar's popover, then the open drawer.
  if (e.key === 'Escape' && !s.dialog.length && !s.sheet && (s.popover || s.drawer)) {
    e.preventDefault();
    if (s.popover) set({ popover: null });
    else openDrawer(null);
    return;
  }
  if (ctrl && !ownsUndo(e.target) && !s.sheet && !s.dialog.length) {
    if (e.key.toLowerCase() === 'z' && !e.shiftKey) { e.preventDefault(); undo(); return; }
    if (e.key.toLowerCase() === 'y' || (e.key.toLowerCase() === 'z' && e.shiftKey)) { e.preventDefault(); redo(); return; }
  }
  // Settings over a screen: Esc closes it unless one of its
  // dialogs or menus is open; the screen below gets no keys meanwhile.
  if (s.settings) {
    if (e.key === 'Escape' && escClosesSettings(s, !!document.querySelector('.scrim, .settings-over .menu'))) { e.preventDefault(); closeSettings(); }
    return;
  }
  if (inEditable(e.target)) return;
  if (e.key === '?' && !ctrl) { e.preventDefault(); set({ sheet: !s.sheet }); return; }
  if (s.sheet || s.dialog.length) return;
  if (s.route === 'check' && ctrl && e.key.toLowerCase() === 'm' && !e.shiftKey) { e.preventDefault(); addChapter(); return; }
  if (s.route === 'check' && ctrl && e.key.toLowerCase() === 'g' && !e.shiftKey && !e.altKey && !ed().dialog) { e.preventDefault(); openGoto(); return; }
  if (s.route === 'check' && (!ctrl || e.key === 'ArrowLeft' || e.key === 'ArrowRight') && checkKey(e)) return;
  if (s.route !== 'roles' || !s.roles) return;
  if (ctrl && e.key === 'Enter') { e.preventDefault(); confirmAll(); return; }
  if (e.altKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) { e.preventDefault(); moveSelected(e.key === 'ArrowUp' ? -1 : 1); return; }
  if (e.key === 'ArrowUp' || e.key === 'ArrowDown') { e.preventDefault(); moveSelection(e.key === 'ArrowUp' ? -1 : 1); return; }
  if (e.key === 'Enter' && (e.target as HTMLElement)?.tagName !== 'BUTTON') { e.preventDefault(); confirmSelected(); }
}

export function App() {
  const s = useStore();
  useEffect(() => {
    applyTheme();
    installErrorForwarding();
    installSmoke();
    refresh();
    startLogPoll();
    let t: ReturnType<typeof setTimeout> | null = null;
    const soon = () => {
      if (t) clearTimeout(t);
      t = setTimeout(refresh, 120);
    };
    const un = onApiEvent((ev) => {
      if (ev.type === 'job' && seasonJobEvent(ev.event)) return;
      if (ev.type === 'job' && ev.event.event === 'progress') {
        syncProgress();
        const id = ev.event.id;
        const upd = <T extends { job?: { id: number; progress: number; stage: string } }>(x: T): T =>
          x.job && x.job.id === id ? { ...x, job: { ...x.job, progress: ev.event.fraction ?? x.job!.progress, stage: ev.event.message ?? x.job!.stage } } : x;
        set((st) => ({
          jobs: st.jobs.map((j) => (j.id === id ? { ...j, progress: ev.event.fraction ?? j.progress, message: ev.event.message ?? j.message, detail: ev.event.detail ?? j.detail, updated_ms: Date.now() } : j)),
          summary: st.summary && { ...st.summary, tracks: st.summary.tracks.map(upd) },
          renderOv: st.renderOv && { ...st.renderOv, fits: st.renderOv.fits.map(upd) },
        }));
        return;
      }
      if (ev.type === 'approval_requested') approvalArrived(ev.approval);
      if (ev.type === 'job' || ev.type === 'head') refreshWorkflow();
      soon();
    });
    // Files and folders dropped anywhere are added; the first
    // file with video becomes the base by itself.
    const drop = onFileDrop((paths) => {
      if (!get().project) return;
      addFiles(paths);
    });
    const resize = () => {
      const compact = window.innerWidth < 1500;
      if (compact !== get().compact) set({ compact, inspectorOpen: !compact || get().route === 'check' });
    };
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', resize);
    return () => {
      un.then((f) => f());
      drop.then((f) => f());
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', resize);
    };
  }, []);
  const sel = selectedRow();
  return (
    <div class={s.compact ? 'df app cmp' : 'df app'}>
      <TopBar />
      <div class="main">
        <Screen />
        {s.settings && <SettingsScreen />}
        <DetailsPanel data={sel ?? s.detailJob ?? { project: s.project, workflow: s.workflow }} />
        <Drawers />
      </div>
      <StatusBar />
      <ApprovalDialog />
      <FirstRunTools />
      <MediaInfoDialog />
      <AskDialog />
      <ShortcutSheet />
      <Toast />
      {s.busy > 0 && <div class="app-busy" aria-live="polite">Working…</div>}
    </div>
  );
}

