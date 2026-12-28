// Step 5 Render + QC: every dub's
// render state and checks in one table, the selected cell's lines with
// their actions beside the dub's plan, the processing log, and Render N
// changed dubs… / Render all N again… under one approval.

import { askConfirm, askText } from '../ask';
import { useEffect, useState } from 'preact/hooks';
import { call, copyText } from '../bridge';
import { askApproval, go, refresh, run, toast, trackHead } from '../actions';
import type { QcBed, QcLine, QcStretch, RenderFit, SubRender } from '../model';
import { set, useStore } from '../store';
import { at, pieceWords, planSentence, secs } from '../words';
import { bedCalls, bedKeepCall, bedRow, cellOf, changedFits, checkColumns, checkCue, encoderHead, headButtons, momentAt, muxWaits, planCaption, provenanceAll, reencodedWords, stateWords, stretchRow, subAdsLine, subCuesLine, subFontsLine, subSyncLine, subTitleLine, syncParts } from '../renderwords';
import { driftSentence, partBars, planCards, type DriftPlans } from '../drift';
import { showOnTimeline } from './check';
import { load as loadEditor, setEd } from '../editor/state';
import { selectCue, setCueQuery } from '../editor/subs';
import { moments } from './decision';
import { openMoment } from './checkleft';

const GLYPH = { pass: ['ok', '✓ Pass'], info: ['acc', 'i Info'], warn: ['warn', '! Warn'], fail: ['err', '× Fail'] } as const;

async function showAt(t: number, b?: number) {
  await loadEditor();
  showOnTimeline(undefined, t, b ?? t);
  go('check');
}

/** Opens a Check moment (the line's "Moment N"). */
async function openInCheck(key: string) {
  go('check');
  await loadEditor();
  const m = moments().find((x) => x.key === key);
  if (m) openMoment(m);
}

/** One dub again, under the one render approval. */
export async function renderFit(f: RenderFit) {
  await askApproval('render_all', { tracks: [f.track] });
}

/** Several dubs (or every one) under one approval; its dialog opens at once. */
export async function renderAllFits(tracks?: string[]) {
  await askApproval('render_all', tracks ? { tracks } : {});
}

/** "Smooth this join" with its cost before the click (join_smooth
 * preview: nothing changes until it is clicked). */
function SmoothButton({ f, t, many }: { f: RenderFit; t: number; many: boolean }) {
  const [cost, setCost] = useState<number | null>(null);
  useEffect(() => {
    let live = true;
    call<any>('join_smooth', { track: f.track, at: t, preview: true }).then((r) => live && setCost(r.delta_secs ?? 0)).catch(() => live && setCost(null));
    return () => { live = false; };
  }, [f.track, t, f.rendered?.ts]);
  const smooth = async () => {
    const r = await run<any>('join_smooth', { track: f.track, at: t });
    if (r) toast(`The join at ${at(t)} is smoothed on the next render (+${secs(r.delta_secs ?? 0)} re-encoded)`);
  };
  return (
    <button class="df-btn btn-sm" type="button" title={cost !== null ? `Re-encodes ${secs(cost)} more around the join on the next render` : ''} onClick={smooth}>
      Smooth this join{many ? ` at ${at(t)}` : ''}{cost !== null && <span class="cost">+{secs(cost)}</span>}
    </button>
  );
}

