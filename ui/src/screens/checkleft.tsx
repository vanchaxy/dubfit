// Check's left column: the Moments tab and the Tracks tab. At 1366×768 it
// collapses to its tab rail.

import { askText } from '../ask';
import { useState } from 'preact/hooks';
import { dubName, trackHead } from '../actions';
import { get as appGet, set as setApp, useStore } from '../store';
import type { Lane } from '../editor/model';
import { applyPreset, applySaved, duration, ed, frameNow, savedViews, seek, select, setEd, setSavedViews, setShow, setSizes, setView, showOf, useEd } from '../editor/state';
import { countWords, custom, hiddenWords, laneMode, LAYERS, noThin, PRESETS, presetName, saveView, type Layer, type Show } from '../editor/show';
import { zoomTo } from '../editor/timemap';
import { SUBS_FILTER, clearedCount, clearedLine, everyDecision, filterMoments, isSubtitleMoment, momentAt, momentCounts, momentDubs, momentTracks, momentView, momentWhat, nextOpen, rowEnter, stateGlyph, type Moment } from '../check/moments';
import { presetShow } from '../editor/show';
import { confirmMoment, moments, PausesCard } from './decision';
import { fallbackNotes } from '../classifier';
import { run } from '../actions';

/** Opens a moment: the timeline zoomed to it with 2 s around,
 * only its dubs (plus their base) with "This moment's dubs", its range
 * selected on them, the inspector filled. */
export function openMoment(m: Moment) {
  const s = ed();
  const tracks = momentTracks(m);
  const lanes = s.tl?.lanes ?? [];
  const refs = Object.fromEntries((appGet().summary?.tracks ?? []).filter((t) => t.reference_track).map((t) => [t.track, t.reference_track!]));
  // The moment's lanes open at full height (a lane folded before stays folded elsewhere).
  const ids = lanes.filter((l) => (l.kind === 'result' && tracks.includes(l.fit ?? '')) || l.kind === 'reference').map((l) => l.id);
  const collapsed = new Set([...s.layout.collapsed].filter((x) => !ids.includes(x)));
  const expanded = new Set([...s.layout.expanded, ...ids]);
  setEd({ moment: m.key, mSel: m.key, momentTracks: tracks, unticked: [], layout: { ...s.layout, collapsed, expanded }, subs: { ...s.subs, cue: null } });
  const audio = tracks.filter((t) => lanes.some((l) => l.kind === 'result' && l.fit === t));
  if (audio.length) setShow(presetShow('moment', lanes, audio[0], refs, audio));
  const v = momentView(m, duration());
  setView(zoomTo(s.view, v.a, v.b, duration(), 0));
  const it = m.members[0].it;
  const reg = s.tl?.regions.find((r) => r.id === it.region);
  const lane = audio.length ? `res:${audio[0]}` : reg?.lane ?? lanes.find((l) => l.id === `subs:${it.track}`)?.id;
  if (lane && !m.whole) select({ a: m.start, b: Math.max(m.end, m.start + (frameNow(s, lane) || 0.02)), lane });
  setEd({ region: reg?.id ?? null, scopeAll: false });
  if (tracks[0]) setApp({ selected: tracks[0] });
  seek(m.whole ? 0 : v.a);
}

/** Closes the opened moment (Esc): its ticks are dropped, the view stays. */
export function closeMoment() {
  setEd({ moment: null, momentTracks: [], unticked: [] });
}

/** N / Shift+N: the next open moment in time order, opened. */
export function nextMoment(back: boolean) {
  const s = ed();
  const list = visibleMoments();
  const n = nextOpen(list, s.mSel ?? s.moment, back);
  if (n) openMoment(n);
  else setApp({ toast: { text: 'Nothing open — every decision is confirmed.', error: false } });
}

