// Check's decision inspector: the opened moment's words, its dubs with
// their numbers, "Do it in", the options with their cost (previewed first),
// Edges, Bed level and fades, Before / after, Base then each dub,
// Confirm (one undo step in every dub ticked), Unconfirm, Keep it
// in one dub…; the ad corpus note, the subtitle-ad body, the end-of-track
// options, the Accept all summary and the act-break pauses card.

import { askText } from '../ask';
import { useEffect, useState } from 'preact/hooks';
import { call, CallError } from '../bridge';
import { dubName, go, loadStep, run, toast } from '../actions';
import { AD_CATEGORIES, corpusNote } from '../logs';
import { verdictBoxes, verdictLine } from '../classifier';
import type { CorpusMark, ReviewItem } from '../model';
import { get, set, useStore } from '../store';
import { acceptAll, at, keepReasonPrompt, reviewCard, secs } from '../words';
import { pausesCard } from '../drift';
import { highlight, qrCells, type SubAdNumbers } from '../subads';
import { abSwitch, confirmPreview, ed, fieldSnap, load, nudgeAt, playContext, playSequence, previewOption, setEd, setListen, useEd } from '../editor/state';
import { shownOption, type PreviewTarget } from '../editor/preview';
import { buildMoments, momentTracks, momentWhat, nextOpen, type Moment } from '../check/moments';
import { confirmWords, doItIn } from '../check/scope';
import { apartOf, autoCalls, bedCall, renderFindings } from '../check/inspector';
import { TimeInput } from '../components/timeinput';
import { CutBox, edCtx } from './check';
import { tc } from '../editor/timemap';

/** The option in effect: the chosen one, else the recommended (the default). */
const applied = (it: ReviewItem) => (it.options.find((o) => o.chosen) ?? it.options.find((o) => o.recommended) ?? it.options[0])?.name ?? '';

/** A review item whose options carry edit items can be previewed. */
export function target(it: ReviewItem): PreviewTarget | null {
  if (!it.key.startsWith('review:')) return null;
  return { track: it.track, key: it.key, item: Number(it.key.slice(7)), applied: applied(it) };
}

/** The option a one-dub decision would confirm: the previewed one, else the user's pick, else the chosen or recommended one. */
function picked(it: ReviewItem, key = it.key): string {
  const t = target(it);
  const c = get().choice[key] ?? applied(it);
  return t ? shownOption(ed().optPreview, t, c) : c;
}

/** The moments of the project, as the Moments tab lists them. */
export function moments(): Moment[] {
  const s = get();
  return buildMoments(s.review?.items ?? [], s.dismissed, apartOf(ed().apart, s.review?.apart));
}

export function momentByKey(key: string | null): Moment | undefined {
  return key ? moments().find((m) => m.key === key) : undefined;
}

/** Picking an option (click or 1–9): a one-dub review item previews it on
 * the Result lane and plays it; a shared moment's pick waits for
 * Confirm. */
export function choose(m: Moment, name: string, possible: boolean) {
  if (!possible) return;
  const it = m.members[0].it;
  const t = m.members.length === 1 ? target(it) : null;
  if (t) {
    previewOption(t, name);
    return;
  }
  set((st) => ({ choice: { ...st.choice, [m.key]: name } }));
}

/** The option a moment would confirm. */
export function momentPick(m: Moment): string {
  if (m.members.length === 1) return picked(m.members[0].it, m.key);
  const opts = sharedOptions(m);
  return get().choice[m.key] ?? (opts.find((o) => o.recommended) ?? opts[0])?.name ?? '';
}

/** The options every dub of a shared moment has, possible only when possible in each. */
export function sharedOptions(m: Moment) {
  const first = m.members[0].it;
  return first.options
    .filter((o) => m.members.every((x) => x.it.options.some((p) => p.name === o.name)))
    .map((o) => ({ ...o, possible: m.members.every((x) => x.it.options.find((p) => p.name === o.name)?.possible) }));
}

async function after(m: Moment) {
  set((s) => { const c = { ...s.choice }; delete c[m.key]; return { choice: c }; });
  await loadStep('check');
  await load();
  const n = nextOpen(moments(), m.key);
  if (n && n.key !== m.key) setEd({ mSel: n.key });
}

