// Step 3 — Sync: one row per dub with its four
// stages (Match, Edits, Ads, Start / end, Sync check) and their progress,
// the result sentence and Stop / Check / Again…; a dub that can't be
// matched in red with the ways on; the subtitles; the What runs panel.

import { useEffect, useRef, useState } from 'preact/hooks';
import { go, loadStep, openSettings, run } from '../actions';
import { ToleranceField } from '../components/tolerance';
import { call } from '../bridge';
import type { ClassifierStatus } from '../classifier';
import type { FitSummary } from '../model';
import { checkDub, setRunOpts, startSync, stopAll, stopDub } from '../syncrun';
import {
  DRIFT_WORDS, SPEED_WORDS, STAGE_HEAD, STAGES, cantMatchReason, cantMatchWays, wayArgs, keptBaseSubs, largestFrameMs, predictedWords, rowActions, rowState, stageCells, subAdsCell, subLine, syncHeading,
  shortName, syncResult, versus, type RowState,
} from '../syncwords';
import { get, set, useStore } from '../store';
import { trackHead } from '../actions';

/** The Again… menu of a row. */
function Again({ items }: { items: [string, () => void][] }) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    const down = (e: PointerEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', down, true);
    return () => document.removeEventListener('pointerdown', down, true);
  }, [open]);
  return (
    <span class="smenu-wrap" ref={box}>
      <button class="df-btn btn-xs" type="button" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>Again…</button>
      {open && (
        <span class="smenu" role="menu" onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); setOpen(false); } }}>
          {items.map(([label, f]) => <button type="button" role="menuitem" class="smenu__item" onClick={() => { setOpen(false); f(); }}>{label}</button>)}
        </span>
      )}
    </span>
  );
}

function DubRow({ f, state, others, otherTrack }: { f: FitSummary; state: RowState; others: string | null; otherTrack: string | null }) {
  const s = useStore();
  const cells = stageCells(f, { endsOff: !s.runOpts.ends });
  const bad = state === 'cant_match' || state === 'failed';
  const again: [string, () => void][] = [
    ['Sync again (What runs)', () => startSync([f.track])],
    ...(f.state === 'analyzed' ? [['Detect ads again', () => run('ads_detect', { track: f.track, llm: s.runOpts.llm ? undefined : false }, `Detecting ads in ${trackHead(f.name)}`)] as [string, () => void]] : []),
    ['Match it to another base track…', () => set({ selected: f.track, focusField: 'reference', route: 'roles', inspectorOpen: true })],
  ];
  return (
    <>
      <div class={`srow${bad ? ' srow--bad' : ''}${s.selected === f.track ? ' on' : ''}`} role="row" onClick={() => set({ selected: f.track })}>
        <span class="minw0"><b class="ell blk" title={f.name}>{shortName(f.name)}</b><span class="df-caption blk ell" title={trackHead(f.name)}>{f.name.replace(/\s*\([^)]*\)\s*$/, '')} · vs {versus(f)}</span></span>
        {cells.map((c, i) => (
          <span class="scell" aria-label={`${STAGE_HEAD[STAGES[i]]}: ${c.text}`}>
            <span class={`blk ell ${c.cls}`} title={c.text}>{c.text}</span>
            <span class="sbar"><i class={`sbar--${c.bar}`} style={{ width: `${c.pct}%` }}></i></span>
          </span>
        ))}
        <span class={`small ${bad ? 'err' : predictedWords(f)?.cls === 'warn' && state === 'done' ? 'warn' : 'df-muted'} clamp2`} title={syncResult(f, state)}>{syncResult(f, state)}</span>
        <span class="row g4 end">
          {rowActions(state).map((a) =>
            a === 'Stop' ? <button class="df-btn btn-xs" type="button" onClick={(e) => { e.stopPropagation(); stopDub(f); }}>Stop</button>
            : a === 'Check' ? <button class="df-btn btn-xs" type="button" onClick={(e) => { e.stopPropagation(); checkDub(f.track); }}>Check</button>
            : a === 'Sync' ? <button class="df-btn btn-xs" type="button" onClick={(e) => { e.stopPropagation(); startSync([f.track]); }}>Sync</button>
            : <Again items={again} />)}
        </span>
      </div>
      {state === 'cant_match' && (
        <div class="srow-ways" role="row">
          <span class="err">× {cantMatchReason(f)}</span>
          <span class="row g6 wrap">
            {cantMatchWays(others).map((w) => (
              <button class={w.key === 'hand' ? 'df-btn btn-xs' : 'df-btn df-btn--quiet btn-xs'} type="button" disabled={!w.enabled} title={w.title}
                onClick={() => {
                  if (w.key === 'hand') return checkDub(f.track);
                  const a = wayArgs(w.key, f.track, get().runOpts, otherTrack);
                  if (a) void run('analyze_sync', a, w.key === 'other' ? `Matching ${trackHead(f.name)} against ${others}` : `A wider search for ${trackHead(f.name)}`);
                }}>{w.label}</button>
            ))}
          </span>
        </div>
      )}
    </>
  );
}

