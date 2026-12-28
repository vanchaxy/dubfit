// Check → Match: how one dub is synced, and sync by hand. Base
// time on top, the dub's file time below on the same scale, the matched
// sections as bands, removed pieces, anchors and the user's sync points;
// the same selection as the lanes. Every change is one `sync_edit` /
// `sync_rematch` / `analyze_sync` call: one history
// node, on the lanes at once, undoable.

import { askConfirm } from '../ask';
import { useEffect, useRef, useState } from 'preact/hooks';
import { dubName, run, toast, trackHead } from '../actions';
import { call } from '../bridge';
import { TimeInput } from '../components/timeinput';
import {
  anchorCount, anchorsInFileTime, boundaryNear, ignoredWords, splitAnchors, matchCalls, matchGeom, sectionAt, selectionOnBase, selectionOnFile, syncWords,
  type MatchCall, type Section, type SyncEdits,
} from '../check/match';
import { laneCtx } from '../editor/grid';
import { ed, pushMix, seek, select, setEd, useEd } from '../editor/state';
import { endOf, tc } from '../editor/timemap';

type Tool = 'shift' | 'boundary' | 'point';

const RULER = 20;

function useSize<T extends HTMLElement>(): [preact.RefObject<T | null>, { w: number; h: number }] {
  const ref = useRef<T>(null);
  const [size, setSize] = useState({ w: 800, h: 160 });
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const o = new ResizeObserver(() => setSize({ w: Math.max(200, el.clientWidth), h: Math.max(90, el.clientHeight) }));
    o.observe(el);
    return () => o.disconnect();
  }, []);
  return [ref, size];
}

async function send(c: MatchCall, done?: string): Promise<any> {
  return run(c.tool, c.args, done);
}

/** The dub the Match tab shows: the selected or pointed lane's fit, else
 * the moment's first dub, else the first fitted lane. */
function chosenFit(): string | null {
  const s = ed();
  const lanes = s.tl?.lanes ?? [];
  const fits = lanes.filter((l) => l.kind === 'result' && l.fit).map((l) => l.fit!);
  const of = (id?: string | null) => lanes.find((l) => l.id === id)?.fit ?? null;
  const pick = s.matchFit && fits.includes(s.matchFit) ? s.matchFit : of(s.sel?.lane) ?? of(s.pointer) ?? s.momentTracks?.find((t) => fits.includes(t)) ?? fits[0] ?? null;
  return pick;
}

