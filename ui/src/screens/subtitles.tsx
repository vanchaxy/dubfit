// Subtitles in the editor: cue blocks with their text and checks, dragging
// a cue (a suggestion until Enter), the Subtitles tool group, the cue list and
// link panel in the inspector, the overlay on the video preview, and the
// Shift / Two-point / Section / Link dialogs.

import { useRef, useState } from 'preact/hooks';
import { Anchored } from '../components/anchored';
import { showKey as K } from '../keys';
import type { Lane } from '../editor/model';
import { ed, grid, setBottom, setUnder, underChoice, useEd } from '../editor/state';
import { underVideo } from '../editor/subwords';
import { tToX, type View } from '../editor/timemap';
import {
  applySubEdit, cancelSubEdit, clearSubEdits, closeCueText, closeSubDialog, currentSubsLane, deleteCues, linkSubs, openCueText, openSubDialog,
  originalCueText, previewDialog, previewSubEdit, restoreCues, selectCue, setCueQuery, setSubDialogValues, subsLane, trackOf,
} from '../editor/subs';
import { deletedCount, deletedRow } from '../editor/cuedelete';
import { wasWords } from '../editor/cuetext';
import { CueTextEditor, EditedMark } from './cuetext';
import {
  cascade, cueRow, cueTc, dragDelta, linkWords, methodWords, moveCueReq, oneLine, searchCues, shortAudio,
  showsText, signed, twoPointWords, visibleCues, type Cue,
} from '../editor/subwords';

function span(view: View, a: number, b: number) {
  const x0 = tToX(view, a);
  const x1 = tToX(view, b);
  const l = Math.max(-4, x0);
  const r = Math.min(view.width + 4, x1);
  return { left: l, width: Math.max(2, r - l) };
}

/** The cue blocks of a subtitle lane. */
export function CueBlocks({ lane }: { lane: Lane }) {
  const s = useEd();
  const v = s.view;
  const end = v.start + v.width * v.spp;
  const cues = visibleCues(lane.cues ?? [], v.start, end);
  const pre = s.subs.preview && `subs:${s.subs.preview.track}` === lane.id ? s.subs.preview : null;
  const moved = new Map((pre?.rows ?? []).map((r) => [r.n, r]));
  const sel = s.subs.cue?.lane === lane.id ? s.subs.cue.n : null;
  const kept = !!lane.subs?.kept;
  const drag = useRef<{ n: number; x: number; dx: number } | null>(null);
  const onDown = (e: MouseEvent, c: Cue) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    selectCue(lane.id, c.n);
    if (kept) return;
    drag.current = { n: c.n, x: e.clientX, dx: 0 };
    const el = e.currentTarget as HTMLElement;
    const left0 = parseFloat(el.style.left);
    const mv = (m: MouseEvent) => {
      if (!drag.current) return;
      drag.current.dx = m.clientX - drag.current.x;
      el.style.left = `${left0 + drag.current.dx}px`;
    };
    const up = () => {
      window.removeEventListener('mousemove', mv);
      window.removeEventListener('mouseup', up);
      const d = drag.current;
      drag.current = null;
      el.style.left = `${left0}px`;
      if (!d || Math.abs(d.dx) < 3) return;
      const delta = dragDelta(d.dx, ed().view.spp, grid());
      if (Math.abs(delta) > 0.0005) previewSubEdit(lane.id, moveCueReq(trackOf(lane.id), d.n, delta));
    };
    window.addEventListener('mousemove', mv);
    window.addEventListener('mouseup', up);
  };
  return (
    <>
      {cues.map((c) => {
        const p = span(v, c.s, c.e);
        const g = c.gs !== undefined && c.ge !== undefined ? span(v, c.gs, c.ge) : null;
        const m = moved.get(c.n);
        const flagged = !!c.f?.length;
        const cls = ['cue', flagged ? 'cue--flag' : '', sel === c.n ? 'cue--sel' : '', m ? 'cue--moving' : ''].join(' ');
        const tip = `#${c.n} ${cueTc(c.s)}–${cueTc(c.e)}${c.t ? '\n' + c.t : ''}${c.o != null ? `\n✎ edited — ${wasWords(c)}` : ''}${c.m ? '\n! ' + c.m : ''}${kept ? '' : '\nDrag to move it (a suggestion until Enter)'}`;
        return <>
          {g && <span class="cue cue--ghost" style={{ left: `${g.left}px`, width: `${g.width}px` }} title="Original position — shown until the cut is confirmed"></span>}
          <span class={cls} style={{ left: `${p.left}px`, width: `${p.width}px` }} title={tip} role="button" tabIndex={-1}
            aria-label={`Cue ${c.n}${flagged ? ', to check' : ''}: ${oneLine(c.t) || 'image'}`}
            onMouseDown={(e) => onDown(e, c)} onDblClick={(e) => { e.stopPropagation(); selectCue(lane.id, c.n, true); }}>
            {showsText(p.width) && <span class="cue__text">{flagged ? '! ' : ''}{c.o != null ? '✎ ' : ''}{oneLine(c.t)}</span>}
          </span>
          {m && m.start !== null && m.end !== null && (() => { const q = span(v, m.start!, m.end!); return <span class="cue cue--sug" style={{ left: `${q.left}px`, width: `${q.width}px` }} title={`Suggested: ${pre!.label}`}>{showsText(q.width) && <span class="cue__text">{signed(m.start! - c.s, 2)}</span>}</span>; })()}
        </>;
      })}
      {pre && <span class="region-tag preview-tag">Preview — {pre.label} · {pre.moved} cue(s) · Enter applies · Esc reverts</span>}
    </>
  );
}