/** Confirm a one-dub decision with its picked option (one history change). */
export async function confirmItem(it: ReviewItem, key = it.key) {
  const o = picked(it, key);
  if (it.template === 'qc_problem') {
    if (o === 'smooth_join') {
      const r = await run<any>('join_smooth', { track: it.track, at: it.start_secs });
      if (r) toast(`This join is smoothed on the next render (+${secs(r.delta_secs ?? 0)} re-encoded) — render again on step 5`);
    }
    set((s) => ({ dismissed: [...s.dismissed, it.key] }));
    return true;
  }
  if (it.template === 'subtitle_unscanned') {
    await run('subtitle_ads_detect', {}, 'Subtitle ad scan started');
    return false;
  }
  if (it.template === 'subtitle_image') {
    set((s) => ({ dismissed: [...s.dismissed, it.key] }));
    return true;
  }
  if (it.template === 'subtitle_ad') {
    // A subtitle finding: the picked option, one history change; no audio cost.
    return (await run('subtitle_ad_decide', { track: it.track, finding: it.numbers.key, action: o })) !== undefined;
  }
  if (it.template === 'subtitle_region') {
    // Keep = confirmed; adjust = "not right" (rejected), the cues
    // stay selected on the timeline; another method goes to Track roles.
    if (o === 'adjust') { await run('decision_set', { track: it.track, key: it.key, state: 'rejected' }); setEd({ bottom: 'cues' }); return true; }
    if (o === 'other_method') { set({ selected: it.track, route: 'roles', focusField: 'reference' }); return false; }
    return (await run('decision_set', { track: it.track, key: it.key, state: 'confirmed' }, 'Subtitles kept as synced')) !== undefined;
  }
  if (it.template === 'sync_step' && o === 'keep') {
    // Keep as is takes a reason, kept with the moment.
    const why = await askText({ title: 'Keep it as it is?', body: keepReasonPrompt(it), ok: 'Keep as is', text: { label: 'Why', required: true } });
    if (!why) return false;
    return (await run('review_accept', { track: it.track, item: Number(it.key.slice(7)), option: 'keep', reason: why }, 'Kept as it is')) !== undefined;
  }
  if (o === 'adjust') { toast('Adjust it on the timeline: drag its edges, or select and use the edit tools'); return false; }
  const t = target(it);
  // A review item: the previewed (or picked) option, one history change.
  if (t) return (await confirmPreview(t, o)) !== undefined;
  return (await run('decision_set', { track: it.track, key: it.key, state: o === 'reject' ? 'rejected' : 'confirmed' })) !== undefined;
}

/** Confirm (Enter): a one-dub moment its picked option; a shared moment
 * the option in every dub ticked in "Do it in", one history node
 * (`review_accept` or `decision_set` with `more`). */
export async function confirmMoment(m: Moment) {
  if (m.members.length === 1) {
    if (await confirmItem(m.members[0].it, m.key)) await after(m);
    return;
  }
  const ticks = doItIn(momentTracks(m), ed().unticked);
  const mem = m.members.filter((x) => ticks.includes(x.it.track));
  if (!mem.length) return toast('Tick a dub in “Do it in” first', true);
  const option = momentPick(m);
  const reviews = mem.filter((x) => target(x.it));
  let ok = false;
  if (reviews.length === mem.length) {
    const [a, ...rest] = reviews.map((x) => ({ track: x.it.track, item: Number(x.it.key.slice(7)) }));
    const r = await run<any>('review_accept', { track: a.track, item: a.item, option, more: rest });
    if (r) { ok = true; toast(`${r.label ?? 'Confirmed'} — one undo step${r.skipped?.length ? ` · not in ${r.skipped.length}: ${r.skipped.map((x: any) => x.reason).join('; ')}` : ''}`); }
  } else if (!reviews.length && mem.every((x) => !x.it.key.startsWith('sub'))) {
    // Edit-list decisions (cut@…, fill@…): one node through `decision_set` with `more`.
    const [a, ...rest] = mem.map((x) => ({ track: x.it.track, key: x.it.key }));
    const r = await run<any>('decision_set', { track: a.track, key: a.key, state: option === 'reject' ? 'rejected' : 'confirmed', more: rest });
    if (r) { ok = true; toast(`${r.label ?? 'Confirmed'} — one undo step${r.skipped?.length ? ` · not in ${r.skipped.length}: ${r.skipped.map((x: any) => x.reason).join('; ')}` : ''}`); }
  } else {
    let done = 0;
    for (const x of mem) {
      const r = await call('decision_set', { track: x.it.track, key: x.it.key, state: option === 'reject' ? 'rejected' : 'confirmed' }).then(() => true, (e) => { toast(e instanceof CallError ? e.message : String(e), true); return false; });
      if (r) done++;
    }
    ok = done > 0;
    toast(`Confirmed in ${done} of ${mem.length} dubs`);
  }
  if (ok) await after(m);
}

