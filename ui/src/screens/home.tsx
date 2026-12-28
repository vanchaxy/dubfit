// Home: new film or episode project, new season,
// open a project or season, check an existing MKV against the rules, the
// missing-tools line and the recent projects and seasons with where each
// stands. The MKV check's result is its own screen (`rulecheck`), built
// from Mux's rule-check rows and the MediaInfo views. Step 1 is
// screens/intake.tsx.

import { useEffect } from 'preact/hooks';
import { call, CallError, pickPath } from '../bridge';
import { forgetRecent, go, loadRecent, loadTools, newProject, openProject, openSettings, toast } from '../actions';
import { checkSummary, checkText, checkView, recentRows, type CheckLine, type ReleaseCheckReply } from '../homewords';
import { packageRows } from '../words4';
import { get, set, useStore } from '../store';
import { openSeasonPath } from './season';
import { MiChecks, MiSummaryCard, MiText } from '../components/mediainfo';

/** Tools whose absence blocks something, missing or not working. */
function missingTools(): string[] {
  const t = get().tools;
  if (!t) return [];
  return packageRows(t)
    .filter((r) => (r.status === 'missing' || r.status === 'broken') && (r.required || /^Blocks:/.test(r.blocks)))
    .map((r) => r.name);
}

async function openAny() {
  const [p] = await pickPath('open_any', 'Open a project or season');
  if (!p) return;
  if (/\.dubseason$/i.test(p)) await openSeasonPath(p);
  else await openProject(p);
}

/** Check an existing MKV against the rules…: one or more files (a
 * season's files together), no project needed. */
export async function checkMkv() {
  const files = await pickPath('mkv', 'MKV files to check against the utp rules');
  if (!files.length) return;
  set((s) => ({ busy: s.busy + 1 }));
  try {
    const r = await call<ReleaseCheckReply>('release_check', { files });
    set({ ruleCheck: r });
    go('rulecheck');
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
  } finally {
    set((s) => ({ busy: s.busy - 1 }));
  }
}

export function Home() {
  const s = useStore();
  useEffect(() => {
    if (!get().tools) loadTools();
    loadRecent();
  }, []);
  const miss = s.tools ? missingTools() : [];
  const rows = recentRows(s.recentGlance ?? []);
  return (
    <main class="content home-v3">
      <div class="home-v3__body">
        <div class="home-v3__left">
          <h1 class="h-title-lg m0">Dub Fitter</h1>
          <button class="df-btn df-btn--primary home-v3__btn" type="button" onClick={newProject}>New film or episode project…</button>
          <button class="df-btn home-v3__btn" type="button" onClick={() => go('season')}>New season…</button>
          <button class="df-btn home-v3__btn" type="button" onClick={openAny}>Open a project or season…</button>
          <button class="df-btn home-v3__btn" type="button" title="Check any MKV against the utp rules without a project" onClick={checkMkv}>Check an existing MKV against the rules…</button>
          {miss.length > 0 && (
            <div class="home-v3__warn" role="status">
              {miss.length} {miss.length === 1 ? 'tool' : 'tools'} missing: {miss.join(', ')} — <a class="acc" href="#" onClick={(e) => { e.preventDefault(); openSettings('tools'); }}>Get missing tools…</a>
            </div>
          )}
        </div>
        <section class="panel home-v3__recent" aria-label="Recent">
          <div class="home-v3__rhead"><b>Recent</b></div>
          {s.recentGlance === null && <div class="home-v3__row"><span></span><span class="df-caption">Reading…</span></div>}
          {s.recentGlance !== null && !rows.length && <div class="empty">No projects yet. Start a new film or season.</div>}
          {rows.map((r) => (
            <div class={r.missing ? 'home-v3__row home-v3__row--gone' : 'home-v3__row'} role="button" tabIndex={0} title={r.path}
              onClick={() => !r.missing && (r.season ? openSeasonPath(r.path) : openProject(r.path))}
              onKeyDown={(e) => { if ((e.key === 'Enter' || e.key === ' ') && !r.missing) { e.preventDefault(); if (r.season) openSeasonPath(r.path); else openProject(r.path); } }}>
              <span class="df-caption">{r.kind}</span>
              <span class="ell"><b>{r.name}</b><span class="df-caption ell home-v3__folder">{r.folder}</span></span>
              <span class={`small ${r.cls}`}>{r.state}</span>
              <span class="row g6"><span class="df-caption">{r.when}</span>{r.missing && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={(e) => { e.stopPropagation(); forgetRecent(r.path); }}>Remove</button>}</span>
            </div>
          ))}
        </section>
      </div>
    </main>
  );
}

