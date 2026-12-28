// Smoke-test hooks: the host (dubfit-gui --smoke) asks for a scenario
// (theme, route, selection, drawer or popover), the page renders it and
// reports back, then the host takes the screenshot.

import { applyTheme, go, loadStep, openApproval, openSettings, refresh } from './actions';
import { tabOf } from './settingswords';
import { cleanNaming } from './naming';
import { changedFits } from './renderwords';
import { call, smokeReady } from './bridge';
import { setUnder, setView } from './editor/state';
import { smokeHooks } from './screens/settings';
import { get, set, type ThemePref } from './store';
import { routeOf } from './shellwords';
import { _forSmoke as E } from './screens/check';
import { isOpen } from './editor/regions';
import { moments } from './screens/decision';
import { openMoment } from './screens/checkleft';
import { saveUnit } from './timefield';

/** `step` is a route (`roles`, `check`, …; old names and step numbers
 * open their current step). `extra`: `drawer:tasks|logs|history` (`dock:` is
 * read the same), `popover:claude|approvals`, `shortcuts`, `approval`,
 * `accept_all`, `perf`, `lanes`, a Settings tab, a flow; on Check:
 * `moments` (the first open moment selected), `shared` (the first moment of
 * several dubs opened), `precise` (the first moment opened, 0–0.3 s in
 * samples), `tracks` (the Tracks tab), `text` / `subs` / `match` / `cues`
 * (that bottom-panel tab open over the shared moment), `every` (Every
 * decision), `longcue` (the longest cue under the video), `lanesmenu` (the
 * Lanes ▾ menu open); on Mux `tab:naming`,
 * `tab:extras`, `tab:after`, `muxdialog` (a mux request's dialog); on
 * Render `renderdialog` (the changed dubs' request). */
export interface Scenario { tag: string; theme: ThemePref; step: string | number; select?: string; compact?: boolean; extra?: string }

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const frame = () => new Promise<number>((r) => requestAnimationFrame((t) => r(t)));

/** Editor frame time while panning and zooming over the whole film, the
 * time the peaks of one screen take, and the A/B switch (round trip and
 * the mixer swap). */
async function editorPerf() {
  const v0 = E.ed().view;
  const dur = E.ed().tl?.duration_secs ?? 0;
  const times: number[] = [];
  let last = await frame();
  for (let i = 0; i < 120; i++) {
    const f = i < 60 ? 1 + i / 60 : 2 - (i - 60) / 60;
    setView({ ...v0, start: (dur * i) / 130, spp: v0.spp * f });
    const t = await frame();
    times.push(t - last);
    last = t;
  }
  // Redraws: one view change at a time, the canvases repaint after their
  // 40 ms debounce; the longest frame while that happens.
  const redraw: number[] = [];
  for (let i = 0; i < 16; i++) {
    setView({ ...v0, start: (dur * (i + 1)) / 18, spp: v0.spp * (1 + (i % 4) / 2) });
    let worst = 0;
    let prev = await frame();
    const until = prev + 400;
    while (prev < until) {
      const t = await frame();
      worst = Math.max(worst, t - prev);
      prev = t;
    }
    redraw.push(worst);
  }
  setView(v0);
  const rs = [...redraw].sort((a, b) => a - b);
  const sorted = [...times].sort((a, b) => a - b);
  const q = (p: number) => Math.round(sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))] * 10) / 10;
  const lanes = (E.ed().tl?.lanes ?? []).filter((l) => l.audio === 'ready').map((l) => l.id);
  const t0 = performance.now();
  await call('editor_peaks', { lanes, start: 0, end: dur, columns: v0.width }).catch(() => null);
  const peaksWhole = Math.round(performance.now() - t0);
  const t1 = performance.now();
  await call('editor_peaks', { lanes, start: dur / 2, end: dur / 2 + 10, columns: v0.width }).catch(() => null);
  const peaks10s = Math.round(performance.now() - t1);
  const fit = E.ed().tl?.lanes.find((l) => l.kind === 'result');
  const dub = E.ed().tl?.lanes.find((l) => l.kind === 'source' && l.fit === fit?.fit);
  const ab: { rtt: number; swap_us: number }[] = [];
  if (fit && dub) {
    await call('app_player', { cmd: 'load', duration: dur });
    for (let i = 0; i < 6; i++) {
      const a = performance.now();
      const r = await call<any>('app_player', { cmd: 'mix', mode: 'ab', a: fit.id, b: dub.id, b_on: i % 2 === 1, lanes: [] }).catch(() => null);
      ab.push({ rtt: Math.round((performance.now() - a) * 10) / 10, swap_us: r?.swap_us ?? -1 });
    }
  }
  return { duration_secs: dur, lanes: lanes.length, frame_ms: { p50: q(0.5), p95: q(0.95), max: q(1) }, redraw_worst_frame_ms: { median: Math.round(rs[8] * 10) / 10, max: Math.round(rs[rs.length - 1] * 10) / 10 }, peaks_ms: { whole_film: peaksWhole, ten_secs: peaks10s }, ab };
}