/** Unconfirm: back to a suggestion (edit-list and subtitle decisions; a
 * resolved review item is undone with Undo). */
async function unconfirm(m: Moment) {
  for (const x of m.members) {
    if (x.it.key.startsWith('review:')) continue;
    await run('decision_set', { track: x.it.track, key: x.it.key, state: 'suggested' });
  }
  await after(m);
}

/** "Saved to ad corpus as …" with Edit: the record's category and
 * studio. The record moves to the new studio's file. */
function CorpusNote({ m }: { m: CorpusMark }) {
  const [open, setOpen] = useState(false);
  const [cat, setCat] = useState(m.category);
  const [studio, setStudio] = useState(m.studio);
  const [studios, setStudios] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const adOk = m.decision !== 'not_an_ad';
  const start = async (e: Event) => {
    e.stopPropagation();
    setCat(m.category); setStudio(m.studio); setOpen(true);
    const st = await call<{ studios: { studio: string }[] }>('ads_corpus_stats').catch(() => null);
    setStudios((st?.studios ?? []).map((x) => x.studio));
  };
  const save = async () => {
    if (!m.key) return;
    setBusy(true);
    const r = await call('app_corpus_edit', { key: m.key, category: adOk && cat !== m.category ? cat : undefined, studio: studio.trim() !== m.studio ? studio.trim() : undefined })
      .then(() => true, (err) => { toast(err instanceof CallError ? err.message : String(err), true); return false; });
    setBusy(false);
    if (r) { setOpen(false); toast('Ad corpus record updated'); await loadStep('check'); }
  };
  if (!open) {
    return <span class="df-caption corpus-note">{corpusNote(m)}{m.key && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); start(e); }}>Edit</a></>}</span>;
  }
  const changed = (adOk && cat !== m.category) || (studio.trim() !== '' && studio.trim() !== m.studio);
  return (
    <div class="corpus-note row g4 wrap" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => { e.stopPropagation(); if (e.key === 'Escape') setOpen(false); if (e.key === 'Enter' && changed && !busy) save(); }}>
      <span class="df-caption">Ad corpus:</span>
      {adOk
        ? <select class="input" aria-label="Category" value={cat} disabled={busy} onChange={(e) => setCat((e.target as HTMLSelectElement).value)}>
          {AD_CATEGORIES.map(([k, w]) => <option value={k}>{w}</option>)}
        </select>
        : <span class="df-caption">"not an ad"</span>}
      <input class="input" aria-label="Studio" list="corpus-studios" value={studio} disabled={busy} placeholder="Studio" onInput={(e) => setStudio((e.target as HTMLInputElement).value)} />
      <datalist id="corpus-studios">{studios.map((x) => <option value={x} />)}</datalist>
      <button class="df-btn df-btn--primary btn-xs" type="button" disabled={!changed || busy} onClick={save}>Save</button>
      <button class="df-btn df-btn--quiet btn-xs" type="button" disabled={busy} onClick={() => setOpen(false)}>Cancel</button>
    </div>
  );
}

/** A subtitle finding: the cue text with the match
 * highlighted, before / after for a trim, the QR picture (QR codes are
 * flagged by shape, never decoded). */