/** The link words on a lane head ("⛓ follows Ukrainian MVO"). */
export function LinkTag({ lane }: { lane: Lane }) {
  const w = linkWords(lane);
  if (!w) return null;
  return <span class="link-tag ell" title={lane.kind === 'result' ? 'Subtitle tracks linked to this audio follow every edit of it' : 'Follows every edit of that audio: offset, speed sections, cuts, fills, slips, your edits'}>{w}</span>;
}

/** The Subtitles tool group. */
/** The subtitle tools in Check's toolbar: one "Subtitles ▾"
 * menu — Shift… (H), Two-point… (2), Section offset…, Link…, Cues (C). */
export function SubsToolGroup() {
  const s = useEd();
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const lanes = s.tl?.lanes.filter((l) => l.kind === 'subtitles') ?? [];
  if (!lanes.length) return null;
  const cur = subsLane(currentSubsLane() ?? '');
  const item = (label: string, k: string, tip: string, f: () => void) => (
    <button class="menu__item" type="button" title={tip} onClick={() => { setOpen(false); f(); }}><span>{label}</span>{k && <span class="kbd">{k}</span>}</button>
  );
  return (
    <div class="more-wrap more-wrap--inline">
      <button ref={btn} class={open ? 'tbtn on' : 'tbtn'} type="button" aria-expanded={open} aria-haspopup="menu" title="Subtitle tools: shift, two-point sync, section offset, link, the cue list" onClick={() => setOpen(!open)}><span class="tb-word">Subtitles</span><span class="tb-short">Subs</span> ▾</button>
      {open && (
        <Anchored anchor={btn.current} onClose={() => setOpen(false)} label="Subtitles">
          {item('Shift…', K('sub_shift'), 'Shift all cues, or the selected range, by an amount', () => openSubDialog('shift'))}
          {item('Two-point sync…', K('sub_two_point'), 'Pick a cue near the start and one near the end and where each belongs; one offset and one stretch', () => openSubDialog('two_point'))}
          {item('Section offset…', '', 'An offset for one section of the track (the selection, or the next 60 s from the playhead)', () => openSubDialog('section'))}
          {item(cur?.subs?.follows_name ? `⛓ Linked to ${shortAudio(cur.subs.follows_name)}…` : '⛓ Link…', '', 'Link the subtitles to an audio track: they follow every edit of it', () => openSubDialog('link'))}
          {item(ed().bottom === 'cues' ? 'Close the cue list' : 'Cue list (Cues tab)', K('cue_list'), 'The cue list under the lanes: time, duration, text, search', () => setBottom(ed().bottom === 'cues' ? null : 'cues'))}
        </Anchored>
      )}
    </div>
  );
}

/** The eye on a subtitle lane's head: this track is the one line under
 * the video, or click to make it so. */