/** A drawer or a top-bar popover over the screen. */
function openExtra(extra?: string) {
  const m = /^(?:dock|drawer):(tasks|logs|history|claude)$/.exec(extra ?? '');
  if (m) set(m[1] === 'claude' ? { popover: 'claude' } : { drawer: m[1] as any });
  const p = /^popover:(claude|approvals)$/.exec(extra ?? '');
  if (p) set({ popover: p[1] as any });
}

export function installSmoke() {
  (window as any).__dfSmoke = async (sc0: Scenario) => {
    (window as any).__dfSmokeRunning = true;
    const sc = { ...sc0, step: routeOf(sc0.step) };
    smokeHooks.closeFirstRun?.();
    await refresh();
    const pending = get().approvals.filter((a) => a.state === 'pending');
    set({ theme: sc.theme, compact: !!sc.compact, inspectorOpen: !sc.compact, drawer: null, popover: null, dialog: sc.extra === 'approval' ? pending : [], dialogAccept: false, sheet: false, settings: false });
    applyTheme();
    if (sc.step !== 'settings') go(sc.step);
    if (sc.extra === 'flow_render' || sc.extra === 'flow_mux') {
      // The render / mux flow: the GUI asks as the user (Accept all suggestions,
      // then render / mux); the approval is given outside the app by the
      // tester, and the page waits for the result.
      const log: string[] = [];
      if (sc.extra === 'flow_render') {
        await call('decisions_confirm', {}).then(() => log.push('accepted the suggestions')).catch((e) => log.push(`accept: ${e.message}`));
        const ov = await call<any>('render_overview');
        for (const f of ov.fits.filter((x: any) => x.state !== 'rendered')) {
          const r = await call<any>('render', { track: f.track }).catch((e) => ({ error: e.message }));
          log.push(`render ${f.name}: ${r.status ?? r.error}`);
        }
      } else {
        const r = await call<any>('mux', { naming: { tag: 'SMOKETEST' } }).catch((e) => ({ error: e.message }));
        log.push(`mux: ${r.status ?? r.error}`);
      }
      await refresh();
      // Shot of the request while it waits.
      set({ dialog: get().approvals.filter((a) => a.state === 'pending') });
      await sleep(800);
      for (let i = 0; i < 1800; i++) {
        await sleep(1000);
        const ap = await call<any>('approvals_list').then((r) => r.result).catch(() => []);
        const jobs = await call<any>('jobs_list').then((r) => r.result).catch(() => []);
        if (!ap.some((a: any) => a.state === 'pending') && !jobs.some((j: any) => j.state === 'running' || j.state === 'queued')) break;
      }
      await refresh();
      set({ dialog: [] });
      go(sc.step);
      await loadStep(sc.step);
      await sleep(1500);
      await smokeReady(sc.tag);
      return { log };
    }
    if (sc.step === 'sync' || (sc.step === 'check' && sc.extra !== 'lanes' && sc.extra !== 'perf') || sc.step === 'render' || sc.step === 'mux') {
      // The step screens: their data, then (Check) the timeline's audio.
      await loadStep(sc.step);
      if (sc.step === 'check') {
        for (let i = 0; i < 480; i++) {
          await E.load();
          const tl = E.ed().tl;
          if (tl && !tl.preparing) break;
          await new Promise((r) => setTimeout(r, 500));
        }
        const list = moments();
        const open = list.filter((m) => m.state === 'open');
        E.setEd({ mFilter: open.length ? 'open' : 'all', leftTab: sc.extra === 'tracks' ? 'tracks' : 'moments' });
        const shared = list.find((m) => m.members.length > 1) ?? list[0];
        if (sc.extra === 'shared' || sc.extra === 'tracks') { if (shared) openMoment(shared); }
        else if (sc.extra === 'text' || sc.extra === 'subs' || sc.extra === 'match' || sc.extra === 'cues') {
          // The bottom panel's tabs over an opened moment.
          const m = shared ?? open[0] ?? list[0];
          if (m) openMoment(m);
          E.setEd({ bottom: sc.extra as any, bottomH: 300 });
        }
        else if (sc.extra === 'every') {
          // Moments → Every decision of the first dub.
          E.setEd({ mFilter: 'every', mDub: get().summary?.tracks.find((t) => t.kind === 'audio')?.track ?? null });
        } else if (sc.extra === 'longcue' || sc.extra === 'lanesmenu') {
          // The longest cue under the video over an opened moment, its panel
          // below stays on screen; or the Lanes ▾ menu under its button.
          const m = shared ?? open[0] ?? list[0];
          if (m) openMoment(m);
          if (sc.extra === 'lanesmenu') E.setEd({ more: true });
          else {
            const subs = (E.ed().tl?.lanes ?? []).filter((l) => l.kind === 'subtitles');
            let best: { lane: string; s: number; len: number } | null = null;
            for (const l of subs) for (const c of l.cues ?? []) if (!best || (c.t ?? '').length > best.len) best = { lane: l.id, s: c.s, len: (c.t ?? '').length };
            if (best) { setUnder(best.lane); E.setEd({ player: { ...E.ed().player, pos: best.s + 0.01 } }); }
          }
        }
        else if (sc.extra === 'precise') {
          const m = open[0] ?? list[0];
          if (m) openMoment(m);
          saveUnit('samples');
          const v = E.ed().view;
          setView({ ...v, start: 0, spp: 0.3 / Math.max(1, v.width) });
          const sel = E.ed().sel;
          if (sel) E.setEd({ sel: { ...sel, a: 0, b: 0.192 } });
        } else if (open[0] ?? list[0]) E.setEd({ mSel: (open[0] ?? list[0]).key });
        if (sc.extra === 'accept_all') set({ dialogAccept: true, acceptAll: false });
      }
      // Mux's tabs and the dialogs of a render or a mux request. The
      // requests are made as the user and left pending: the tester denies them (nothing is approved here).
      const tab = /^tab:(naming|extras|after)$/.exec(sc.extra ?? '');
      if (sc.step === 'mux') set({ muxTab: (tab?.[1] as any) ?? 'naming' });
      if (sc.extra === 'muxdialog') {
        const failed = (get().renderOv?.fits ?? []).some((f) => f.qc?.overall === 'fail');
        const r = await call<any>('mux', { naming: cleanNaming(get().naming), ...(failed ? { reason_at_approval: true } : {}) }).catch(() => null);
        await refresh();
        if (r?.approval_id != null) openApproval(r.approval_id);
      }
      if (sc.extra === 'renderdialog') {
        const fits = get().renderOv?.fits ?? [];
        const tracks = changedFits(fits).map((f) => f.track);
        const r = await call<any>('render_all', tracks.length ? { tracks } : {}).catch(() => null);
        await refresh();
        if (r?.approval_id != null) openApproval(r.approval_id);
      }
      openExtra(sc.extra);
      await new Promise((r) => setTimeout(r, 1500));
      await document.fonts.ready;
      await smokeReady(sc.tag);
      return;
    }
    if (sc.step === 'settings') {
      // Settings over a screen: over Track roles with a project,
      // over Home without one; `extra` names the section.
      go(get().project ? 'roles' : 'home');
      openSettings(sc.extra === 'download' ? 'tools' : tabOf(sc.extra));
      await sleep(900);
      if (sc.extra === 'download') smokeHooks.openDownload?.();
      await sleep(600);
      await document.fonts.ready;
      await smokeReady(sc.tag);
      return { route: get().route, settings: get().settingsTab };
    }
    if (sc.step === 'season' || sc.step === 'home') {
      await loadStep(sc.step);
      await sleep(1200);
      await document.fonts.ready;
      await smokeReady(sc.tag);
      return { route: sc.step, recent: get().recentGlance?.length ?? null };
    }
    if (sc.step === 'rulecheck') {
      // Home's MKV check on the open project's base file (the
      // smoke has no file picker); without a project, the empty view.
      const base = get().pool.find((p) => p.base)?.path;
      if (base) {
        const r = await call<any>('release_check', { files: [base] }).catch(() => null);
        set({ ruleCheck: r });
      }
      go('rulecheck');
      await sleep(1200);
      await document.fonts.ready;
      await smokeReady(sc.tag);
      return { files: get().ruleCheck?.files.length ?? 0 };
    }
    if (sc.extra === 'shortcuts') set({ sheet: true });
    if (sc.extra === 'lanes' || sc.extra === 'perf') {
      // The timeline's lane looks and its frame times: wait for the lanes'
      // audio, then show the first open decision with its context.
      for (let i = 0; i < 480; i++) {
        await new Promise((r) => setTimeout(r, 500));
        await E.load();
        const tl = E.ed().tl;
        if (tl && !tl.preparing) break;
      }
      const tl = E.ed().tl;
      const open = tl?.regions.filter((r) => isOpen(r.state)).sort((a, b) => a.start - b.start)[0]
        ?? tl?.regions.find((r) => r.kind === 'mute' || r.kind === 'fill') ?? tl?.regions.find((r) => r.kind === 'cut');
      if (open) E.selectRegion(open, true);
      if (sc.extra === 'lanes') {
        // The first result zoomed ×8, the reference in the dB view, fixed heights with the result taller.
        const res = tl?.lanes.find((l) => l.kind === 'result');
        const ref = tl?.lanes.find((l) => l.kind === 'reference');
        const lanes: Record<string, { zoom?: number; db?: boolean; h?: number }> = {};
        if (res) lanes[res.id] = { zoom: 8, h: 210 };
        if (ref) lanes[ref.id] = { db: true, h: 110 };
        E.setEd({ lanes, fitLanes: false });
      }
      set({ inspectorOpen: true });
      openExtra(sc.extra);
      await new Promise((r) => setTimeout(r, 2500));
      await document.fonts.ready;
      const perf = sc.extra === 'perf' ? await editorPerf() : null;
      await smokeReady(sc.tag);
      return perf;
    }
    const rows = get().roles?.groups.flatMap((g) => g.rows) ?? [];
    const pick = sc.select ? rows.find((r) => r.name.includes(sc.select!)) : undefined;
    set({ selected: pick?.track ?? null });
    openExtra(sc.extra);
    await document.fonts.ready;
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    await new Promise((r) => setTimeout(r, 300));
    await smokeReady(sc.tag);
  };
}