function SubAdBody({ it, cur }: { it: ReviewItem; cur: string }) {
  const x = it.numbers as SubAdNumbers;
  const lines = (x.text ?? '').split('\n');
  const shownLines = lines.slice(0, 6);
  return (
    <div class="col g4 subad">
      {x.qr && (
        <div class="row g8">
          <svg class="qr" viewBox={`-1 -1 ${(x.qr.modules[0]?.length ?? 0) + 2} ${x.qr.modules.length + 2}`} width="96" height="96" role="img" aria-label="QR code">
            <rect x="-1" y="-1" width={(x.qr.modules[0]?.length ?? 0) + 2} height={x.qr.modules.length + 2} fill="#fff" />
            {qrCells(x.qr.modules).map(([cx, cy]) => <rect x={cx} y={cy} width="1.02" height="1.02" fill="#000" />)}
          </svg>
          <div class="col g2">
            <span class="df-caption">{x.qr.events} drawing events · one block</span>
          </div>
        </div>
      )}
      {shownLines.some((l) => l.trim()) && (
        <div class="cuebox" lang="uk">
          {shownLines.map((l) => <div>{highlight(l, x.matches).map((p) => p.hit ? <span class="hit">{p.t}</span> : p.t)}</div>)}
          {lines.length > shownLines.length && <div class="df-caption">… {lines.length - shownLines.length} more lines</div>}
        </div>
      )}
      {cur === 'trim' && x.after && (
        <dl class="df-kv m0"><dt>After</dt><dd lang="uk">{x.after}</dd></dl>
      )}
      <span class="df-caption">{x.reason}{x.matches?.some((m) => m.kind === 'card' || m.kind === 'iban') ? ' · Card and account numbers are masked except the last 4 digits, here and in logs.' : ''}</span>
    </div>
  );
}

/** End of track: the dub's end, its end +
 * silence and the fill side by side, each with what it does to the length,
 * its re-encode cost and the QC duration line it leads to; the other
 * endings follow as smaller options. */
function EndingOptions({ it, cur, choose }: { it: ReviewItem; cur: string; choose: (name: string, possible: boolean) => void }) {
  const c = reviewCard(it);
  const key = (name: string) => it.options.findIndex((o) => o.name === name) + 1;
  const main = c.options.filter((o) => o.main);
  const more = c.options.filter((o) => !o.main);
  return (
    <div class="col g2" role="radiogroup" aria-label="How the track ends">
      <div class="opt3-grid" style={{ gridTemplateColumns: `repeat(${main.length}, minmax(0, 1fr))` }}>
        {main.map((o) => (
          <div class={cur === o.name ? 'opt3 opt3--on' : 'opt3'} role="radio" aria-checked={cur === o.name} aria-disabled={!o.possible} tabIndex={0}
            style={o.possible ? undefined : { opacity: 0.7 }} onClick={(e) => { e.stopPropagation(); choose(o.name, o.possible); }}>
            <div class="row g2"><span class="df-radio"></span><b>{o.label}</b>{o.recommended && <span class="df-caption">(recommended)</span>}<span class="sp"></span><span class="df-kbd">{key(o.name)}</span></div>
            <span>{o.note ?? o.effect}</span>
            {o.cost && <span class={o.costKind === 'ok' ? 'ok df-mono' : 'cost'}>{o.cost}</span>}
            <span class="df-caption">{o.qc}</span>
          </div>
        ))}
      </div>
      {more.length > 0 && (
        <div class="row optrow">
          <span class="df-caption">Other endings:</span>
          {more.map((o) => (
            <span class={cur === o.name ? 'df-option df-option--on optchip' : 'df-option optchip'} role="radio" aria-checked={cur === o.name} tabIndex={0}
              title={`${o.effect ?? ''} ${o.qc ?? ''}`.trim()} style={o.possible ? undefined : { opacity: 0.6 }}
              onClick={(e) => { e.stopPropagation(); choose(o.name, o.possible); }}>
              <span class="df-radio"></span>{o.label}{o.recommended && <span class="df-caption"> (recommended)</span>}
              {o.cost && <span class={o.costKind === 'ok' ? 'ok df-mono small' : 'cost'}>{o.cost}</span>}<span class="df-kbd">{key(o.name)}</span>
            </span>
          ))}
        </div>
      )}
      {c.note && <span class="df-caption">{c.note}</span>}
    </div>
  );
}