function SubRow({ f }: { f: FitSummary }) {
  const l = subLine(f);
  const again: [string, () => void][] = [
    ['Sync again', () => run('subsync_run', { track: f.track }, `Syncing ${trackHead(f.name)}`)],
    ['Scan for ads', () => run('subtitle_ads_detect', { track: f.track, again: true }, `Scanning ${trackHead(f.name)} for ads`)],
    ['Change how it syncs…', () => set({ selected: f.track, focusField: 'synced', route: 'roles', inspectorOpen: true })],
  ];
  const ads = subAdsCell(f.sub_ads);
  return (
    <div class="ssub" role="row">
      <span class="ell" title={f.name}>{trackHead(f.name)}</span>
      <span class={`small ${l.cls}`}>{l.text}</span>
      <span class="row g6 minw0" aria-label={`Ads: ${ads.text}`}>
        <span class={`small ell ${ads.cls}`} title={ads.title}>{ads.text}</span>
        {ads.scan && <button class="df-btn btn-xs" type="button" title={ads.title} onClick={() => run('subtitle_ads_detect', { track: f.track, again: ads.scan === 'Scan again' }, `Scanning ${trackHead(f.name)} for ads`)}>{ads.scan}</button>}
      </span>
      <span class="row g4 end">{f.state === 'running' ? <button class="df-btn btn-xs" type="button" onClick={() => f.job && run('job_cancel', { id: f.job.id })}>Stop</button> : !f.waits_for && <Again items={again} />}</span>
    </div>
  );
}

function WhatRuns() {
  const s = useStore();
  const o = s.runOpts;
  const fits = (s.summary?.tracks ?? []).filter((t) => t.kind === 'audio');
  // The project's sync tolerance: saved at once, one undo step.
  const [tol, setTol] = useState<number | null>(null);
  useEffect(() => { call<{ settings: Record<string, any> }>('project_info').then((r) => setTol(r.settings.sync_tolerance_ms ?? 20)).catch(() => setTol(null)); }, [s.summary]);
  const [llm, setLlm] = useState<ClassifierStatus | null>(null);
  useEffect(() => { call<ClassifierStatus>('ad_classifier_status').then(setLlm).catch(() => setLlm(null)); }, []);
  const llmName = llm?.enabled ? (llm.model ?? llm.provider_label) : null;
  return (
    <section class="panel spanel" aria-label="What runs">
      <b class="h-heading">What runs</b>
      <label class="row g6"><input type="checkbox" checked={o.match} onChange={() => setRunOpts({ match: !o.match })} /> Match every dub to its base track</label>
      <label class="row g6 ind1 df-muted">Speed
        <select class="mini" aria-label="Speed strategy" value={o.speed} disabled={!o.match} onChange={(e) => setRunOpts({ speed: (e.target as HTMLSelectElement).value as any })}>
          {SPEED_WORDS.map(([v, l]) => <option value={v}>{l}</option>)}
        </select></label>
      <label class="row g6 ind1 df-muted">Small drift
        <select class="mini" aria-label="Small drift plan" value={o.drift} disabled={!o.match} onChange={(e) => setRunOpts({ drift: (e.target as HTMLSelectElement).value as any })}>
          {DRIFT_WORDS.map(([v, l]) => <option value={v}>{l}</option>)}
        </select></label>
      <span class="ind1"><ToleranceField ms={tol} frameMs={largestFrameMs(fits)} disabled={tol == null}
        onSet={async (v) => { if (await run('project_settings_set', { sync_tolerance_ms: v }, `Sync tolerance ${v} ms`) !== undefined) { setTol(v); void loadStep('sync'); } }} /></span>
      <label class="row g6"><input type="checkbox" checked={o.subs} onChange={() => setRunOpts({ subs: !o.subs })} /> Subtitles follow their audio, else the base's subtitles or speech</label>
      <label class="row g6"><input type="checkbox" checked={o.ads} onChange={() => setRunOpts({ ads: !o.ads })} /> Ads in the audio (whisper large-v3) and the subtitles</label>
      <label class="row g6 ind1 df-muted"><input type="checkbox" checked={o.llm && !!llmName} disabled={!o.ads || !llmName} onChange={() => setRunOpts({ llm: !o.llm })} />
        {llmName ? <>with the LLM ({llmName})</> : <>with the LLM (off in Settings)</>} · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); openSettings('classifier'); }}>Settings</a></label>
      <label class="row g6"><input type="checkbox" checked={o.ends} onChange={() => setRunOpts({ ends: !o.ends })} /> Sound where the base is silent (start and end)</label>
      <span class="df-faint">Changes apply to the next run; whisper runs one dub at a time.</span>
    </section>
  );
}