// ------------------------------------------------------------ the MKV check

function Lines({ lines, none }: { lines: CheckLine[]; none?: string }) {
  if (!lines.length) return none ? <div class="rline"><span class="ok">✓</span><span class="grow">{none}</span></div> : null;
  return <>{lines.map((l) => <div class="rline" title={`${l.rule}: ${l.detail}`}><span class={l.cls}>{l.glyph}</span><span class={`grow ${l.cls}`}>{l.text} <span class="df-caption">· {l.rule}</span></span></div>)}</>;
}

async function saveText() {
  const r = get().ruleCheck;
  if (!r) return;
  const first = r.files[0]?.file_name.replace(/\.mkv$/i, '') ?? 'files';
  const [p] = await pickPath('save_text', 'Save the rule check as text', `${first}.rule-check.txt`);
  if (!p) return;
  try {
    await call('app_save_text', { path: p, text: checkText(r) });
    toast(`Saved ${p.split(/[\\/]/).pop()}`);
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
  }
}

export function RuleCheckScreen() {
  const s = useStore();
  const r = s.ruleCheck;
  if (!r) {
    return (
      <main class="content"><div class="screenbody"><div class="panel empty-panel"><div class="empty">
        <span class="h-title ink">No file checked yet.</span>
        <button class="df-btn df-btn--primary" type="button" onClick={checkMkv}>Check an existing MKV against the rules…</button>
      </div></div></div></main>
    );
  }
  const sum = checkSummary(r);
  return (
    <main class="content">
      <div class="screenhead">
        <div class="col g2 grow">
          <h1 class="h-title-lg">Check against the utp rules — {r.files.length} {r.files.length === 1 ? 'file' : 'files'}</h1>
          <span class={sum.cls}>{sum.cls === 'ok' ? '✓ ' : '× '}{sum.text}<span class="df-muted"> · read only: nothing is written next to the files</span></span>
        </div>
        <button class="df-btn" type="button" onClick={() => go('home')}>← Home</button>
        <button class="df-btn" type="button" onClick={checkMkv}>Check other files…</button>
        <button class="df-btn df-btn--primary" type="button" onClick={saveText}>Save as text…</button>
      </div>
      <div class="screenbody scroll rulecheck">
        {r.season.length > 0 && (
          <section class="panel mux-sec" aria-label="Across the files">
            <b>Across the files (a season)</b>
            <Lines lines={r.season.map((f) => ({ glyph: f.severity === 'error' ? '×' : f.severity === 'warn' ? '!' : 'i', cls: f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'acc', text: f.plain, rule: f.rule, detail: f.message }))} />
          </section>
        )}
        {r.files.map((f) => {
          const v = checkView(f);
          return (
            <section class="rulecheck__file" aria-label={v.name}>
              <div class="rulecheck__cols">
                <div class="col g10 rulecheck__rules">
                  <section class="panel mux-sec">
                    <div class="row g8 wrap"><b class="h-heading brk">{v.name}</b><span class={v.head.cls}>{v.head.text}</span></div>
                    <span class="df-caption brk">{v.release}</span>
                    <span class="df-caption df-mono brk">{v.path}</span>
                  </section>
                  <section class="panel mux-sec" aria-label="General">
                    <b>General</b>
                    <Lines lines={v.general} none="Nothing about the file as a whole" />
                  </section>
                  <section class="panel mux-sec" aria-label="Tracks">
                    <b>Tracks</b>
                    {v.tracks.map((t) => (
                      <div class="rulecheck__track">
                        <span class="df-mono small brk">{t.head}</span>
                        <Lines lines={t.lines} none="no findings" />
                      </div>
                    ))}
                  </section>
                </div>
                <div class="col g10 rulecheck__mi">
                  {v.mediainfo ? (
                    <>
                      <MiSummaryCard sum={v.mediainfo.summary} />
                      <MiChecks checks={v.mediainfo.checks ?? []} />
                      <MiText text={v.mediainfo.text ?? ''} canSave={false} />
                    </>
                  ) : (
                    <section class="panel mux-sec"><div class="rline"><span class="warn">!</span><span class="grow">{v.mediainfoNote ?? 'No MediaInfo for this file.'}</span>
                      <button class="df-btn btn-sm" type="button" onClick={() => openSettings('tools')}>Settings → Tools</button></div></section>
                  )}
                </div>
              </div>
            </section>
          );
        })}
      </div>
    </main>
  );
}