/** The summary dialog of Accept all suggestions. */
export function AcceptAllDialog() {
  const s = useStore();
  if (!s.dialogAccept) return null;
  const items = s.review?.items ?? [];
  const sum = acceptAll(items, s.acceptAll);
  const close = () => set({ dialogAccept: false });
  const accept = async () => {
    close();
    const r = await run<any>('decisions_confirm', { include_needs: s.acceptAll });
    if (r) toast(`${r.label ?? 'Accepted'} — Ctrl+Z undoes all of it`);
    await loadStep('check');
  };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="aa-title" onKeyDown={(e) => { if (e.key === 'Escape') close(); }}>
      <section class="df-dialog dialog-680">
        <h2 class="df-dialog__title" id="aa-title">{sum.title}</h2>
        <p class="m0">Each one is confirmed with its recommended option. This is one change — <span class="kbd">Ctrl+Z</span> undoes all of it.</p>
        {sum.lines.length > 0 && (
          <div class="panel">
            {sum.lines.map((l) => (
              <div class="msg"><span class="glyph ok">✓</span><span class="grow"><b>{l.text}</b> — {l.track}</span>
                {l.cost && <span class={l.costKind === 'ok' ? 'ok df-mono' : l.costKind === 'cost' ? 'cost' : 'df-caption'}>{l.cost}</span>}</div>
            ))}
          </div>
        )}
        {sum.open.length > 0 && (
          <div class="panel panel--needs">
            <div class="msg"><span class="df-badge">?</span><div class="col grow g4">
              <span><b>{sum.open.length === 1 ? '1 decision is still open:' : `${sum.open.length} decisions are still open:`}</b> {sum.open.map((o) => `${o.text} (${o.track})`).join('; ')}.</span>
              <label class="row g8 pointer">
                <input type="checkbox" checked={s.acceptAll} onChange={(e) => set({ acceptAll: (e.target as HTMLInputElement).checked })} />
                <span>Also use the recommended option: <b>{sum.open.map((o) => o.option).join(', ')}</b></span>
              </label>
            </div></div>
          </div>
        )}
        <dl class="df-kv m0">
          {sum.totals && <><dt>After this</dt><dd><span class="warn">{sum.totals}</span></dd></>}
          <dt>Then</dt><dd>{sum.then}</dd>
        </dl>
        <div class="row end">
          <button class="df-btn" type="button" onClick={close}>Cancel <span class="df-kbd">Esc</span></button>
          <button class="df-btn" type="button" onClick={() => { close(); setEd({ mFilter: 'open' }); }}>Check them one by one</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!sum.count} onClick={accept}>Accept {sum.count} {sum.count === 1 ? 'suggestion' : 'suggestions'}</button>
        </div>
      </section>
    </div>
  );
}

/** Act-break pauses: one card, auto-accepted, revertible. */
export function PausesCard({ items }: { items: ReviewItem[] }) {
  const c = pausesCard(items);
  if (!c) return null;
  const revert = async () => {
    for (const k of c.keys) await run('decision_set', { track: k.track, key: k.key, state: 'suggested' });
    toast('The act-break pauses are suggestions again');
  };
  return (
    <article class="df-card pauses-card" aria-label="Act-break pauses">
      <div class="df-card__head"><span class="glyph ok">✓</span><span class="df-card__title">{c.title}</span><span class="df-card__meta df-chip">auto-accepted</span></div>
      <span>{c.text}</span>
      <span class="df-caption">{c.caption}</span>
      {items.some((i) => i.numbers?.pause && i.state === 'confirmed') && <button class="df-btn df-btn--quiet" type="button" style={{ alignSelf: 'flex-start' }} onClick={revert}>Revert to review items</button>}
    </article>
  );
}