export function SyncScreen() {
  const s = useStore();
  const tracks = s.summary?.tracks ?? [];
  const fits = tracks.filter((t) => t.kind === 'audio');
  const subs = tracks.filter((t) => t.kind === 'subtitles');
  const states = fits.map((f) => rowState(f));
  const busy = states.some((x) => x === 'running' || x === 'queued') || subs.some((x) => x.state === 'running');
  const any = states.some((x) => x !== 'not_started');
  const baseAudio = (s.roles?.groups.find((g) => g.base)?.rows ?? []).filter((r) => r.kind === 'audio' && r.lang !== 'ukr');
  const otherBase = (f: FitSummary) => baseAudio.find((r) => r.track !== f.reference_track)?.name.replace(/ \(base\)$/, '').replace(/ audio$/, '') ?? null;
  const otherTrack = (f: FitSummary) => baseAudio.find((r) => r.track !== f.reference_track)?.track ?? null;
  const kept = keptBaseSubs(s.roles?.groups.flatMap((g) => g.rows) ?? []);
  return (
    <>
      <main class="content">
        <div class="screenhead">
          <div class="col g2 minw0"><h1 class="h-title-lg">{syncHeading(fits)}</h1>
            <span class="df-muted">Starts from Track roles. Nothing to do here; Check fills as dubs finish. A dub can be stopped, run again or synced by hand.</span></div>
          <span class="sp"></span>
          {!any && fits.length > 0 && <button class="df-btn df-btn--primary" type="button" onClick={() => startSync()}>Sync {fits.length} {fits.length === 1 ? 'dub' : 'dubs'}</button>}
          <button class={any ? 'df-btn df-btn--primary' : 'df-btn'} type="button" disabled={!states.some((x) => x === 'done')} onClick={() => go('check')}>Check what's done so far <span class="df-kbd">Ctrl+4</span></button>
          <button class="df-btn" type="button" disabled={!busy} onClick={stopAll}>Stop all</button>
        </div>
        <div class="screenbody sync-body">
          {!s.summary && <div class="empty"><span>Loading…</span></div>}
          {s.summary && !tracks.length && (
            <div class="panel empty-panel"><div class="empty">
              <span class="h-title ink">Nothing to sync.</span>
              <span>Give at least one dub the role Fit to the base, or a subtitle track the role Sync.</span>
              <button class="df-btn" type="button" onClick={() => go('roles')}>Go to Track roles <span class="df-kbd">Ctrl+2</span></button>
            </div></div>
          )}
          {tracks.length > 0 && (
            <div class="panel stable" role="table" aria-label="Sync of every dub">
              <div class="srow srow--head" role="row"><span>Dub</span>{STAGES.map((n) => <span>{STAGE_HEAD[n]}</span>)}<span>Result</span><span></span></div>
              {fits.map((f, i) => <DubRow f={f} state={states[i]} others={otherBase(f)} otherTrack={otherTrack(f)} />)}
              {(subs.length > 0 || kept) && <div class="ssub ssub--head sgroup section-label" role="row"><span>Subtitles · {subs.length}</span><span>Sync</span><span>Ads</span><span></span></div>}
              {subs.map((f) => <SubRow f={f} />)}
              {kept && <div class="ssub" role="row"><span class="df-muted">{kept}</span><span></span><span></span><span></span></div>}
            </div>
          )}
        </div>
      </main>
      {!s.inspectorOpen && (
      <aside class="inspector inspector--rail" aria-label="What runs, collapsed">
        <button class="tbtn" type="button" aria-label="Show What runs" onClick={() => set({ inspectorOpen: true })}>◂</button>
        <span class="section-label vertical">What runs</span>
      </aside>
    )}
      {s.inspectorOpen && (
        <aside class="sync-side" aria-label="What runs">
          {s.compact && <button class="tbtn" type="button" aria-label="Hide What runs" onClick={() => set({ inspectorOpen: false })}>▸ Hide</button>}
          <WhatRuns />
          <section class="panel spanel">
            <b class="h-heading">When a dub can't be matched</b>
            <span class="df-muted">Its row turns red with the reason in words and three ways on: against the other base track · a wider search · sync it by hand (Check → Match).</span>
          </section>
        </aside>
      )}
    </>
  );
}