function QcRow({ l, f }: { l: QcLine; f: RenderFit }) {
  const [cls, word] = GLYPH[l.status];
  const list = moments();
  const links = [...new Map(l.at_secs.map((t) => momentAt(list, f.track, t)).filter((m) => m).map((m) => [m!.key, m!])).values()].slice(0, 3);
  return (
    <div class={`rqc rqc--${l.status}`}>
      <span class={`${cls} rqc__name`}>{word}</span>
      <span class="grow"><b>{l.name}</b> — {l.text}{l.limit && l.status !== 'pass' && l.status !== 'info' ? <span class="df-caption"> (limit {l.limit})</span> : null}</span>
      <span class="row g6 wrap">
        {l.actions.includes('smooth_join') && l.at_secs.slice(0, 2).map((t) => <SmoothButton f={f} t={t} many={l.at_secs.length > 1} />)}
        {l.actions.includes('rerender') && <button class="df-btn btn-sm" type="button" onClick={() => renderFit(f)}>Render again…</button>}
        {l.actions.includes('pad_silence') && f.tail_review != null && <button class="df-btn btn-sm" type="button" title="Keeps the dub's own end and adds silence up to the video's end (silence frames, nothing re-encoded); render again afterwards" onClick={() => padSilence(f)}>Pad with silence to the video's end</button>}
        {links.map((m) => <a class="acc" href="#" title={`Open moment ${m.n} in Check`} onClick={(e) => { e.preventDefault(); openInCheck(m.key); }}>Moment {m.n}</a>)}
        {!links.length && l.actions.includes('review') && <a class="acc" href="#" onClick={(e) => { e.preventDefault(); go('check'); }}>Review in Check</a>}
        {!links.length && l.actions.includes('show') && l.at_secs[0] !== undefined && <a class="acc" href="#" onClick={(e) => { e.preventDefault(); showAt(l.at_secs[0]); }}>Show</a>}
      </span>
      {syncParts(l) && <span class="rqc__sub df-caption">{syncParts(l)}</span>}
      {(l.beds ?? []).map((b) => ({ b, row: bedRow(b) })).filter((x) => x.row.state !== 'hidden').map(({ b, row }) => {
        const m = momentAt(list, f.track, b.start_secs + 0.05);
        const c = bedCalls(f.track, b);
        if (row.state === 'kept') {
          return (
            <span class="rqc__sub row g6 wrap">
              <span class="small ok grow">{row.text}</span>
              <button class="df-btn btn-xs" type="button" title="Take the keep back: the level change is a finding again" onClick={() => keepBed(f, b, null)}>Undo keep</button>
            </span>
          );
        }
        return (
          <span class="rqc__sub row g6 wrap">
            <span class="small grow">{b.words}{row.stale && <span class="df-caption warn"> — {row.stale}</span>}</span>
            <button class="df-btn btn-xs" type="button" title="Sets this bed's level to the dub's own level over the same span (one undo step); render again to check" onClick={async () => { const r = await run<any>(c.match.tool, c.match.args); if (r) toast(`${b.match_words}: render again to check it`); }}>{b.match_words}</button>
            <button class="df-btn btn-xs" type="button" title="150 ms fades on both edges" onClick={async () => { const r = await run<any>(c.fades.tool, c.fades.args); if (r) toast('Longer fades: render again to check them'); }}>Longer fades</button>
            <button class="df-btn btn-xs" type="button" title="A natural change (a song starting here): kept with your reason, stored with this piece; later renders and the mux use it" onClick={() => keepBed(f, b, '')}>Keep: natural change</button>
            {m && <a class="acc" href="#" onClick={(e) => { e.preventDefault(); openInCheck(m.key); }}>Moment {m.n}</a>}
          </span>
        );
      })}
      {(l.stretches ?? []).map((st) => {
        const row = stretchRow(st);
        const m = momentAt(list, f.track, st.start_secs + 0.05);
        return (
          <span class="rqc__sub row g6 wrap">
            <span class={`small ${row.cls} grow`}>{row.text}</span>
            {row.buttons.map((b) => (
              <button class="df-btn btn-xs" type="button" disabled={!b.enabled} title={b.title} onClick={() => stretchAction(b.key, st, f, m?.key ?? null)}>{b.label}</button>
            ))}
          </span>
        );
      })}
    </div>
  );
}

/** "Keep: natural change" with its reason, or its Undo (`reason` null):
 * stored with the fill or mute in the project, one undo step. */
async function keepBed(f: RenderFit, b: QcBed, reason: string | null) {
  let why = reason;
  if (why !== null) {
    why = await askText({ title: 'Keep this level change?', body: 'A natural change, such as a song or a scene starting here. Your reason is kept with this piece; later renders and the mux use it.', ok: 'Keep', text: { label: 'Why', value: 'A natural change', required: true } });
    if (!why) return;
  }
  const c = bedKeepCall(f.track, b, why);
  const r = await run<any>(c.tool, c.args);
  if (r !== undefined) { toast(why === null ? 'The keep is taken back' : 'Kept as a natural change, with your reason — Ctrl+Z undoes it'); refresh(); }
}

/** A stretch row's buttons: its moment in Check, find again on
 * it, or keep it as it is with a reason. */
async function stretchAction(key: 'show' | 'rematch' | 'accept', st: QcStretch, f: RenderFit, moment: string | null) {
  if (key === 'show') return moment ? openInCheck(moment) : showAt(st.start_secs);
  if (key === 'rematch') {
    const r = await run<any>('sync_rematch', { track: f.track, start: st.start_secs, end: st.end_secs }, 'Finding the sync again on this stretch');
    if (r) toast('Found again on the stretch; render again to check it.');
    return;
  }
  if (st.review == null) return;
  const why = await askText({ title: 'Keep this stretch as it is?', body: 'Your reason is kept with its moment in Check.', ok: 'Keep as is', text: { label: 'Why', required: true } });
  if (!why) return;
  const r = await run<any>('review_accept', { track: f.track, item: st.review, option: 'keep', reason: why });
  if (r !== undefined) { toast('Kept as it is, with your reason'); refresh(); }
}

/** The outro decision becomes "the dub's end, then silence to the video's end". */
async function padSilence(f: RenderFit) {
  const r = await run<any>('review_accept', { track: f.track, item: f.tail_review, option: 'keep_silence' });
  if (r !== undefined) { toast("The track now ends with silence up to the video's end. Render again to apply it."); refresh(); }
}

/** Switches the open project from the stand-in to the real encoders. */
async function useRealEncoder() {
  const r = await run<any>('project_settings_set', { encoder: 'real' });
  if (r) { toast('This project now uses the real encoders. Render again to replace the test renders.'); refresh(); }
}

/** Re-derives the fit with another drift plan or limit. */
async function rederive(f: RenderFit, plan: string | null, limit: number | null) {
  if (!(await askConfirm({ title: 'Derive the fit again?', body: 'The fit is derived again with this plan; its review decisions start over.', ok: 'Derive again' }))) return;
  const args: Record<string, unknown> = { track: f.track };
  if (plan) args.drift_plan = plan;
  if (limit != null) args.sync_tolerance_ms = limit;
  const r = await run<any>('analyze_sync', args, 'Deriving the fit again');
  if (r) toast('The fit is derived again; check its decisions, then render.');
}

/** Small drift: Frame copy vs Full re-encode, the sync limit, and
 * the sync per part. */
function DriftChoice({ f, d }: { f: RenderFit; d: DriftPlans }) {
  const [limit, setLimit] = useState(String(Math.round(d.limit_ms)));
  useEffect(() => setLimit(String(Math.round(d.limit_ms))), [d.limit_ms]);
  const cards = planCards(d);
  const bars = partBars(d);
  const commitLimit = () => {
    const v = Number(limit);
    if (!isFinite(v) || v < 0 || v > 100) { toast('Sync tolerance: 0 to 100 ms', true); setLimit(String(Math.round(d.limit_ms))); return; }
    if (Math.abs(v - d.limit_ms) > 0.01) rederive(f, null, v);
  };
  return (
    <section class="col g8 drift-plans" aria-label="Plan choice">
      <div class="row g6 wrap"><span class="h-heading">Small-drift plan</span><span class="df-caption grow">{driftSentence(d)}</span>
        <label class="row g6" title="The project's sync tolerance: also the predicted sync's and QC's limit"><span class="df-muted">Sync tolerance</span>
          <input class="input input--mono" style={{ width: '64px' }} inputMode="numeric" value={limit} aria-label="Sync tolerance in milliseconds"
            onInput={(e) => setLimit((e.target as HTMLInputElement).value)} onBlur={commitLimit} onKeyDown={(e) => { if (e.key === 'Enter') commitLimit(); }} /><span class="df-muted">ms</span></label></div>
      <div class="drift-cards" role="radiogroup" aria-label="Plan">
        {cards.map((c) => (
          <div class={c.on ? 'plan plan--on' : 'plan'} role="radio" aria-checked={c.on} tabIndex={0}
            onClick={() => { if (!c.on) rederive(f, c.key, null); }} onKeyDown={(e) => { if ((e.key === 'Enter' || e.key === ' ') && !c.on) { e.preventDefault(); rederive(f, c.key, null); } }}>
            <div class="row g6"><span class="df-radio" style={c.on ? { border: '4px solid var(--accent)' } : undefined}></span><span class="h-heading">{c.title}</span>
              {c.suggested && <span class="df-chip chip-suggested">suggested</span>}<span class="sp"></span>
              <span class={c.chip.ok ? 'df-chip df-chip--ok' : 'df-chip df-chip--warn'}><span class="df-glyph">{c.chip.ok ? '✓' : '!'}</span>{c.chip.text}</span></div>
            <span>{c.numbers}</span>
            <span class="df-caption">{c.caption}</span>
          </div>
        ))}
      </div>
      {bars.length > 0 && (
        <div class="drift-parts" aria-label="Sync per part">
          <div class="row g6"><span class="h-heading">Sync per part — frame copy plan</span><span class="df-caption">drift across the part before (outline) and after centring (filled)</span></div>
          <div class="drift-parts__grid">
            {bars.map((b) => (
              <div class="col g4">
                <span class="row g6"><b>Part {b.n}</b><span class="df-caption">{b.range}</span></span>
                <div class="drift-bar">
                  <span class="drift-bar__before" style={{ width: b.before }}></span>
                  <span class={b.over ? 'drift-bar__after over' : 'drift-bar__after'} style={{ width: b.after }}></span>
                  <span class="drift-bar__limit" style={{ left: b.limit }} title={`${Math.round(d.limit_ms)} ms limit`}></span>
                </div>
                <span class="df-caption">{b.text}</span>
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}

/** The dub's plan: copied / re-encoded with
 * the pieces and their reasons, the encoder, the drift cards, blockers. */
function PlanPanel({ f }: { f: RenderFit }) {
  const p = f.plan;
  const rendering = f.state === 'rendering';
  const blocked = f.blocked ?? [];
  const rt = f.runtime_secs || 1;
  const pieces = p?.pieces ?? [];
  return (
    <section class="panel rsec" aria-label={`${f.name}: the plan`}>
      <div class="rsec__head"><b>{trackHead(f.name)} · the plan</b><span class="df-caption ell">{planCaption(f)}</span>
        {f.encoder?.stand_in && <span class="df-chip df-chip--warn" title="This project is set to the test stand-in encoder (its own setting, not the Defaults)">test stand-in — not for release</span>}</div>
      <div class="rsec__body">
        {p && !p.whole_track && (
          <>
            <div>Copied without re-encoding: <b class="df-tc">{at(p.copied_secs ?? 0)}</b> · {p.reencoded_secs > 0
              ? <span class="warn">re-encoded {secs(p.reencoded_secs)} ({p.percent.toFixed(2)} %) in {pieces.length} {pieces.length === 1 ? 'piece' : 'pieces'}</span>
              : <span class="ok">nothing re-encoded</span>}</div>
            <div class="copybar" role="img" aria-label={`${(100 - p.percent).toFixed(2)} percent copied, ${p.percent.toFixed(2)} percent re-encoded`}>
              {pieces.map((x) => <span style={{ left: `${(x.start_secs / rt) * 100}%`, width: `max(2px, ${(x.secs / rt) * 100}%)` }}></span>)}
            </div>
            {pieces.map((x) => (
              <div class="rline"><span class="warn">▮</span><span class="grow">{pieceWords(x)}</span>
                <span class="df-caption">{f.encoder?.words}</span>
                <a class="acc" href="#" onClick={(e) => { e.preventDefault(); showAt(x.start_secs, x.end_secs); }}>Show</a></div>
            ))}
            {(p.cuts ?? []).map((c) => (
              <div class="rline"><span class="ok">✓</span><span class="grow">{c.category && c.category !== 'not an ad' ? `${c.category.charAt(0).toUpperCase() + c.category.slice(1)}` : 'Cut'} at {at(c.at_secs)} ({secs(c.secs)}) on audio frames — no re-encoding</span>
                <a class="acc" href="#" onClick={(e) => { e.preventDefault(); showAt(c.at_secs); }}>Show</a></div>
            ))}
          </>
        )}
        {p && p.whole_track && <div class="warn">{planSentence(f)}</div>}
        {f.drift && !rendering && <DriftChoice f={f} d={f.drift} />}
        {!f.drift && p && <div class="df-caption">Small-drift plan (frame copy vs full re-encode, sync limit) shows here when a dub drifts — this one doesn't.</div>}
        {!p && f.state === 'not_analyzed' && <div class="df-muted">Sync it first (step 3).</div>}
        {!rendering && f.error && (
          <div class="rline" role="alert"><span class="err">×</span><span class="grow err">{f.error}</span>
            {f.error_tools && <button class="df-btn btn-sm" type="button" onClick={() => go('settings')}>Settings → Tools</button>}</div>
        )}
        {blocked.map((b) => (
          <div class="rline"><span class="err">■</span><span class="grow err">{b.text}</span>
            {b.action && <button class="df-btn btn-sm" type="button" onClick={() => go(b.action!.step ? 'check' : 'settings')}>{b.action.label === 'Review' ? 'Check' : b.action.label}</button>}</div>
        ))}
      </div>
    </section>
  );
}

/** The selected cell's lines, or every check of the dub. */
function LinesPanel({ f, check, setCheck }: { f: RenderFit; check: string | null; setCheck: (c: string | null) => void }) {
  const lines = (f.qc?.lines ?? []).filter((l) => !check || l.name === check).sort((a, b) => ['fail', 'warn', 'info', 'pass'].indexOf(a.status) - ['fail', 'warn', 'info', 'pass'].indexOf(b.status));
  return (
    <section class="panel rsec" aria-label="Checks">
      <div class="rsec__head"><b>{trackHead(f.name)} · {check ?? 'every check'}</b>
        <span class="df-caption ell">{check ? '— the selected cell;' : '— click a cell for one check'}</span>
        {check && <a class="acc df-caption" href="#" onClick={(e) => { e.preventDefault(); setCheck(null); }}>every check</a>}</div>
      <div class="rsec__body">
        {f.changed_since && <div class="rline"><span class="warn">!</span><span class="grow warn">Changed since this render ({f.changed_since.words}): these checks are the old render's. Render it again.</span></div>}
        {!f.qc && <div class="rline"><span class="df-faint">○</span><span class="df-muted">{f.state === 'rendering' ? 'The checks run after the render.' : 'The checks run after every render.'}</span></div>}
        {lines.map((l) => <QcRow l={l} f={f} />)}
        {f.qc && check && !lines.length && <div class="rline"><span class="df-faint">·</span><span class="df-muted">Not checked for this dub.</span></div>}
        <div class="df-caption">A failing check blocks the mux; you can still mux with a reason (asked in the mux approval).</div>
      </div>
    </section>
  );
}

function CheckTable({ fits, sel, check, pick }: { fits: RenderFit[]; sel?: RenderFit; check: string | null; pick: (track: string, check: string | null) => void }) {
  const cols = checkColumns(fits);
  return (
    <div class="panel rtable-wrap">
      <table class="rtable">
        <thead><tr><th>Dub</th><th class="rtable__state">Render</th><th class="num">Re-encoded</th>
          {cols.map((c) => <th class="rtable__chk" title={c.name}>{c.name}</th>)}<th><span class="sr-only">Actions</span></th></tr></thead>
        <tbody>
          {fits.map((f) => {
            const st = stateWords(f);
            const p = f.plan;
            return (
              <tr class={sel?.track === f.track ? 'on' : ''} onClick={() => pick(f.track, null)}>
                <td><div class="b ell" title={f.name}>{trackHead(f.name)}</div>{f.encoder?.stand_in && <div class="df-caption warn">test encoder — not for release</div>}</td>
                <td class="rtable__state"><div class={`df-caption ${st.busy ? 'acc' : st.changed ? 'warn' : f.error || f.blocked?.length ? 'err' : ''}`} title={f.changed_since?.words}>{st.text}</div>
                  {st.busy && <div class="rbar"><i style={{ width: `${st.pct}%` }} class="rbar__busy"></i></div>}</td>
                <td class={`num df-mono small ${p?.reencoded_secs ? 'warn' : 'df-muted'}`}>{reencodedWords(f)}</td>
                {cols.map((c) => {
                  const x = cellOf(f, c.name);
                  const on = sel?.track === f.track && check === c.name;
                  return <td class="rtable__chk"><button type="button" class={`rcell rcell--${x.state}${on ? ' on' : ''}${st.changed ? ' rcell--old' : ''}`} title={x.tip} aria-label={`${f.name}, ${c.name}: ${x.tip}`}
                    onClick={(e) => { e.stopPropagation(); pick(f.track, c.name); }}>{x.glyph}</button></td>;
                })}
                <td class="end">{f.state === 'rendering' && f.job
                  ? <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={(e) => { e.stopPropagation(); run('job_cancel', { id: f.job!.id }); }}>Cancel</button>
                  : <button class="df-btn btn-sm" type="button" disabled={(f.blocked ?? []).length > 0 || f.state === 'not_analyzed'} title={(f.blocked ?? []).map((b) => b.text).join(' ')}
                    onClick={(e) => { e.stopPropagation(); renderFit(f); }}>{f.rendered ? 'Again…' : 'Render…'}</button>}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <div class="rtable__legend df-caption"><b class="ok">✓</b> passes · <b class="acc">i</b> info · <b class="warn">!</b> look at it · <b class="err">×</b> blocks the mux · <b class="df-muted">·</b> not checked yet · "changed" = edited in Check since this render, its checks are old</div>
    </div>
  );
}

/** Show in Check: the Cues tab of the track, its first cue of the check
 * selected (the flagged ones listed with "!"). */
async function showCue(track: string, cue: number | null, flagged: boolean) {
  go('check');
  await loadEditor();
  setEd({ bottom: 'cues' });
  setCueQuery(flagged ? '!' : '');
  selectCue(`subs:${track}`, cue, true);
}

/** One subtitle track: what the mux writes and why. */
function SubRow({ r }: { r: SubRender }) {
  const ads = subAdsLine(r);
  const fonts = subFontsLine(r);
  return (
    <div class="rsub" role="listitem" aria-label={r.name}>
      <div class="row g8 wrap">
        <b class="ell" title={r.name}>{trackHead(r.name)}</b>
        <span class="df-chip">{r.format}</span>
        <span class={r.write === 'rewritten' ? 'df-chip df-chip--info' : 'df-chip'} title={r.write_words}>{r.write}</span>
        <span class="df-caption grow ell" title="Its title and flags in the release">{subTitleLine(r)}</span>
        {r.changed_since && <span class="warn small" title="Changed in Check since the last mux: mux again to write it">changed since the mux: {r.changed_since}</span>}
      </div>
      <div class="rsub__lines">
        <span class="df-muted">Sync</span><span>{subSyncLine(r)}</span>
        <span class="df-muted">Cues</span><span>{subCuesLine(r)}</span>
        {r.edited?.map((e) => <><span></span><span class="small" lang="uk">✎ #{e.cue} “{e.text.replace(/\n/g, ' / ')}” — <span class="df-muted">Was: {(e.was ?? '').replace(/\n/g, ' / ')}</span> <a class="acc" href="#" onClick={(ev) => { ev.preventDefault(); void showCue(r.track, e.cue, false); }}>Show</a></span></>)}
        {r.deleted?.map((e) => <><span></span><span class="small" lang="uk"><s class="df-muted">#{e.cue} “{e.text.replace(/\n/g, ' / ')}”</s> deleted</span></>)}
        <span class="df-muted">Ads</span><span class={ads.cls}>{ads.text}</span>
        {(r.checks ?? []).map((c, i) => <><span class="df-muted">{i === 0 ? 'Checks' : ''}</span><span class={c.level === 'warn' ? 'warn' : 'df-muted'}>{c.level === 'warn' ? '! ' : 'i '}{c.words}
          {c.kind !== 'fonts' && c.kind !== 'image' && c.kind !== 'stale' && <> <a class="acc" href="#" onClick={(ev) => { ev.preventDefault(); void showCue(r.track, checkCue(c), c.kind !== 'empty'); }}>Show in Check</a></>}
          {c.kind === 'fonts' && <> <a class="acc" href="#" onClick={(ev) => { ev.preventDefault(); go('mux'); }}>Fonts on Mux</a></>}</span></>)}
        {!(r.checks ?? []).length && !r.image && <><span class="df-muted">Checks</span><span class="ok">✓ no overlaps, cut cues, order or empty cues; fonts found</span></>}
        <span class="df-muted">Written</span><span>{r.write_words}</span>
        {fonts && <><span class="df-muted">Fonts</span><span class="small">{fonts}</span></>}
      </div>
    </div>
  );
}

/** Render's Subtitles section: one row per subtitle track. */
function SubsSection({ rows }: { rows: SubRender[] }) {
  if (!rows.length) return null;
  return (
    <section class="panel rsec" aria-label="Subtitles">
      <div class="rsec__head"><b>Subtitles · {rows.length}</b><span class="df-caption grow">what the mux writes for each subtitle track — subtitle changes never re-encode audio</span></div>
      <div class="col g8" role="list">{rows.map((r) => <SubRow r={r} />)}</div>
    </section>
  );
}

export function RenderScreen() {
  const s = useStore();
  const ov = s.renderOv;
  const fits = ov?.fits ?? [];
  const [check, setCheck] = useState<string | null>(null);
  const sel = fits.find((f) => f.track === s.renderSel) ?? fits.find((f) => f.qc?.overall === 'fail') ?? fits.find((f) => f.qc) ?? fits[0];
  const rendering = fits.filter((f) => f.state === 'rendering');
  const waits = muxWaits(fits);
  const allRendered = fits.length > 0 && fits.every((f) => f.rendered);
  const btn = headButtons(fits);
  const enc = encoderHead(fits);
  const pick = (track: string, c: string | null) => { set({ renderSel: track }); setCheck(c); };
  const prov = provenanceAll(fits);
  const progress = fits.length ? Math.round((fits.reduce((a, f) => a + (f.state === 'rendering' && f.job ? f.job.progress : f.rendered ? 1 : 0), 0) / fits.length) * 100) : 0;
  return (
    <main class="content">
      <div class="screenhead">
        <div class="col g2 grow">
          <h1 class="h-title-lg">Render + QC{fits.length ? ` — ${fits.length} ${fits.length === 1 ? 'dub' : 'dubs'}` : ''}</h1>
          <span class="df-muted">Copied where possible, re-encoded only where it must be; each dub is checked as soon as it is rendered. Encoder: <span class={enc.standIn || enc.missing ? 'warn' : ''}>{enc.text}</span> — <a class="acc" href="#" onClick={(e) => { e.preventDefault(); set({ settingsTab: 'tools' }); go('settings'); }}>Settings</a>
            {enc.standIn && <> · <a class="acc" href="#" title="Switch this project to qaac / Dolby (DEE) / eac3to by format; render again afterwards" onClick={(e) => { e.preventDefault(); useRealEncoder(); }}>Use the real encoders</a></>}</span>
        </div>
        {rendering.length > 0 && <div class="col g2 rprog"><span class="df-caption">{fits.filter((f) => f.rendered).length} of {fits.length} rendered · {rendering.length} rendering</span><div class="rbar"><i class="rbar__busy" style={{ width: `${progress}%` }}></i></div></div>}
        {rendering.length > 0 && <button class="df-btn" type="button" onClick={() => rendering.forEach((f) => f.job && run('job_cancel', { id: f.job.id }))}>Cancel the rest</button>}
        {btn.changed > 0 && <button class="df-btn df-btn--primary" type="button" onClick={() => renderAllFits(changedFits(fits).map((f) => f.track))}>
          Render {btn.changed} {btn.anyRendered ? 'changed ' : ''}{btn.changed === 1 ? 'dub' : 'dubs'}…</button>}
        {btn.all > 0 && btn.anyRendered && <button class="df-btn" type="button" disabled={rendering.length > 0} onClick={() => renderAllFits()}>Render all {btn.all} again…</button>}
        <button class={btn.changed ? 'df-btn' : 'df-btn df-btn--primary'} type="button" disabled={!!waits || !allRendered} title={waits ? `Mux waits for: ${waits}` : 'Every dub is rendered and its checks pass'} onClick={() => go('mux')}>
          Continue to Mux <span class="df-kbd">Ctrl+6</span>
        </button>
      </div>
      {!ov && <div class="screenbody"><div class="empty"><span>Loading…</span></div></div>}
      {ov && !fits.length && (
        <div class="screenbody"><div class="panel empty-panel"><div class="empty">
          <span class="h-title ink">Nothing to render.</span><span>Give a dub the role Fit in Track roles, then sync and check it.</span>
          <button class="df-btn" type="button" onClick={() => go('roles')}>Go to Track roles <span class="df-kbd">Ctrl+2</span></button>
        </div></div></div>
      )}
      {ov && fits.length > 0 && (
        <div class="screenbody col g12 render-body">
          <CheckTable fits={fits} sel={sel} check={check} pick={pick} />
          {waits && <div class="rline"><span class="warn">!</span><span class="grow">Mux waits for: {waits}</span></div>}
          {sel && (
            <div class="render-detail">
              <LinesPanel f={sel} check={check} setCheck={setCheck} />
              <PlanPanel f={sel} />
            </div>
          )}
          <SubsSection rows={ov.subtitles ?? []} />
          {prov.lines.length > 0 && (
            <section class="panel rsec" aria-label="Processing log">
              <div class="rsec__head"><b>Processing log</b><span class="df-caption grow">for the release description · Ukrainian · one line per dub</span>
                <button class="df-btn btn-sm" type="button" onClick={() => { copyText(prov.all); toast(`${prov.lines.length} description ${prov.lines.length === 1 ? 'line' : 'lines'} copied`); }}>Copy all {prov.lines.length}</button></div>
              {prov.lines.map((l) => (
                <div class="rprov"><span class="df-muted ell" title={l.name}>{trackHead(l.name)}{l.standIn ? ' · test encoder' : ''}</span>
                  <span class="uk df-mono small grow" lang="uk">{l.line}</span>
                  <button class="df-btn btn-sm" type="button" onClick={() => { copyText(l.line); toast('Description line copied'); }}>Copy</button></div>
              ))}
            </section>
          )}
        </div>
      )}
    </main>
  );
}