/** The inspector of the opened (or selected) moment. */
export function MomentInspector({ m }: { m: Moment }) {
  const app = useStore();
  const s = useEd();
  const first = m.members[0].it;
  const c = reviewCard(first);
  const several = m.members.length > 1;
  const tracks = momentTracks(m);
  const ticks = doItIn(tracks, s.unticked);
  const opts = several
    ? sharedOptions(m).map((o) => {
      const label = c.options.find((x) => x.name === o.name)?.label ?? o.name;
      const cost = m.members.filter((x) => ticks.includes(x.it.track)).reduce((a, x) => a + (x.it.options.find((p) => p.name === o.name)?.reencoded_secs ?? 0), 0);
      return { name: o.name, label, recommended: o.recommended, possible: o.possible, cost: cost ? `+${secs(cost)} re-encoded` : '0 s re-encoded', costKind: cost ? 'cost' : 'ok', sub: c.options.find((x) => x.name === o.name)?.note ?? '' };
    })
    : c.options.map((o) => ({ name: o.name, label: o.label, recommended: o.recommended, possible: o.possible, cost: o.cost, costKind: o.costKind, sub: o.note ?? o.effect ?? '' }));
  const cur = momentPick(m);
  const curLabel = opts.find((o) => o.name === cur)?.label ?? 'Confirm';
  const pv = !several && s.optPreview && s.optPreview.key === first.key && s.optPreview.track === first.track ? s.optPreview : null;
  const name = (t: string) => dubName(m.members.find((x) => x.it.track === t)?.it.track_name ?? t, t);
  const reg = s.tl?.regions.find((r) => r.id === first.region);
  const ctx = edCtx(s);
  const decided = m.state === 'done' || m.state === 'changed';
  const unconfirmable = decided && m.members.some((x) => !x.it.key.startsWith('review:'));
  const [apart, setApart] = useState('');
  const ticksOr = several ? ticks : [first.track];
  const autos = autoCalls(m, ticksOr);
  const findings = renderFindings(app.review?.items ?? [], m);
  const chip = m.state === 'open' ? (first.state === 'needs' ? '● needs you' : '● suggested') : m.state === 'changed' ? '✎ changed by you' : m.state === 'note' ? 'i to look at' : '✓ confirmed';
  const playEach = () => {
    const base = s.tl?.lanes.find((l) => l.kind === 'reference')?.id;
    const refOf = (t: string) => app.summary?.tracks.find((x) => x.track === t)?.reference_track;
    const ref = refOf(tracks[0]) ? `ref:${refOf(tracks[0])}` : base;
    playSequence([...(ref ? [ref] : []), ...tracks.map((t) => `res:${t}`)], Math.max(0, m.start - 2), m.end + 2);
  };
  return (
    <div class="col g6 minsp" aria-label={`Moment ${m.n}`}>
      <div class="row g6 wrap">
        <span class={m.state === 'open' ? 'df-badge' : 'df-badge df-badge--done'}>{m.n}</span>
        <b class="grow">{momentWhat(m)}</b>
        <span class={m.state === 'open' ? 'df-chip chip-needs' : m.state === 'changed' ? 'df-chip' : 'df-chip df-chip--ok'}>{chip}</span>
      </div>
      <span class="df-mono small">{m.whole ? 'the whole track' : `${tc(m.start)} – ${tc(m.end)}`} · {several ? `${m.members.length} dubs` : dubName(first.track_name, first.track)}</span>
      <span lang={first.transcript ? 'uk' : undefined}>{c.found}</span>
      {c.why && <span class="df-caption">{c.why}</span>}
      {verdictBoxes(first.verdict) ? (
        <div class="verdicts">{verdictBoxes(first.verdict)!.map((b) => <div class="verdict"><span class="section-label">{b.head}</span><b>{b.what}</b><span class="df-caption">{b.detail}</span></div>)}</div>
      ) : verdictLine(first.verdict) ? <span class="df-caption">Made by: {verdictLine(first.verdict)}</span> : null}
      {first.template === 'subtitle_ad' && <SubAdBody it={first} cur={cur} />}
      {several && (
        <div class="dubnums" role="table" aria-label="Each dub">
          {m.members.map((x) => (
            <div class="dubnums__row" role="row">
              <span class="ell" role="cell" title={x.it.track_name}>{dubName(x.it.track_name, x.it.track)}</span>
              <span class="df-mono small" role="cell">{at(x.it.start_secs)}</span>
              <span class={x.differs ? 'df-mono small warn' : 'df-mono small'} role="cell" title={x.differs ? 'Differs by more than 30 % from the others — listen' : undefined}>{secs(x.secs)}{x.differs ? ' !' : ''}</span>
            </div>
          ))}
        </div>
      )}
      {several && (
        <>
          <span class="section-label">Do it in</span>
          <div class="doit row wrap g6">
            {tracks.map((t) => (
              <label class="row g4 small"><input type="checkbox" checked={ticks.includes(t)}
                onChange={() => setEd((x) => ({ unticked: x.unticked.includes(t) ? x.unticked.filter((y) => y !== t) : [...x.unticked, t] }))} /> {name(t)}</label>
            ))}
          </div>
          <span class="df-caption">Edit tools above act on every dub ticked here; one undo step.</span>
        </>
      )}
      {opts.length > 0 && <span class="section-label">What to do</span>}
      {!several && c.options.some((o) => o.main) ? (
        <EndingOptions it={first} cur={cur} choose={(n, p) => choose(m, n, p)} />
      ) : (
        <div class="df-options" role="radiogroup" aria-label="What to do">
          {opts.map((o, k) => (
            <div class={cur === o.name ? 'df-option df-option--on' : 'df-option'} role="radio" aria-checked={cur === o.name} aria-disabled={!o.possible} tabIndex={0}
              style={o.possible ? undefined : { opacity: 0.6 }} title={o.possible ? undefined : o.sub || 'Not possible here'} onClick={() => choose(m, o.name, o.possible)}>
              <span class="df-radio"></span>
              <div class="col g0"><b>{o.label}{o.recommended && <span class="df-caption"> (recommended)</span>} <span class="df-kbd">{k + 1}</span></b>
                <span class={o.costKind === 'ok' ? 'ok df-caption' : o.costKind === 'cost' ? 'cost' : 'df-caption'}>{o.possible ? o.cost : `not possible${o.sub ? `: ${o.sub}` : ''}`}</span>
                {o.possible && o.sub && <span class="df-caption">{o.sub}</span>}</div>
            </div>
          ))}
          {c.note && <span class="df-caption">{c.note}</span>}
        </div>
      )}
      {opts.length > 1 && <span class="df-caption">1–{Math.min(9, opts.length)} picks{several ? '' : '; the pick plays as a preview (dashed) until Enter'}.</span>}
      {pv && <span class="df-caption acc" role="status">Previewing on the Result lane (dashed), not applied{pv.cost ? ` · ${pv.cost} re-encoded` : ''}. A: applied ⇄ preview · Enter confirms · Esc reverts.</span>}
      {!several && reg?.editable && reg.end > reg.start && (
        <>
          <span class="section-label">Edges</span>
          {/* A typed edge snaps to the region's dub's grid; Alt+Enter keeps it exact. */}
          <TimeInput label="Start" value={reg.start} ctx={ctx} name="Decision start" snap={fieldSnap(reg.lane)} onSet={(t, ex) => { nudgeAt(reg.start, t - reg.start, reg.fit, !!ex); }} />
          <TimeInput label="End" value={reg.end} ctx={ctx} name="Decision end" snap={fieldSnap(reg.lane)} onSet={(t, ex) => { nudgeAt(reg.end, t - reg.end, reg.fit, !!ex); }} />
        </>
      )}
      {reg && (reg.kind === 'mute' || reg.kind === 'fill') && <BedLevel gain={reg.detail?.gain_db?.[0] ?? 0} what={reg.kind} start={reg.start} end={reg.end} tracks={several ? ticks : [reg.fit ?? first.track]} />}
      {findings.map((f) => (
        <div class="row g6 wrap"><span class="df-caption warn">{f.text}</span>
          {f.fix && <button class="df-btn btn-xs" type="button" title="Smooth this join on the next render" onClick={() => go('render')}>{f.fix} → Render</button>}</div>
      ))}
      {/* The cut's length in each ticked dub's own frames; removing it is an option above. */}
      {reg?.kind === 'cut' && reg.fit && <CutBox r={reg} tracks={several ? ticks : [reg.fit]} remove={!opts.some((o) => o.name === 'reject' && o.possible)} />}
      <div class="row g6 wrap">
        {several ? <button class="df-btn btn-sm" type="button" onClick={playEach} title="The base, then each dub's result over the moment with 2 s around it">▶ Base, then each dub</button>
          : <button class="df-btn btn-sm" type="button" onClick={() => playContext()}>▶ Play ±2 s <span class="df-kbd">Space</span></button>}
        {!several && <button class="df-btn btn-sm" type="button" title="Before ⇄ after at the same moment (A)" onClick={abSwitch}>A/B before ⇄ after <span class="df-kbd">A</span></button>}
        <button class="df-btn btn-sm" type="button" onClick={() => setListen('together').then(playContext)}>Together <span class="df-kbd">E</span></button>
      </div>
      <div class="row g6 wrap">
        {(m.state === 'open' || m.state === 'note' || !decided) && <button class="df-btn df-btn--primary" type="button" disabled={several && !ticks.length} onClick={() => confirmMoment(m)}>{several ? confirmWords(curLabel, ticks, name) : `${curLabel} · Enter`}</button>}
        {decided && <button class="df-btn" type="button" title="Confirm the option now picked instead" onClick={() => confirmMoment(m)}>Change to the picked option</button>}
        {unconfirmable && <button class="df-btn" type="button" onClick={() => unconfirm(m)}>Unconfirm</button>}
        {autos.length > 0 && <button class="df-btn" type="button" title="Drop your changes to it: what the analysis made there comes back (one undo step per dub)" onClick={() => backToAuto(m, ticksOr)}>Back to automatic</button>}
        {decided && !unconfirmable && <span class="df-caption">Undo (Ctrl+Z) takes a confirmed option back.</span>}
      </div>
      {several && (
        <div class="row g6 wrap">
          <select class="input input--xs" aria-label="Keep it in one dub" value={apart} onChange={(e) => setApart((e.target as HTMLSelectElement).value)}>
            <option value="">Keep it in one dub…</option>
            {m.members.map((x) => <option value={`${x.it.track}|${x.it.key}`}>{dubName(x.it.track_name, x.it.track)}</option>)}
          </select>
          <button class="df-btn btn-sm" type="button" disabled={!apart} title="That dub decides apart: it becomes its own moment, saved in the project" onClick={() => { void keepApart(apart); setApart(''); }}>Decide it apart</button>
        </div>
      )}
      {decided && first.corpus && corpusNote(first.corpus) && <CorpusNote m={first.corpus} />}
      {!decided && first.kind === 'ad' && <span class="df-caption">Saved to the ad corpus when decided (category, studio).</span>}
    </div>
  );
}