/** The moments the tab lists now (filter, dub, order). */
export function visibleMoments(): Moment[] {
  const s = ed();
  const order = (appGet().summary?.tracks ?? []).filter((t) => t.kind === 'audio').map((t) => t.track);
  return filterMoments(moments(), { filter: s.mFilter === 'every' ? 'all' : s.mFilter, dub: s.mDub, order: s.mOrder }, order);
}

export function LeftColumn() {
  const s = useEd();
  const app = useStore();
  const [open, setOpen] = useState(false);
  const list = moments();
  const c = momentCounts(list, null);
  const lanes = s.tl?.lanes ?? [];
  const show = showOf(s);
  if (app.compact && !open) {
    return (
      <aside class="check-left check-left--rail" aria-label="Moments and Tracks, collapsed">
        <button class="tbtn rail-tab" type="button" title={`Moments · ${c.open} open`} onClick={() => { setEd({ leftTab: 'moments' }); setOpen(true); }}>Moments{c.open ? ` ${c.open}` : ''}</button>
        <button class="tbtn rail-tab" type="button" title={`Tracks · ${countWords(lanes, show)}`} onClick={() => { setEd({ leftTab: 'tracks' }); setOpen(true); }}>Tracks</button>
      </aside>
    );
  }
  const drag = (e: PointerEvent) => {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const x0 = e.clientX, w0 = s.leftW;
    const mv = (m: PointerEvent) => setEd({ leftW: Math.max(220, Math.min(520, w0 + m.clientX - x0)) });
    const up = () => { el.removeEventListener('pointermove', mv); el.removeEventListener('pointerup', up); setSizes({ leftW: ed().leftW }); };
    el.addEventListener('pointermove', mv);
    el.addEventListener('pointerup', up);
  };
  return (
    <aside class="check-left" style={{ width: `${app.compact ? 280 : s.leftW}px` }} aria-label="Moments and Tracks">
      <div class="check-tabs row" role="tablist">
        <button type="button" role="tab" aria-selected={s.leftTab === 'moments'} class={s.leftTab === 'moments' ? 'ctab on' : 'ctab'} onClick={() => setEd({ leftTab: 'moments' })}>Moments · {c.open} open</button>
        <button type="button" role="tab" aria-selected={s.leftTab === 'tracks'} class={s.leftTab === 'tracks' ? 'ctab on' : 'ctab'} onClick={() => setEd({ leftTab: 'tracks' })}>Tracks · {countWords(lanes, show)}</button>
        {app.compact && <button class="tbtn tbtn--xs" type="button" aria-label="Collapse" onClick={() => setOpen(false)}>◂</button>}
      </div>
      {s.leftTab === 'moments' ? <MomentsTab list={list} /> : <TracksTab lanes={lanes} show={show} />}
      {!app.compact && <span class="col-resize" title="Drag to resize" aria-hidden="true" onPointerDown={drag}></span>}
    </aside>
  );
}

// ------------------------------------------------------------ Moments