export function ViewEye({ lane }: { lane: { id: string; kind: string; name: string } }) {
  const s = useEd();
  if (lane.kind !== 'subtitles') return null;
  const on = underVideo(s.tl?.lanes ?? [], underChoice(), 0).lane === lane.id;
  return (
    <button class={on ? 'df-ms ms-on' : 'df-ms'} type="button" aria-pressed={on} aria-label={`${lane.name} under the video`}
      title={on ? 'This track is the subtitle under the video — click to show none' : 'Show this track under the video (one track at a time)'}
      onClick={(e) => { e.stopPropagation(); setUnder(on ? 'none' : lane.id); }}>👁</button>
  );
}

/** The subtitle panel: in the inspector the selected cue, the
 * link, the sync cascade and the hand edits; as Check's Cues tab
 * the track's cue list with its checks and search. */
export function SubsPanel({ mode = 'inspector' }: { mode?: 'inspector' | 'cues' }) {
  const s = useEd();
  const laneId = currentSubsLane();
  const lane = laneId ? subsLane(laneId) : undefined;
  if (!lane) return mode === 'cues' ? <p class="df-caption m0">No subtitle tracks in this project.</p> : null;
  if (mode === 'inspector' && !s.subs.cue) return null;
  const info = lane.subs;
  const cues = lane.cues ?? [];
  const sel = s.subs.cue?.lane === lane.id ? cues.find((c) => c.n === s.subs.cue!.n) : undefined;
  const found = searchCues(cues, s.subs.query);
  const flagged = cues.filter((c) => c.f?.length).length;
  const others = s.tl?.lanes.filter((l) => l.kind === 'subtitles') ?? [];
  return (
    <div class="subs-panel col">
      <div class="row" style={{ gap: '6px', flexWrap: 'wrap' }}>
        <span class="h-heading ell">{lane.name}</span>
        {others.length > 1 && <select class="input input--sm" aria-label="Subtitle track" value={lane.id} onChange={(e) => selectCue((e.target as HTMLSelectElement).value, null)}>
          {others.map((l) => <option value={l.id}>{l.name}</option>)}
        </select>}
      </div>
      {mode === 'inspector' && (info?.kept ? <span class="df-caption">Kept as is from the base — in sync with its video; give it the Sync role to edit its timing.</span> : (
        <>
          <div class="row" style={{ gap: '6px', flexWrap: 'wrap' }}>
            <span class="df-chip">{info?.follows_name ? `⛓ Follows ${info.follows_name}` : methodWords(info?.method)}</span>
            <button class="df-btn df-btn--sm" type="button" onClick={() => openSubDialog('link', lane.id)}>{info?.follows_name ? 'Change link…' : 'Link to audio…'}</button>
          </div>
          {info?.follows_name && <span class="df-caption">Follows its offset, cuts, fills, speed sections and your edits to it — recomputed after every edit of that audio.</span>}
          <span class="section-label">Sync method — first that works</span>
          <div class="row cascade" style={{ gap: '4px', flexWrap: 'wrap' }}>
            {cascade(info?.method).map((c, i) => <span class={c.used ? 'df-chip df-chip--ok' : 'df-chip'}>{c.used ? '✓ ' : ''}{c.label}{i < 3 ? ' →' : ''}</span>)}
          </div>
          {!!info?.edits.length && (
            <>
              <span class="section-label">Hand edits ({info.edits.length})</span>
              {info.edits.map((e) => <span class="df-caption">· {e.label}</span>)}
              <button class="df-btn df-btn--sm" type="button" onClick={() => clearSubEdits(lane.id)}>Remove hand edits</button>
            </>
          )}
        </>
      ))}
      {mode === 'inspector' && sel && (
        <>
          <span class="section-label">Selected cue #{sel.n} · {cueTc(sel.s)}–{cueTc(sel.e)}{sel.o != null ? ' · ✎ edited' : ''}</span>
          {s.subs.editing?.where === 'inspector' && s.subs.editing.lane === lane.id && s.subs.editing.n === sel.n
            ? <CueTextEditor lane={lane.id} cue={sel} />
            : sel.t && <blockquote class="df-quote m0" lang="uk" onDblClick={() => openCueText(lane.id, sel.n, 'inspector')}>{sel.t}</blockquote>}
          {sel.o != null && <span class="df-caption" lang="uk">{wasWords(sel)}</span>}
          {sel.t && <div class="row" style={{ flexWrap: 'wrap', gap: '6px' }}>
            <button class="df-btn df-btn--sm" type="button" title="Change what the cue reads; its times and style tags stay (F2)" onClick={() => openCueText(lane.id, sel.n, 'inspector')}>Edit text <span class="kbd">F2</span></button>
            {sel.o != null && <button class="df-btn df-btn--sm" type="button" title="Undo the text edit of this cue only" onClick={() => { closeCueText(); void originalCueText(lane.id, sel.n); }}>Back to the original</button>}
            <button class="df-btn df-btn--sm" type="button" title="Leave this cue out of the release (kept after a re-sync; Ctrl+Z or Restore in the Cues tab brings it back)" onClick={() => void deleteCues(lane.id, [sel.n])}>Delete cue <span class="kbd">Del</span></button>
          </div>}
          {sel.m && <span class="df-caption warn">! {sel.m}</span>}
          {!info?.kept && (
            <div class="row" style={{ flexWrap: 'wrap', gap: '6px' }}>
              <button class="df-btn df-btn--sm" type="button" title="Move it by one video/audio frame" onClick={() => previewSubEdit(lane.id, moveCueReq(trackOf(lane.id), sel.n, -(grid() || 0.04)))}>◂ Earlier</button>
              <button class="df-btn df-btn--sm" type="button" onClick={() => previewSubEdit(lane.id, moveCueReq(trackOf(lane.id), sel.n, grid() || 0.04))}>Later ▸</button>
              <button class="df-btn df-btn--sm" type="button" title="Start it at the playhead" onClick={() => previewSubEdit(lane.id, moveCueReq(trackOf(lane.id), sel.n, s.player.pos - sel.s))}>Start at playhead</button>
              {sel.f?.some((k) => k === 'cut' || k === 'jump' || k === 'overlap') && <button class="df-btn df-btn--sm" type="button" title="Leave it out of the output" onClick={() => previewSubEdit(lane.id, { action: 'drop_cue', cue: sel.n })}>Drop cue</button>}
            </div>
          )}
          {sel.f?.includes('cut') && <span class="df-caption">As written it ends (or starts) at the cut — that is the default fix. Subtitle edits never re-encode audio.</span>}
        </>
      )}
      {mode === 'cues' && (
        <>
          <div class="row" style={{ gap: '6px' }}>
            <span class="section-label">Cues {cues.length}{flagged ? ` · ${flagged} to check` : ''}{info?.texts ? ` · ${info.texts} edited` : ''}{deletedCount(info?.deleted)}</span>
            <span class="sp"></span>
            {sel?.t && <button class="df-btn btn-xs" type="button" title={`Edit the text of cue #${sel.n} (F2, or double-click its row)`} onClick={() => openCueText(lane.id, sel.n, 'list')}>Edit text #{sel.n}</button>}
            {sel?.t && <button class="df-btn btn-xs" type="button" title={`Leave cue #${sel.n} out of the release (Delete key); kept after a re-sync`} onClick={() => void deleteCues(lane.id, [sel.n])}>Delete #{sel.n}</button>}
            {sel && sel.o != null && <button class="df-btn btn-xs" type="button" title={wasWords(sel)} onClick={() => { closeCueText(); void originalCueText(lane.id, sel.n); }}>Back to the original</button>}
            <input class="input input--sm" type="search" placeholder="Search text, #42, or !" aria-label="Search cues" value={s.subs.query} onInput={(e) => setCueQuery((e.target as HTMLInputElement).value)} />
          </div>
          <div class="cue-list" role="listbox" aria-label="Cue list">
            <div class="cl cl--head df-caption"><span>#</span><span>Start</span><span>Dur</span><span>Text</span></div>
            {found.slice(0, 400).map((c) => {
              const r = cueRow(c);
              if (s.subs.editing?.where === 'list' && s.subs.editing.lane === lane.id && s.subs.editing.n === c.n) {
                return <div class="cl cl--sel cl--edit" role="option" aria-selected>
                  <span class="df-mono">{r.n}</span><span class="df-mono">{r.start}</span><span class="df-mono">{r.dur}</span><CueTextEditor lane={lane.id} cue={c} />
                </div>;
              }
              const tip = [r.flag, c.o != null ? `✎ ${wasWords(c)}` : ''].filter(Boolean).join('\n');
              return <div class={`cl${s.subs.cue?.n === c.n && s.subs.cue?.lane === lane.id ? ' cl--sel' : ''}${c.f?.length ? ' cl--flag' : ''}`} role="option" aria-selected={s.subs.cue?.n === c.n} title={tip || undefined}
                onClick={() => selectCue(lane.id, c.n, true)} onDblClick={() => c.t && openCueText(lane.id, c.n, 'list')}>
                <span class="df-mono">{r.n}</span><span class="df-mono">{r.start}</span><span class="df-mono">{r.dur}</span><span class="ell" lang="uk">{c.f?.length ? '! ' : ''}<EditedMark cue={c} />{r.text}</span>
              </div>;
            })}
            {found.length > 400 && <span class="df-caption">{found.length - 400} more — narrow the search.</span>}
            {(info?.deleted_cues ?? []).map((c) => {
              const r = deletedRow(c);
              return <div class="cl cl--deleted" role="option" aria-selected={false} title={r.note}>
                <span class="df-mono">{r.n}</span><span class="df-mono">{c.s != null ? cueTc(c.s) : '—'}</span><span class="df-mono df-muted">deleted</span>
                <span class="row g6"><s class="ell df-muted" lang="uk">{r.text}</s><button class="df-btn btn-xs" type="button" title="Bring this cue back into the release (one history node)" onClick={() => void restoreCues(lane.id, [c.n])}>Restore</button></span>
              </div>;
            })}
            {!found.length && <span class="df-caption">No cues match.</span>}
          </div>
        </>
      )}
    </div>
  );
}

/** The subtitle dialogs. Each previews on the timeline first. */
export function SubsDialog() {
  const s = useEd();
  const d = s.subs.dialog;
  if (!d) return null;
  const lane = subsLane(d.lane);
  const v = d.values;
  const set = (k: string) => (e: Event) => setSubDialogValues({ [k]: (e.target as HTMLInputElement).value });
  const cues = lane?.cues ?? [];
  const cueOf = (n: any) => cues.find((c) => c.n === Number(n));
  const fits = s.tl?.lanes.filter((l) => l.kind === 'result' && l.fit) ?? [];
  let body;
  let title = '';
  let canPreview = true;
  if (d.kind === 'shift') {
    title = `Shift — ${lane?.name ?? ''}`;
    body = <>
      <label class="field"><span>By (seconds)</span><input class="input input--mono" type="number" step="0.01" value={v.delta} onInput={set('delta')} autoFocus /></label>
      <div class="row" style={{ gap: '8px' }}>
        <label class="row df-caption"><input type="radio" checked={v.scope !== 'range'} onChange={() => setSubDialogValues({ scope: 'all' })} />All cues</label>
        <label class="row df-caption"><input type="radio" checked={v.scope === 'range'} disabled={v.from === undefined} onChange={() => setSubDialogValues({ scope: 'range' })} />Cues starting in the selection{v.from !== undefined ? ` (${cueTc(v.from)}–${cueTc(v.to)})` : ''}</label>
      </div>
    </>;
  } else if (d.kind === 'section') {
    title = `Section offset — ${lane?.name ?? ''}`;
    body = <>
      <label class="field"><span>From</span><input class="input input--mono" type="number" step="0.1" value={v.from} onInput={set('from')} /></label>
      <label class="field"><span>To</span><input class="input input--mono" type="number" step="0.1" value={v.to} onInput={set('to')} /></label>
      <label class="field"><span>Offset (s)</span><input class="input input--mono" type="number" step="0.01" value={v.delta} onInput={set('delta')} autoFocus /></label>
      <span class="df-caption">Cues starting in the section move; its ends sit in the gaps between cues, so no cue is split.</span>
    </>;
  } else if (d.kind === 'two_point') {
    title = `Two-point sync — ${lane?.name ?? ''}`;
    const a = cueOf(v.a);
    const b = cueOf(v.b);
    const w = a && b ? twoPointWords(a.s, Number(v.a_at), b.s, Number(v.b_at), s.tl?.video?.fps) : { ok: false, text: 'Pick two cues.' };
    canPreview = w.ok;
    const pick = (k: 'a' | 'b') => (e: Event) => { const c = cueOf((e.target as HTMLInputElement).value); setSubDialogValues({ [k]: (e.target as HTMLInputElement).value, [`${k}_at`]: c?.s ?? v[`${k}_at`] }); };
    body = <>
      <span class="df-caption">Pick a cue near the start and one near the end, then set where each really belongs (the playhead button takes the current time). One offset and one stretch for the whole track.</span>
      <table class="tp-table"><thead><tr><th></th><th>Cue</th><th>Now</th><th>Belongs at</th></tr></thead><tbody>
        {(['a', 'b'] as const).map((k) => { const c = cueOf(v[k]); return <tr>
          <td>{k === 'a' ? 'Start' : 'End'}</td>
          <td><input class="input input--mono input--sm" type="number" min="1" value={v[k]} onInput={pick(k)} aria-label={`${k === 'a' ? 'Start' : 'End'} cue number`} /><span class="df-caption ell"> {c ? oneLine(c.t).slice(0, 28) : ''}</span></td>
          <td class="df-mono">{c ? cueTc(c.s) : '—'}</td>
          <td><input class="input input--mono input--sm" type="number" step="0.01" value={v[`${k}_at`]} onInput={set(`${k}_at`)} aria-label={`Where the ${k === 'a' ? 'start' : 'end'} cue belongs, seconds`} /><button class="df-btn df-btn--sm" type="button" onClick={() => setSubDialogValues({ [`${k}_at`]: s.player.pos.toFixed(3) })}>Playhead</button></td>
        </tr>; })}
      </tbody></table>
      <span class={w.ok ? 'df-caption' : 'df-caption warn'}>= {w.text}</span>
    </>;
  } else {
    title = `Follow an audio track — ${lane?.name ?? ''}`;
    canPreview = false;
    const cur = lane?.follows;
    body = <div class="df-options">
      {fits.map((f) => <div class={cur === f.fit ? 'df-option df-option--on' : 'df-option'} onClick={() => { closeSubDialog(); linkSubs(d.lane, f.fit!); }}>
        <span class="df-radio"></span><div class="col g0"><b>{f.name}</b><span class="df-caption">fitted{trackOf(d.lane).split(':')[0] === f.fit!.split(':')[0] ? ' · same file · recommended' : ' · another file'} — follows every edit of it</span>
          <button class="df-btn df-btn--sm" type="button" title="Align the cues to this audio's speech (whisper), then follow its fit — for subtitles not timed to this audio" onClick={(e) => { e.stopPropagation(); closeSubDialog(); linkSubs(d.lane, f.fit!, true); }}>Align to its speech, then follow</button></div></div>)}
      {!fits.length && <span class="df-caption">No fitted audio yet: give an audio track the Fit role and analyze it.</span>}
      <div class={!cur ? 'df-option df-option--on' : 'df-option'} onClick={() => { closeSubDialog(); linkSubs(d.lane, null); }}>
        <span class="df-radio"></span><div class="col g0"><b>Don't follow</b><span class="df-caption">sync by base subtitles, speech or by hand (the cascade)</span></div></div>
      <span class="df-caption">Kept (base) audio has no edits to follow, so it isn't listed.</span>
    </div>;
  }
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-label={title} onKeyDown={(e) => { if (e.key === 'Escape') closeSubDialog(); if (e.key === 'Enter' && canPreview) { e.preventDefault(); previewDialog(); } e.stopPropagation(); }}>
      <div class="df-dialog col">
        <h2 class="df-dialog__title">{title}</h2>
        {body}
        <div class="row" style={{ justifyContent: 'flex-end', gap: '8px' }}>
          <button class="df-btn" type="button" onClick={closeSubDialog}>Cancel</button>
          {d.kind !== 'link' && <button class="df-btn df-btn--primary" type="button" disabled={!canPreview} onClick={previewDialog}>Preview on the timeline</button>}
        </div>
        {d.kind !== 'link' && <span class="df-caption">The moved cues show dashed until you press Enter (apply) or Esc. Subtitle edits never re-encode audio.</span>}
      </div>
    </div>
  );
}

/** Enter / Esc for a subtitle preview; true when handled. */
export function subsKey(k: string): boolean {
  const s = ed();
  if (s.subs.preview && k === 'Enter') { applySubEdit(); return true; }
  if (s.subs.preview && k === 'Escape') { cancelSubEdit(); return true; }
  if (s.subs.cue && k === 'Escape') { selectCue(s.subs.cue.lane, null); return true; }
  return false;
}