export function MatchPanel() {
  const s = useEd();
  const fit = chosenFit();
  const lanes = s.tl?.lanes ?? [];
  const fits = lanes.filter((l) => l.kind === 'result' && l.fit);
  const resLane = lanes.find((l) => l.kind === 'result' && l.fit === fit);
  const [edits, setEdits] = useState<SyncEdits | null>(null);
  const [refTrack, setRefTrack] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>('shift');
  const [anchorsOn, setAnchorsOn] = useState(true);
  const [ignoredOn, setIgnoredOn] = useState(true);
  const [secN, setSecN] = useState<number | null>(null);
  const [pending, setPending] = useState<number | null>(null);
  const [drag, setDrag] = useState<null | { kind: 'sel-top' | 'sel-bot' | 'shift' | 'boundary'; x0: number; x1: number; at?: number }>(null);
  const [box, size] = useSize<HTMLDivElement>();

  useEffect(() => {
    if (!fit) return;
    let live = true;
    call<SyncEdits>('sync_edits', { track: fit }).then((d) => live && setEdits(d)).catch(() => live && setEdits(null));
    call<any>('fits_list').then((d) => {
      const f = (d?.fits ?? []).find((x: any) => x.track === fit);
      if (live) setRefTrack(f?.reference ?? null);
    }).catch(() => null);
    return () => { live = false; };
  }, [fit, s.tl?.head]);

  if (!fit || !resLane) return <div class="text-panel"><p class="df-caption m0">No synced dub to show: run Sync first, then pick a dub's lane.</p></div>;

  const pieces = s.tl?.maps?.[fit] ?? [];
  const sections: Section[] = edits?.track === fit ? edits.sections : [];
  const points = edits?.track === fit ? edits.points : [];
  const a = s.view.start, b = endOf(s.view);
  const W = size.w, H = size.h;
  const anch = splitAnchors(anchorsInFileTime(s.tl?.anchors?.[fit], pieces), pieces);
  const g = matchGeom(pieces, a, b, W, { sections, anchors: anchorsOn ? anch.used : [], ignored: anchorsOn && ignoredOn ? anch.ignored : [], points });
  const tOf = (x: number) => a + x * g.spp;
  const fOf = (x: number) => g.f0 + x * g.spp;
  const ctx = laneCtx(resLane, s.tl?.video?.fps ?? null);
  const frame = resLane.frame_secs || 1024 / 48000;
  const name = dubName(resLane.name, resLane.fit);
  const refLanes = lanes.filter((l) => l.kind === 'reference');
  const refName = (t: string | null) => (t ? trackHead(refLanes.find((l) => l.id === `ref:${t}`)?.name ?? t) : '—');
  const other = refLanes.map((l) => l.id.replace(/^ref:/, '')).find((t) => t !== refTrack) ?? null;
  const sec = sections.find((x) => x.number === secN) ?? (s.sel ? sectionAt(sections, (s.sel.a + s.sel.b) / 2) : sectionAt(sections, s.player.pos));
  const words = syncWords(sections, pieces);
  const sel = s.sel && s.sel.b > s.sel.a ? s.sel : null;
  const selFile = sel ? selectionOnFile(pieces, sel.a, sel.b) : null;
  const yTop = RULER + 2, yBot = H - RULER - 2;

  const xOf = (e: PointerEvent | MouseEvent) => {
    const r = (e.currentTarget as Element).getBoundingClientRect();
    return Math.max(0, Math.min(W, ((e.clientX - r.left) / Math.max(1, r.width)) * W));
  };
  const yOf = (e: PointerEvent | MouseEvent) => {
    const r = (e.currentTarget as Element).getBoundingClientRect();
    return ((e.clientY - r.top) / Math.max(1, r.height)) * H;
  };
  const selectBase = (x: number, y: number) => select({ a: Math.min(x, y), b: Math.max(x, y), lane: resLane.id });

  const down = (e: PointerEvent) => {
    (e.currentTarget as Element).setPointerCapture?.(e.pointerId);
    const x = xOf(e), y = yOf(e);
    if (tool === 'point') {
      if (y < H / 2) { setPending(tOf(x)); toast(`Base ${tc(tOf(x))} — now click the same sound in the file (lower half); Esc cancels`); }
      else if (pending != null) { const bt = pending; setPending(null); void send(matchCalls.point(fit, bt, fOf(x)), 'Sync point added'); }
      return;
    }
    if (y < yTop) return setDrag({ kind: 'sel-top', x0: x, x1: x });
    if (y > yBot) return setDrag({ kind: 'sel-bot', x0: x, x1: x });
    if (tool === 'boundary') {
      const at = boundaryNear(sections, tOf(x), 10 * g.spp);
      if (at == null) return toast('No boundary here: drag where one section ends and the next begins', true);
      return setDrag({ kind: 'boundary', x0: x, x1: x, at });
    }
    setDrag({ kind: 'shift', x0: x, x1: x, at: tOf(x) });
  };
  const move = (e: PointerEvent) => { if (drag) setDrag({ ...drag, x1: xOf(e) }); };
  const up = () => {
    const d = drag;
    setDrag(null);
    if (!d) return;
    const dx = d.x1 - d.x0;
    if (d.kind === 'sel-top') {
      if (Math.abs(dx) < 2) return void seek(tOf(d.x0));
      return selectBase(tOf(d.x0), tOf(d.x1));
    }
    if (d.kind === 'sel-bot') {
      if (Math.abs(dx) < 2) return;
      const r = selectionOnBase(pieces, fOf(Math.min(d.x0, d.x1)), fOf(Math.max(d.x0, d.x1)));
      return r ? selectBase(r[0], r[1]) : toast('That stretch of the file is not in the result (removed)', true);
    }
    if (d.kind === 'boundary') {
      if (Math.abs(dx) < 2) return;
      return void send(matchCalls.boundary(fit, d.at!, d.at! + dx * g.spp), 'Boundary moved');
    }
    // Shift: a click picks the section; a drag of the band shifts it.
    const t = d.at!;
    const pickd = sectionAt(sections, t);
    if (Math.abs(dx) < 3) { setSecN(pickd?.number ?? null); return; }
    if (!pickd) return toast('Nothing of the dub plays there (a fill): nothing to shift', true);
    setSecN(pickd.number);
    void send(matchCalls.shift(fit, t, dx * g.spp), `Section ${pickd.number} shifted`);
  };

  const nudge = (k: number) => { if (sec) void send(matchCalls.shift(fit, (sec.base_start + sec.base_end) / 2, k * frame)); };
  const again = () => {
    if (!sel) return toast('Select a range first (drag on either ruler or on the lanes)', true);
    void send(matchCalls.again(fit, sel.a, sel.b), `Finding ${name} again in ${tc(sel.a)}–${tc(sel.b)}…`);
  };
  const split = () => void send(matchCalls.split(fit, ed().player.pos), 'Split at the playhead');
  const together = async () => {
    const r = sel ?? (sec ? { a: sec.base_start, b: Math.min(sec.base_end, sec.base_start + 10) } : null);
    if (!r) return;
    const all = lanes.filter((l) => l.audio === 'ready').map((l) => l.id);
    const on = [resLane.id, refTrack ? `ref:${refTrack}` : ''];
    await call('app_player', { cmd: 'mix', lanes: all.map((x) => ({ id: x, mute: !on.includes(x), solo: on.includes(x) })), mode: 'normal' }).catch(() => null);
    await call('app_player', { cmd: 'play', from: r.a, to: r.b }).catch(() => null);
    setTimeout(() => void pushMix(), Math.max(300, (r.b - r.a) * 1000 + 200));
  };
  const reset = async () => {
    const p = await call<any>('sync_edit', matchCalls.resetPreview(fit).args).catch((e) => { toast(String(e?.error ?? e), true); return null; });
    if (!p) return;
    if (!(await askConfirm({ title: `Reset ${name}'s sync to automatic?`, body: `${p.starts_over?.words ?? ''}.\n\nIt is one change you can undo.`, ok: 'Reset' }))) return;
    void send(matchCalls.reset(fit), `Resetting ${name}'s sync…`);
  };
  const key = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).closest('input, select, textarea')) return;
    const k = e.key;
    const done = () => { e.preventDefault(); e.stopPropagation(); };
    if (k === 'h' || k === 'H') { setTool('shift'); return done(); }
    if (k === 'b' || k === 'B') { setTool('boundary'); return done(); }
    if (k === 'p' || k === 'P') { setTool('point'); return done(); }
    if (k === '/') { split(); return done(); }
    if (k === 'r' || k === 'R') { again(); return done(); }
    if (k === 'e' || k === 'E') { void together(); return done(); }
    if (k === 'Escape' && pending != null) { setPending(null); return done(); }
    if ((k === 'ArrowLeft' || k === 'ArrowRight') && sec && tool === 'shift') { nudge((k === 'ArrowLeft' ? -1 : 1) * (e.shiftKey ? 10 : 1)); return done(); }
  };

  const tools: [Tool | 'split' | 'again', string, string, string][] = [
    ['shift', 'Shift section', 'H', 'Drag a band, or type its offset; ◂/▸ one frame'],
    ['boundary', 'Boundary', 'B', 'Drag where one section ends and the next begins'],
    ['point', 'Sync point', 'P', 'Click the base (upper half), then the same sound in the file (lower half)'],
    ['split', 'Split', '/', 'Split the section at the playhead'],
    ['again', 'Find again here', 'R', 'Run the match again on the selection only'],
  ];
  const removedBefore = sec ? g.removed.find((r) => Math.abs(r.at - sec.base_start) < 1e-3) : undefined;
  const shiftPx = drag?.kind === 'shift' ? drag.x1 - drag.x0 : 0;
  const dragSec = drag?.kind === 'shift' ? sectionAt(sections, drag.at!)?.number : undefined;

  return (
    <div class="match-panel" tabIndex={0} onKeyDown={key as any} aria-label={`Match: how ${name} is synced`}>
      <div class="match-side">
        <div class="row g6"><b class="ell">{name} — its sync</b>
          {fits.length > 1 && <select class="input input--xs" aria-label="Dub" value={fit} onChange={(e) => setEd({ matchFit: (e.target as HTMLSelectElement).value })}>
            {fits.map((l) => <option value={l.fit}>{dubName(l.name, l.fit)}</option>)}
          </select>}
        </div>
        <dl class="match-dl">
          <dt>Synced to</dt><dd>{refName(refTrack)}</dd>
          <dt>Sections</dt><dd>{words.sections}</dd>
          <dt>Speed</dt><dd>{words.speed}</dd>
          <dt>Removed</dt><dd>{words.removed}</dd>
          <dt>Anchors</dt><dd title="Ignored: the same sound found again elsewhere (a repeated sting or music); the match does not follow them">{anchorCount(anch.used.length, anch.ignored.length)}</dd>
        </dl>
        <div class="row g4 wrap">
          <button class="df-btn btn-xs" type="button" title="Match this dub again with its sync points (one undo step)" onClick={async () => { if (await askConfirm({ title: `Sync ${name} again?`, body: 'Its decisions start over; sync points are kept.', ok: 'Sync again' })) void send({ tool: 'analyze_sync', args: { track: fit, ads: false } }, `Syncing ${name} again…`); }}>Sync again…</button>
          {other && <button class="df-btn btn-xs" type="button" title="Match against the other base audio track: the reference and the match in one undo step" onClick={async () => { if (await askConfirm({ title: `Match ${name} against ${refName(other)}?`, body: 'Its decisions start over.', ok: 'Match again' })) void send(matchCalls.against(fit, other), `Matching ${name} against ${refName(other)}…`); }}>Against {refName(other)}…</button>}
          <button class="df-btn df-btn--quiet btn-xs" type="button" title="A looser coarse match (13 of 32 bits) and a 6 s anchor search" onClick={async () => { if (await askConfirm({ title: `A wider search for ${name}?`, body: 'Its decisions start over.', ok: 'Search wider' })) void send(matchCalls.wide(fit), `A wider search for ${name}…`); }}>Wider search…</button>
        </div>
      </div>
      <div class="match-main">
        <div class="row g4 match-tools" role="toolbar" aria-label="Match tools">
          {tools.map(([id, n, k, tip]) => (
            <button type="button" class={tool === id ? 'tbtn tbtn--xs on' : 'tbtn tbtn--xs'} title={`${tip} (${k})`} aria-pressed={tool === id}
              onClick={() => (id === 'split' ? split() : id === 'again' ? again() : setTool(id))}>{n} <span class="df-kbd">{k}</span></button>
          ))}
          <label class="row g4 df-caption"><input type="checkbox" checked={anchorsOn} onChange={() => setAnchorsOn(!anchorsOn)} />Anchors</label>
          {anch.ignored.length > 0 && <label class="row g4 df-caption" title="Anchors the matcher ignored, drawn dashed"><input type="checkbox" checked={ignoredOn} disabled={!anchorsOn} onChange={() => setIgnoredOn(!ignoredOn)} />Ignored ({anch.ignored.length})</label>}
          <span class="sp"></span>
          {pending != null && <span class="df-caption">Base {tc(pending)} — click the same sound in the file below · Esc</span>}
          {sel && selFile && <span class="df-caption df-mono">{tc(sel.a)}–{tc(sel.b)} ↔ file {tc(selFile[0])}–{tc(selFile[1])}</span>}
        </div>
        <div class="match-view" ref={box}>
          <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`Base time over ${name}'s file time`}
            onPointerDown={down as any} onPointerMove={move as any} onPointerUp={up} style={{ cursor: tool === 'boundary' ? 'ew-resize' : tool === 'point' ? 'crosshair' : 'grab' }}>
            <rect x={0} y={0} width={W} height={RULER} class="mv-ruler" />
            <rect x={0} y={H - RULER} width={W} height={RULER} class="mv-ruler" />
            <text x={4} y={14} class="mv-label">base time</text>
            <text x={4} y={H - 6} class="mv-label">{name} file time</text>
            {g.bands.map((x) => {
              const off = x.section === dragSec ? shiftPx : 0;
              if (x.kind === 'fill') return <rect x={x.top[0]} y={yTop} width={Math.max(1, x.top[1] - x.top[0])} height={24} class="mv-fill"><title>Filled from the base: nothing of the dub here</title></rect>;
              const [t0, t1] = x.top, [b0, b1] = x.bot!;
              const on = sec && x.section === sec.number;
              return <path d={`M${t0} ${yTop} L${t1} ${yTop} L${b1 + off} ${yBot} L${b0 + off} ${yBot} Z`} class={on ? 'mv-band on' : 'mv-band'}><title>{sections.find((q) => q.number === x.section)?.words ?? ''}</title></path>;
            })}
            {g.removed.map((r) => <g><rect x={r.x[0]} y={yBot} width={Math.max(2, r.x[1] - r.x[0])} height={RULER} class="mv-removed" /><text x={r.x[0]} y={yBot - 4} class="mv-note">{r.repeat ? 'repeated' : 'removed'} {r.secs.toFixed(2)} s</text></g>)}
            {g.anchors.map(([x0, x1]) => <line x1={x0} y1={yTop} x2={x1} y2={yBot} class="mv-anchor" />)}
            {g.ignored.map((x) => <line x1={x.x[0]} y1={yTop} x2={x.x[1]} y2={yBot} class="mv-anchor mv-anchor--ignored"><title>{ignoredWords(x.t, x.f, tc)}</title></line>)}
            {g.points.map((p) => <g><line x1={p.top} y1={yTop} x2={p.bot} y2={yBot} class="mv-point" /><text x={p.bot + 4} y={yBot - 14} class="mv-note">✎ {p.words}</text></g>)}
            {sel && <rect x={(sel.a - a) / g.spp} y={0} width={Math.max(1, (sel.b - sel.a) / g.spp)} height={RULER} class="mv-sel" />}
            {selFile && <rect x={(selFile[0] - g.f0) / g.spp} y={H - RULER} width={Math.max(1, (selFile[1] - selFile[0]) / g.spp)} height={RULER} class="mv-sel" />}
            {drag && (drag.kind === 'sel-top' || drag.kind === 'sel-bot') && <rect x={Math.min(drag.x0, drag.x1)} y={drag.kind === 'sel-top' ? 0 : H - RULER} width={Math.abs(drag.x1 - drag.x0)} height={RULER} class="mv-sel" />}
            {drag?.kind === 'boundary' && <line x1={drag.x1} y1={yTop} x2={drag.x1} y2={yBot} class="mv-drag" />}
            {pending != null && <line x1={(pending - a) / g.spp} y1={0} x2={(pending - a) / g.spp} y2={yTop} class="mv-point" />}
            <line x1={(s.player.pos - a) / g.spp} y1={0} x2={(s.player.pos - a) / g.spp} y2={RULER} class="mv-playhead" />
          </svg>
        </div>
        <span class="df-caption">Same selection as the lanes: drag on either ruler to select; the other follows. A speed change draws slanted bands; a fill is a band with nothing below.</span>
      </div>
      <div class="match-insp">
        {sec ? (
          <>
            <b>Section {sec.number}</b>
            <dl class="match-dl">
              <dt>Base</dt><dd class="df-mono">{tc(sec.base_start)} – {tc(sec.base_end)}</dd>
              <dt>In the file</dt><dd class="df-mono">{tc(sec.file_start)} – {tc(sec.file_end)}</dd>
              <dt>Speed</dt><dd>{sec.speed ? `×${sec.speed.toFixed(4)}` : 'same as the base'}</dd>
            </dl>
            {/* The field's convention: negative = the dub is late; a section's offset is file − base. */}
            <TimeInput label="Offset" name={`Section ${sec.number} offset`} value={-sec.offset} ctx={ctx} offset kind="offset"
              onSet={(o) => send(matchCalls.offset(fit, (sec.base_start + sec.base_end) / 2, -o), `Section ${sec.number} offset set`)} />
            <TimeInput label="Start" name={`Section ${sec.number} start`} value={sec.base_start} ctx={ctx} disabled={sec.number === 1 && sec.base_start <= 0}
              onSet={(t) => send(matchCalls.boundary(fit, sec.base_start, t), 'Boundary moved')} />
            <div class="row g4 wrap">
              <button class="df-btn btn-xs" type="button" onClick={() => void together()}>▶ Together <span class="df-kbd">E</span></button>
              {removedBefore && !removedBefore.repeat && <button class="df-btn btn-xs" type="button" title="Remove the cut: the skipped dub comes back and what follows moves back by its length"
                onClick={() => run('edit_range', { track: fit, action: 'uncut', start: removedBefore.at }, `Kept the removed ${removedBefore.secs.toFixed(2)} s`)}>Keep the removed {removedBefore.secs.toFixed(2)} s</button>}
            </div>
          </>
        ) : <span class="df-caption">Click a band to see its section.</span>}
        <b class="mt8">Your changes to {name}'s sync</b>
        {!(edits?.edits.length) && <span class="df-caption">None yet.</span>}
        <ul class="match-changes">
          {edits?.edits.map((x) => (
            <li class="row g4"><span class="ell" title={x.words}>✎ {x.words}</span>
              {x.point != null && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => send(matchCalls.pointRemove(fit, x.point!), 'Sync point removed')}>remove</button>}
            </li>
          ))}
        </ul>
        <button class="df-btn btn-xs btn-wrap" type="button" disabled={!edits?.edits.length && !edits?.points.length} onClick={() => void reset()}>Reset {name}'s sync to automatic</button>
        <span class="df-caption">Each change re-derives the edit list at once (lanes, subtitles that follow {name}, costs); nothing is rendered until Render.</span>
      </div>
    </div>
  );
}