function MomentsTab({ list }: { list: Moment[] }) {
  const s = useEd();
  const app = useStore();
  const dubs = (app.summary?.tracks ?? []).filter((t) => t.kind === 'audio');
  const c = momentCounts(list, s.mDub);
  const shown = visibleMoments();
  const cleared = clearedCount(s.tl?.regions ?? []);
  const every = s.mFilter === 'every';
  const dub = (s.mDub !== SUBS_FILTER ? s.mDub : null) ?? dubs[0]?.track ?? null;
  const subMoments = list.filter(isSubtitleMoment).length;
  const ev = every && dub ? everyDecision(app.review?.items ?? [], s.tl?.regions ?? [], dub, s.tl?.budgets.find((b) => b.track === dub)) : null;
  const sug = app.review?.counts;
  const key = (e: KeyboardEvent, m: Moment) => {
    // Enter on the moment just opened confirms it, like anywhere in Check.
    if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); if (rowEnter(ed().moment, m.key) === 'confirm') void confirmMoment(m); else openMoment(m); }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      e.stopPropagation();
      const i = shown.findIndex((x) => x.key === m.key);
      const n = shown[i + (e.key === 'ArrowDown' ? 1 : -1)];
      if (n) { setEd({ mSel: n.key }); (document.querySelector(`[data-moment="${n.key}"]`) as HTMLElement | null)?.focus(); }
    }
  };
  return (
    <div class="moments col">
      <div class="row g6 wrap moments__filters">
        <span class="seg seg--xs" role="group" aria-label="Show">
          <button type="button" class={s.mFilter === 'open' ? 'on' : ''} aria-pressed={s.mFilter === 'open'} onClick={() => setEd({ mFilter: 'open' })}>Open {c.open}</button>
          <button type="button" class={s.mFilter === 'all' ? 'on' : ''} aria-pressed={s.mFilter === 'all'} onClick={() => setEd({ mFilter: 'all' })}>All {c.all}</button>
          <button type="button" class={every ? 'on' : ''} aria-pressed={every} title="Every automatic decision of one dub — its sections too" onClick={() => setEd({ mFilter: 'every', mDub: dub })}>Every decision</button>
        </span>
        <select class="input input--xs" aria-label="Dub" value={s.mDub ?? ''} onChange={(e) => setEd({ mDub: (e.target as HTMLSelectElement).value || null })}>
          {!every && <option value="">All dubs</option>}
          {!every && (subMoments > 0 || s.mDub === SUBS_FILTER) && <option value={SUBS_FILTER}>Subtitles ({subMoments})</option>}
          {dubs.map((d) => <option value={d.track}>{dubName(d.name, d.track)}</option>)}
        </select>
        {!every && (
          <select class="input input--xs" aria-label="Order" value={s.mOrder} onChange={(e) => setEd({ mOrder: (e.target as HTMLSelectElement).value as 'time' | 'dub' })}>
            <option value="time">Time</option><option value="dub">By dub</option>
          </select>
        )}
      </div>
      {ev ? (
        <>
          <div class="df-caption moments__note">Every automatic decision of {dubName(dubs.find((d) => d.track === dub)?.name ?? '', dub)} — sections too. {ev.words}.</div>
          <div class="moments__list" role="list">
            {ev.rows.map((r) => (
              <div class="mrow mrow--every" role="listitem" tabIndex={0} onClick={() => { if (Number.isFinite(r.start)) { setView(zoomTo(ed().view, r.start, Math.max(r.end, r.start + 0.05), duration())); seek(Math.max(0, r.start - 2)); } }}>
                {/* The same four cells as a moment row: the pin keeps the name in the wide column. */}
                <span class={`mrow__pin mrow__pin--${r.state.startsWith('●') ? 'open' : r.state === '✓' ? 'done' : 'note'}`} aria-hidden="true"></span>
                <span class="mrow__n">{r.glyph}</span>
                <span class="mrow__what"><span class="ell">{r.what}</span><span class="df-caption df-mono">{r.at}</span></span>
                <span class={r.state.startsWith('●') ? 'mrow__st warn' : r.state === '✓' ? 'mrow__st ok' : 'mrow__st df-caption'}>{r.state}</span>
              </div>
            ))}
          </div>
        </>
      ) : (
        <div class="moments__list" role="listbox" aria-label="Moments">
          {!app.review && <div class="df-caption moments__note">Loading…</div>}
          {app.review && shown.length === 0 && <div class="moments__note"><span class="ok">✓</span> {s.mFilter === 'open' ? 'Nothing open.' : 'No decisions.'}</div>}
          {shown.map((m) => (
            <div class={`mrow mrow--${m.state}${s.moment === m.key ? ' mrow--open' : ''}${s.mSel === m.key ? ' mrow--sel' : ''}`} role="option" aria-selected={s.mSel === m.key} tabIndex={0} data-moment={m.key}
              title={`${momentWhat(m)} — open it: zoom to it with 2 s around, its dubs only (Enter)`}
              onFocus={() => setEd({ mSel: m.key })} onClick={() => openMoment(m)} onKeyDown={(e) => key(e, m)}>
              <span class={`mrow__pin mrow__pin--${m.state}`} aria-hidden="true"></span>
              <span class="mrow__n">{m.n}</span>
              <span class="mrow__what"><span class="ell">{momentWhat(m)}</span><span class="df-caption"><span class="df-mono">{momentAt(m)}</span> · {momentDubs(m, (it) => dubName(it.track_name, it.track))}</span></span>
              <span class={m.state === 'open' ? 'mrow__st warn' : m.state === 'changed' ? 'mrow__st' : 'mrow__st ok'}>{stateGlyph(m.state)}</span>
            </div>
          ))}
          {s.mFilter === 'all' && app.review && <PausesCard items={app.review.items} />}
          {fallbackNotes(app.review?.ad_classifier).map((n) => (
            <div class="msg msg--warnline"><span class="glyph warn">!</span><span class="grow small">{n.text}</span>
              <button class="df-btn btn-xs" type="button" onClick={() => run('ads_detect', { track: n.track }, 'Ad detection started again with the LLM')}>Retry with LLM</button></div>
          ))}
          {cleared > 0 && (
            <div class="df-caption moments__note">{clearedLine(cleared).split(' — ')[0]} — <a class="acc" href="#" onClick={(e) => { e.preventDefault(); setEd({ bottom: 'text' }); }}>Text tab</a>, or the <a class="acc" href="#" onClick={(e) => { e.preventDefault(); setEd({ leftTab: 'tracks' }); setShow(custom(showOf(), { layers: { ...showOf().layers, notad: true } })); }}>“cleared” layer in Tracks</a>.</div>
          )}
        </div>
      )}
      <div class="row g6 moments__foot">
        <button class="df-btn btn-sm" type="button" disabled={!sug || sug.suggestions + sug.needs === 0} onClick={() => setApp({ dialogAccept: true, acceptAll: false })}>Accept all suggestions…</button>
        <span class="sp"></span>
        <button class="df-btn btn-sm" type="button" title="The previous open moment (Shift+N)" onClick={() => nextMoment(true)}>◂</button>
        <button class="df-btn btn-sm" type="button" title="The next open moment (N)" onClick={() => nextMoment(false)}>Next <span class="df-kbd">N</span></button>
      </div>
    </div>
  );
}