/** Back to automatic: what the analysis made there comes back in
 * each ticked dub. */
async function backToAuto(m: Moment, ticks: string[]) {
  let done = 0;
  for (const c of autoCalls(m, ticks)) if ((await run(c.tool, c.args)) !== undefined) done++;
  if (done) { toast(`Back to automatic in ${done} ${done === 1 ? 'dub' : 'dubs'} — Ctrl+Z undoes it`); await after(m); }
}

/** "Keep it in one dub…": saved in the project (`moment_apart`), so it
 * survives reopening. */
async function keepApart(item: string) {
  const [track, ...rest] = item.split('|');
  const r = await run('moment_apart', { track, key: rest.join('|') }, 'That dub decides apart: its own moment (saved in the project)');
  if (r !== undefined) await loadStep('check');
}

/** Bed level and fades of a mute or fill: gain in dB, fades in
 * ms, and Measure again (each dub's own level estimate), in every ticked
 * dub as one undo step. */
function BedLevel({ gain, what, start, end, tracks }: { gain: number; what: 'mute' | 'fill'; start: number; end: number; tracks: string[] }) {
  const [g, setG] = useState(gain);
  const [fin, setFin] = useState(20);
  const [fout, setFout] = useState(20);
  useEffect(() => setG(gain), [gain]);
  const bed = async (k: 'gain' | 'fades' | 'measure') => {
    const c = bedCall(k, what, start, end, tracks, { gain: g, fin, fout });
    if (!c) return toast('Nothing to set', true);
    const r = await run<any>(c.tool, c.args);
    if (r !== undefined) toast(`${r.label ?? 'Done'}${tracks.length > 1 ? '' : ''} — Ctrl+Z undoes it`);
  };
  return (
    <>
      <span class="section-label">Bed level and fades{tracks.length > 1 ? ` · in ${tracks.length} dubs` : ''}</span>
      <div class="row g6 wrap">
        <input type="range" min={-12} max={6} step={0.5} value={g} aria-label="Bed gain" onInput={(e) => setG(Number((e.target as HTMLInputElement).value))} />
        <span class="df-mono small">{g > 0 ? '+' : g < 0 ? '−' : ''}{Math.abs(g).toFixed(1)} dB</span>
        <button class="df-btn btn-xs" type="button" onClick={() => bed('gain')}>Set</button>
        <button class="df-btn btn-xs" type="button" title="Estimate the level again from the audio around it" onClick={() => bed('measure')}>Measure again</button>
      </div>
      <div class="row g6 wrap small">
        <span>Fade in</span><input class="input input--xs w60" type="number" min={5} max={80} value={fin} aria-label="Fade in, ms" onInput={(e) => setFin(Number((e.target as HTMLInputElement).value))} />
        <span>out</span><input class="input input--xs w60" type="number" min={5} max={80} value={fout} aria-label="Fade out, ms" onInput={(e) => setFout(Number((e.target as HTMLInputElement).value))} />
        <span>ms</span><button class="df-btn btn-xs" type="button" onClick={() => bed('fades')}>Set</button>
      </div>
    </>
  );
}

/** 1–9 on an opened moment: pick that option. */
export function pickNth(m: Moment, k: number): boolean {
  const several = m.members.length > 1;
  const list = several ? sharedOptions(m) : m.members[0].it.options;
  const o = list[k - 1];
  if (!o) return false;
  choose(m, o.name, o.possible);
  return true;
}