// ------------------------------------------------------------ Tracks

function TracksTab({ lanes, show }: { lanes: Lane[]; show: Show }) {
  const s = useEd();
  const app = useStore();
  const bases = lanes.filter((l) => l.kind === 'reference' || l.kind === 'kept');
  const subs = lanes.filter((l) => l.kind === 'subtitles');
  const fits = lanes.filter((l) => l.kind === 'result' && l.fit);
  const hasSrc = (f: string) => lanes.some((l) => l.kind === 'source' && l.fit === f);
  const views = { ...savedViews(), ...s.views };
  const cleared = clearedCount(s.tl?.regions ?? []);
  const guides = (id: string) => (app.summary?.tracks ?? []).filter((t) => t.kind === 'audio' && `ref:${t.reference_track}` === id).length;
  const set = (patch: Partial<Omit<Show, 'preset'>>) => setShow(custom(showOf(), patch));
  const pick = (v: string) => {
    if (v.startsWith('saved:')) applySaved(v.slice(6));
    else if (v !== 'custom') applyPreset(v as Exclude<Show['preset'], 'custom' | `saved:${string}`>);
  };
  const save = async () => {
    const name = await askText({ title: 'Save this view', body: 'The lanes, sources and layers chosen now, under a name in the view list.', ok: 'Save', text: { label: 'Name', value: show.preset.startsWith('saved:') ? show.preset.slice(6) : 'my check', required: true } });
    if (!name) return;
    const v = saveView(views, name, show);
    setSavedViews(v);
    setShow(v[name.trim()]);
  };
  const remove = () => {
    if (!show.preset.startsWith('saved:')) return;
    const v = { ...views };
    delete v[show.preset.slice(6)];
    setSavedViews(v);
    setShow({ ...show, preset: 'custom' });
  };
  const words = hiddenWords(lanes, show);
  return (
    <div class="tracks col">
      <div class="row g6 tracks__view">
        <span class="section-label">View</span>
        <select class="input input--xs grow" aria-label="View preset" value={show.preset} onChange={(e) => pick((e.target as HTMLSelectElement).value)}>
          {PRESETS.map((p) => <option value={p.id} title={p.tip}>{p.name}</option>)}
          {Object.keys(views).map((n) => <option value={`saved:${n}`}>Saved: {n}</option>)}
          {show.preset === 'custom' && <option value="custom">Custom</option>}
        </select>
        <button class="df-btn btn-xs" type="button" title="Save the current choice as a view (this project)" onClick={save}>Save…</button>
        {show.preset.startsWith('saved:') && <button class="df-btn df-btn--quiet btn-xs" type="button" title={`Forget ${presetName(show.preset)}`} onClick={remove}>×</button>}
      </div>
      <div class="tracks__body">
        <div class="section-label">Base audio</div>
        {bases.map((l) => (
          <label class="trow"><input type="checkbox" checked={!!show.base[l.id]} onChange={() => set({ base: { ...show.base, [l.id]: !show.base[l.id] } })} />
            <span class="ell wave-ref-ink" title={l.name}>{trackHead(l.name)}</span>{guides(l.id) > 0 && <span class="df-caption">guide of {guides(l.id)}</span>}</label>
        ))}
        {/* Per dub two ticks, Source and Result; a thin lane is a folded one on the timeline. */}
        <div class="trow trow--head section-label"><span>Dubs</span><span>Source</span><span>Result</span></div>
        {fits.map((l) => {
          const on = laneMode(l, show) !== 'off';
          return (
            <div class="trow trow--dub">
              <span class="ell small" title={l.name}>{dubName(l.name, l.fit)}</span>
              <input type="checkbox" aria-label={`${l.name} source lane`} disabled={!hasSrc(l.fit!)} checked={!!show.src[l.fit!]} onChange={() => set({ src: { ...show.src, [l.fit!]: !show.src[l.fit!] } })} />
              <input type="checkbox" aria-label={`${l.name} result lane`} checked={on} onChange={() => set({ res: { ...noThin(show.res), [l.fit!]: on ? 'off' : 'full' } })} />
            </div>
          );
        })}
        {subs.length > 0 && <div class="section-label">Subtitles · lanes</div>}
        {subs.length > 0 && <div class="df-caption">{subs.filter((l) => show.subs[l.id]).length} of {subs.length} as lanes</div>}
        {subs.map((l) => (
          <label class="trow"><input type="checkbox" checked={!!show.subs[l.id]} onChange={() => set({ subs: { ...show.subs, [l.id]: !show.subs[l.id] } })} />
            <span class="ell small" title={l.name}>{trackHead(l.name)}</span></label>
        ))}
        <div class="section-label">Drawn on the lanes</div>
        {LAYERS.map((x) => (
          <label class="trow" title={x.note}><input type="checkbox" checked={!!show.layers[x.id]} onChange={() => set({ layers: { ...show.layers, [x.id]: !show.layers[x.id as Layer] } })} />
            <span class={`layer-dot layer-dot--${x.id}`} aria-hidden="true"></span><span class="small">{x.name}{x.id === 'notad' && cleared ? ` (${cleared})` : ''}</span></label>
        ))}
      </div>
      {words && <div class="df-caption tracks__note">{words.replace(' — Tracks tab to change', '')}</div>}
    </div>
  );
}
