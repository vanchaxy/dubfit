// 4 Check: Review and the editor in one screen. The Check toolbar;
// the left column with Moments and Tracks; the
// centre with the selection bar, the whole-episode strip with moment pins,
// the ruler with frame rulers under 2 s and the lanes (the one timeline
// component), and the bottom panel (Text, Subtitles, Match, Cues);
// the right column with the video, one subtitle line and the
// moment / decision inspector.

import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { listen } from '@tauri-apps/api/event';
import { call, CallError, inApp, onApiEvent } from '../bridge';
import { dubName, go, laneName, toast, trackHead } from '../actions';
import { budgetSummary } from '../check/dubname';
import { Anchored } from '../components/anchored';
import { canonical, showKey as K } from '../keys';
import { get as appState, set as setApp, useStore } from '../store';
import type { Lane, Region } from '../editor/model';
import { rows as layoutRows, move as moveGroup, totalHeight, type Row } from '../editor/layout';
import { ariaName, isOpen, kindClass, LOOK, rejectWords, type DState } from '../editor/regions';
import { endOf, spanWords, rulerLabels, tc, tToX, xToT, zoomTo, type View } from '../editor/timemap';
const zoomToT = (v: View, a: number, b: number) => zoomTo(v, a, b, duration());
import {
  abSwitch, addMarker, decide, duration, ed, edit, editFits, load, nudgeAt, onTick, playContext, playSequence, region, seek, select,
  selectRegion, setEd, setListen, setOrder, setSnap, setView, setWidth, snapT2, toggleCollapse, toggleLoop, toggleMS, togglePlay,
  useEd, videoRect, zoom, zoomFit, zoomSel, hearingNow, laneRegions, previewOption, revertPreview, pushMix,
  laneHeights, resetVerticalZoom, setFitLanes, setLaneHeight, setLaneHeights, setLaneLook, setLaneZoom, setRoom, stepLaneZoom,
  moveChapter, saveChapterName, renameChapter, stepVideoFrame, showOf, savedViews, underChoice, setUnder, setBottom, setSizes,
  gridLaneOf, frameNow, setPointer, cutEdit, speedPitch, setShow, fieldSnap,
} from '../editor/state';
import { LEGEND, legendWords, matchImage } from '../editor/matchcolors';
import { frameSecs, laneCtx, snappedEdges, snappedRows, snapWords } from '../editor/grid';
import { cutLengthCheck, cutOrigin, originWords, removeCutWords, wholeFrames } from '../editor/cutwords';
import { frameWords, thumbCaption, type VFrame } from '../chapterframes';
import { anyZoomed, clampHeight, dbLines, stepToZoom, ZOOM_STEPS, zoomToStep, zoomWords } from '../editor/view';
import { playable } from '../editor/hearing';
import { peakLane, peakVersion, shownOption, type PreviewTarget } from '../editor/preview';
import { reviewCard } from '../words';
import { chapterMarks, draggedTime } from '../muxextras';
import type { ReviewItem } from '../model';
import { CueBlocks, LinkTag, SubsDialog, SubsPanel, SubsToolGroup, ViewEye, subsKey } from './subtitles';
import { deleteCues, openCueText, openSubDialog, subsLane } from '../editor/subs';
import { isDeleteKey } from '../editor/cuedelete';
import { f2Place } from '../editor/cuetext';
import { tableLaneIds } from '../check/subtable';
import { custom, hiddenWords, laneMode, layerOf, regionShown } from '../editor/show';
import { linked, outToFile, selOutput, spanLen } from '../editor/linkmap';
import { arrowTarget, centreAt, dragWindow, firstSecond, lastSecond, nudgeEdge, overviewWindow, toEnd, toStart, whole, wheelScroll } from '../editor/nav';
import { SelBar, TimeInput, useUnit } from '../components/timeinput';
import { selOnWords, selStatus } from '../editor/selwords';
import { codecWord, format, type Ctx } from '../timefield';
import { MatchPanel } from './matchpanel';
import { SubsTable } from './substable';
import { TextPanel } from './textpanel';
import type { EdState } from '../editor/state';
import { dialogRatio, measuredBadge, pitchLine, preselect, type PitchAnswer, shownWay, spectralLine, WAYS, wayCaption, type PitchPicture, type Way } from '../editor/speedpitch';
import { frameRulers, scaleWords } from '../editor/frameruler';
import { cuePanelOn, underBox, underVideo } from '../editor/subwords';
import { removedMarks, removedWords } from '../check/scope';
import { momentAt, momentDubs, momentOfRegion, momentTracks, momentWhat } from '../check/moments';
import { AcceptAllDialog, confirmMoment, momentByKey, MomentInspector, moments, pickNth } from './decision';
import { closeMoment, LeftColumn, nextMoment, openMoment } from './checkleft';
import { EDIT_BUTTONS, tabKey, toolState } from '../check/tools';

const HEAD = 232;

const Ico = ({ d }: { d: string }) => (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d={d}></path></svg>
);

// ------------------------------------------------------------ waveform canvas

export function decode(b64: string): Int8Array {
  const bin = atob(b64);
  const out = new Int8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = (bin.charCodeAt(i) << 24) >> 24;
  return out;
}

const waveClass: Record<string, string> = { reference: 'df-wave--ref', source: 'df-wave--dub', result: 'df-wave--result', kept: 'df-wave--dub' };

/** A lane's waveform; `ghost` draws another lane's outline behind it (the
 * base behind a dub's result); `match` draws a dub's spectrogram
 * in match colours with its base. */
function Wave({ lane, view, height, spectro, head, zoom = 1, db = false, ghost, match = false }: { lane: Lane; view: View; height: number; spectro: boolean; head: number; zoom?: number; db?: boolean; ghost?: string; match?: boolean }) {
  const ref = useRef<HTMLCanvasElement>(null);
  // An option preview redraws the Result lane from its edit list.
  const op = useEd().optPreview;
  const pk = peakLane(lane.id, lane.fit, op);
  const pv = peakVersion(lane.id, lane.fit, op);
  const [status, setStatus] = useState('');
  const [clipped, setClipped] = useState(false);
  useEffect(() => {
    if (lane.audio !== 'ready' || !inApp) return;
    let dead = false;
    const t = setTimeout(async () => {
      const c = ref.current;
      if (!c) return;
      const w = Math.max(1, Math.round(view.width));
      const dpr = window.devicePixelRatio || 1;
      c.width = w * dpr;
      c.height = height * dpr;
      const g = c.getContext('2d')!;
      g.setTransform(dpr, 0, 0, dpr, 0, 0);
      const color = getComputedStyle(c).color;
      const a = view.start;
      const b = endOf(view);
      if (spectro && match) {
        const cols = Math.min(Math.ceil(w / 2), 2048);
        const bins = 48;
        const r = await call<any>('editor_spectro_pair', { lane: pk, start: a, end: b, columns: cols, bins }).catch(() => null);
        if (dead || !r?.ready) return setStatus(r?.status === 'failed' ? 'Audio unavailable' : 'Preparing…');
        const bytes = (x: string) => Uint8Array.from(atob(x), (ch) => ch.charCodeAt(0));
        const off = document.createElement('canvas');
        off.width = cols;
        off.height = bins;
        off.getContext('2d')!.putImageData(new ImageData(matchImage(bytes(r.base), bytes(r.dub), cols, bins) as Uint8ClampedArray<ArrayBuffer>, cols, bins), 0, 0);
        g.clearRect(0, 0, w, height);
        g.imageSmoothingEnabled = false;
        g.drawImage(off, 0, 0, w, height);
        setStatus('');
        return;
      }
      if (spectro) {
        const cols = Math.min(Math.ceil(w / 2), 2048);
        const bins = 48;
        const r = await call<any>('editor_spectrogram', { lane: lane.id, start: a, end: b, columns: cols, bins }).catch(() => null);
        if (dead || !r?.ready) return setStatus('Preparing…');
        const d = Uint8Array.from(atob(r.data), (ch) => ch.charCodeAt(0));
        g.clearRect(0, 0, w, height);
        g.fillStyle = color;
        const cw = w / cols;
        const bh = height / bins;
        for (let k = 0; k < cols; k++)
          for (let j = 0; j < bins; j++) {
            const v = d[k * bins + j] / 255;
            if (v < 0.25) continue;
            g.globalAlpha = Math.min(1, (v - 0.25) * 1.4);
            g.fillRect(k * cw, height - (j + 1) * bh, cw + 0.5, bh + 0.5);
          }
        g.globalAlpha = 1;
        setStatus('');
        return;
      }
      // Vertical zoom and the dB view are applied by the core before the
      // 8-bit quantisation, so a zoomed quiet bed keeps its detail.
      const r = await call<any>('editor_peaks', { lanes: ghost ? [pk, ghost] : [pk], start: a, end: b, columns: w, gain: zoom, scale: db ? 'db' : 'lin' }).catch(() => null);
      const l = r?.lanes?.[pk];
      if (dead || !l?.ready) return setStatus(l?.status === 'failed' ? 'Audio unavailable' : 'Preparing…');
      setClipped(!db && zoom > 1 && !!l.clipped);
      const p = decode(l.data);
      g.clearRect(0, 0, w, height);
      const mid = height / 2;
      const k = (height / 2 - 2) / 127;
      const gl = ghost ? r?.lanes?.[ghost] : null;
      // With the base's outline on, the dub is drawn see-through and the
      // outline on top, so a louder dub can't hide it.
      g.globalAlpha = gl?.ready ? 0.6 : 1;
      g.lineWidth = 1;
      g.fillStyle = color;
      g.strokeStyle = color;
      const perSample = view.spp * (lane.rate || 48000) < 0.5;
      if (perSample) {
        g.beginPath();
        for (let x = 0; x < w; x++) {
          const y = mid - p[x * 2 + 1] * k;
          if (x === 0) g.moveTo(x, y);
          else g.lineTo(x, y);
        }
        g.stroke();
      } else {
        for (let x = 0; x < w; x++) {
          const lo = p[x * 2];
          const hi = p[x * 2 + 1];
          g.fillRect(x, mid - hi * k, 1, Math.max(1, (hi - lo) * k));
        }
      }
      g.globalAlpha = 1;
      if (gl?.ready) {
        // The base's outline: its envelope as a line, on top of the dub.
        const q = decode(gl.data);
        g.strokeStyle = getComputedStyle(c).getPropertyValue('--wave-ref').trim() || color;
        g.globalAlpha = 1;
        g.lineWidth = 1.5;
        for (const side of [1, 0]) {
          g.beginPath();
          for (let x = 0; x < w; x++) {
            const y = mid - q[x * 2 + side] * k;
            if (x === 0) g.moveTo(x, y);
            else g.lineTo(x, y);
          }
          g.stroke();
        }
        g.globalAlpha = 1;
      }
      setStatus('');
    }, 40);
    return () => {
      dead = true;
      clearTimeout(t);
    };
  }, [lane.id, pk, pv, lane.audio, view.start, view.spp, view.width, height, spectro, head, zoom, db, ghost, match]);
  return (
    <>
      <canvas ref={ref} class={`wave-canvas ${waveClass[lane.kind] ?? 'df-wave--dub'}`} style={{ height: `${height}px` }} role="img"
        aria-label={`${spectro ? 'Spectrogram' : 'Waveform'} of ${lane.name}${lane.sub ? ' — ' + lane.sub : ''}, ${tc(view.start, false)} to ${tc(endOf(view), false)}`}></canvas>
      {(status || lane.audio === 'preparing') && <span class="lane-status df-caption">{lane.audio === 'failed' ? 'Audio unavailable' : status || 'Preparing waveform…'}</span>}
      {clipped && !spectro && height > 40 && <><span class="clipline" aria-hidden="true"></span><span class="region-tag cliptag">peaks beyond the lane at {zoomWords(zoom)} — view only, audio unchanged</span></>}
    </>
  );
}

/** One way of the Speed / tempo dialog's picture in match
 * colours: the dub rendered that way laid on the base. */
function MatchPicture({ pic, way }: { pic: PitchPicture; way: Way }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const c = ref.current;
    if (!c) return;
    const bytes = (x: string) => Uint8Array.from(atob(x), (ch) => ch.charCodeAt(0));
    const off = document.createElement('canvas');
    off.width = pic.columns;
    off.height = pic.bins;
    off.getContext('2d')!.putImageData(new ImageData(matchImage(bytes(pic.base), bytes(pic[way]), pic.columns, pic.bins) as Uint8ClampedArray<ArrayBuffer>, pic.columns, pic.bins), 0, 0);
    const g = c.getContext('2d')!;
    g.clearRect(0, 0, c.width, c.height);
    g.imageSmoothingEnabled = false;
    g.drawImage(off, 0, 0, c.width, c.height);
  }, [pic, way]);
  return <canvas ref={ref} class="speed-match__pic" width={480} height={144} role="img" aria-label={`Match colours, ${tc(pic.start, false)} to ${tc(pic.end, false)}: ${way === 'as_is' ? 'as is' : way === 'speed' ? 'speed change' : 'tempo change'} on the base`}></canvas>;
}

/** Match colours on this lane: a dub's Result or Source lane in
 * the spectrogram view with the layer on. */
function matchOn(lane: Lane, spec: boolean, layer: boolean | undefined, thin = false): boolean {
  return !!layer && spec && !thin && !!lane.fit && (lane.kind === 'result' || lane.kind === 'source');
}

/** The lane head's legend and switch for match colours. */
function MatchHead({ lane }: { lane: Lane }) {
  const s = useEd();
  if (!s.spectro.has(lane.id) || !lane.fit || (lane.kind !== 'result' && lane.kind !== 'source')) return null;
  const show = showOf(s);
  const on = !!show.layers.match;
  return (
    <div class="lane-head-row match-head">
      <button type="button" class={on ? 'tbtn tbtn--xs on' : 'tbtn tbtn--xs'} aria-pressed={on} title="Match colours: the base and this dub in one spectrogram — mostly grey = in sync; orange and blue side by side = an offset; harmonics splitting apart = a wrong speed (also in Tracks → Drawn on the lanes)"
        onClick={(e) => { e.stopPropagation(); setShow(custom(show, { layers: { ...show.layers, match: !on } })); }}>Match</button>
      {on && LEGEND.map((l) => <span class="match-key small"><span class={`match-swatch match-swatch--${l.kind}`} aria-hidden="true"></span>{l.words}</span>)}
    </div>
  );
}

/** The base lane a fit is synced to (its reference), else the first base lane. */
function baseLaneOf(fit?: string): string | undefined {
  const ref = appState().summary?.tracks.find((t) => t.track === fit)?.reference_track;
  const lanes = ed().tl?.lanes ?? [];
  return ref && lanes.some((l) => l.id === `ref:${ref}`) ? `ref:${ref}` : lanes.find((l) => l.kind === 'reference')?.id;
}

/** The selection as output time (a Source-lane selection mapped through its fit). */
function selOutRange(s: EdState): [number, number] {
  const l = s.tl?.lanes.find((x) => x.id === s.sel?.lane);
  const o = selOutput(l, s.sel!.a, s.sel!.b, s.tl?.maps ?? {});
  return o.length ? [o[0].a, o[o.length - 1].b] : [s.sel!.a, s.sel!.b];
}

/** ↑ / ↓ in the lane heads: the selection moves to the previous
 * or next dub's result, same time and range; that dub is the one heard. */
function laneHeadKey(e: KeyboardEvent, lane: Lane) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  e.preventDefault();
  e.stopPropagation();
  const s = ed();
  const show = showOf(s);
  const results = (s.tl?.lanes ?? []).filter((l) => l.kind === 'result' && laneMode(l, show) !== 'off');
  const order = layoutRows(results, s.layout, 1, {}).filter((r) => r.kind === 'lane').map((r) => r.lane!);
  const cur = order.findIndex((l) => l.fit === lane.fit);
  const next = order[(cur + (e.key === 'ArrowUp' ? -1 : 1) + order.length) % order.length];
  if (!next) return;
  if (s.sel) select({ ...s.sel, lane: next.id });
  setApp({ selected: next.fit ?? null });
  pushMix();
  requestAnimationFrame(() => (document.querySelector(`[data-lane-head="${next.id}"]`) as HTMLElement | null)?.focus());
}

// ------------------------------------------------------------ regions

function px(view: View, a: number, b: number) {
  const x0 = tToX(view, a);
  const x1 = tToX(view, b);
  const l = Math.max(-4, x0);
  const r = Math.min(view.width + 4, x1);
  return { left: l, width: Math.max(2, r - l), x0 };
}

/** A region clicked on the lanes is the decision the keys act on:
 * its moment becomes the current one (the view stays), or the
 * moment opened before closes so Enter, Backspace and 1–9 never act on it. */
export function focusDecision(r: { id: string; fit?: string; key?: string }) {
  const m = momentOfRegion(moments(), r);
  if (m) setEd({ moment: m.key, mSel: m.key, momentTracks: momentTracks(m), unticked: [] });
  else if (ed().moment || ed().mSel) setEd({ moment: null, mSel: null, momentTracks: [], unticked: [] });
}

function RegionEl({ r, view, selected }: { r: Region; view: View; selected: boolean }) {
  const p = px(view, r.start, r.end);
  const st = r.state as DState | undefined;
  const look = st ? LOOK[st] : null;
  const name = ariaName(r.kind, st, tc(r.start), tc(r.end), r.label);
  const onDown = (e: MouseEvent) => {
    e.stopPropagation();
    selectRegion(r);
    focusDecision(r);
  };
  if (r.kind === 'boundary') {
    return <span class="boundary" style={{ left: `${p.x0}px` }} title={`Boundary at ${tc(r.start)} — drag to move (snaps to audio frames)`} onMouseDown={(e) => startEdgeDrag(e, r.start, r.fit)}></span>;
  }
  if (r.kind === 'join') return <span class="joinmark" style={{ left: `${p.x0}px` }} title={r.label}></span>;
  if (r.kind === 'matched') {
    return <span class="matched-tag" style={{ left: `${Math.max(2, p.left + 2)}px` }}><span class="region-tag">{r.label}{r.state === 'confirmed' ? ' ✓' : ''}</span></span>;
  }
  if (r.kind === 'qc') {
    const prob = r.detail?.problem;
    return <span class={prob ? 'qcmark' : 'qcmark qcmark--ok'} style={{ left: `${Math.max(2, p.x0)}px` }} title={r.label} onMouseDown={onDown}>{prob ? '! ' : '✓ '}{r.label}</span>;
  }
  if (r.kind === 'reencoded' && r.lane.startsWith('enc:')) {
    return <><span class="df-region df-region--reencode" style={{ left: `${p.left}px`, width: `${p.width}px`, top: '10px' }} title={r.label}></span>
      {p.width > 0 && <span class="cost enc-label" style={{ left: `${p.left + p.width + 6}px` }}>{r.label}</span>}</>;
  }
  if (r.kind === 'subs_low') {
    return <span class="df-region df-region--needs subs-low" style={{ left: `${p.left}px`, width: `${p.width}px` }} title={r.detail?.found}><span class="df-region__label">{r.label}</span></span>;
  }
  const cls = ['df-region', kindClass(r.kind), look?.cls ?? '', selected ? 'df-region--selected' : '', (r as { preview?: boolean }).preview ? 'df-region--preview' : ''].join(' ');
  const wide = p.width > 60;
  return (
    <div class={cls} style={{ left: `${p.left}px`, width: `${p.width}px` }} role="button" tabIndex={0} aria-label={name} aria-pressed={selected}
      title={name} onMouseDown={onDown}>
      {r.editable && <span class="df-region__handle df-region__handle--l" onMouseDown={(e) => startEdgeDrag(e, r.start, r.fit)}></span>}
      {r.badge && <span class="df-badge" style={{ marginRight: '4px' }}>{r.badge}</span>}
      {wide && <span class="df-region__label">{look?.glyph && st !== 'needs' ? `${look.glyph} ` : ''}{r.label}</span>}
      {wide && look && (st === 'suggested' || st === 'needs') && <span class={st === 'needs' ? 'df-region__state state-needs' : 'df-region__state state-sug'}>{st === 'needs' ? '? decide' : 'suggested'}</span>}
      {r.editable && <span class="df-region__handle df-region__handle--r" onMouseDown={(e) => startEdgeDrag(e, r.end, r.fit)}></span>}
    </div>
  );
}

/** Drags a boundary / region edge; on release nudges it by the snapped delta. */
function startEdgeDrag(e: MouseEvent, at: number, fit?: string) {
  e.stopPropagation();
  e.preventDefault();
  const x0 = e.clientX;
  const v = ed().view;
  const ghost = document.createElement('div');
  ghost.className = 'drag-edge';
  document.querySelector('.lanes-body')?.appendChild(ghost);
  // The grid of the dub whose edge it is.
  const place = (x: number) => {
    const t = snapT2(at + (x - x0) * v.spp, fit ? `res:${fit}` : undefined);
    ghost.style.left = `${HEAD + tToX(v, t)}px`;
    return t;
  };
  place(x0);
  const mv = (m: MouseEvent) => place(m.clientX);
  const up = (m: MouseEvent) => {
    window.removeEventListener('mousemove', mv);
    window.removeEventListener('mouseup', up);
    ghost.remove();
    const t = place(m.clientX);
    if (Math.abs(t - at) > 1e-6) nudgeAt(at, t - at, fit);
  };
  window.addEventListener('mousemove', mv);
  window.addEventListener('mouseup', up);
}

// ------------------------------------------------------------ lanes

const isPreviewLane = (l: Lane | undefined, s: { optPreview: { track: string } | null }) => !!l && !!s.optPreview && l.kind === 'result' && l.fit === s.optPreview.track;

function LaneBody({ lane, row, regs }: { lane: Lane; row: Row; regs: Region[] }) {
  const s = useEd();
  const v = s.view;
  const body = useRef<HTMLDivElement>(null);
  const onDown = (e: MouseEvent) => {
    if (e.button !== 0) return;
    const rect = body.current!.getBoundingClientRect();
    const t0 = xToT(v, e.clientX - rect.left);
    const startSel = e.shiftKey && s.sel ? s.sel : null;
    let moved = false;
    const mv = (m: MouseEvent) => {
      // Snaps to this lane's own audio frames.
      const t = snapT2(xToT(v, m.clientX - rect.left), lane.id);
      if (Math.abs(m.clientX - e.clientX) > 3) moved = true;
      if (!moved) return;
      const a = startSel ? Math.min(startSel.a, t) : Math.min(snapT2(t0, lane.id), t);
      const b = startSel ? Math.max(startSel.b, t) : Math.max(snapT2(t0, lane.id), t);
      setEd({ sel: { a, b, lane: lane.id }, region: null });
    };
    const up = () => {
      window.removeEventListener('mousemove', mv);
      window.removeEventListener('mouseup', up);
      if (!moved) {
        select(null);
        seek(Math.max(0, t0));
      } else select(ed().sel);
    };
    window.addEventListener('mousemove', mv);
    window.addEventListener('mouseup', up);
  };
  const visible = regs.filter((r) => r.end >= v.start - 0.001 && r.start <= endOf(v) + 0.001);
  const wave = ['reference', 'source', 'result', 'kept'].includes(lane.kind);
  const lv = s.lanes[lane.id] ?? {};
  const spec = s.spectro.has(lane.id);
  const thin = row.collapsed;
  const resHatch = lane.kind === 'result' ? (s.tl?.regions ?? []).filter((r) => r.kind === 'reencoded' && r.fit === lane.fit && r.end >= v.start && r.start <= endOf(v)) : [];
  const show = showOf(s);
  const ghost = show.layers.ghost && lane.kind === 'result' && !thin && !spec ? baseLaneOf(lane.fit) : undefined;
  const match = matchOn(lane, spec, show.layers.match, thin);
  const removed = show.layers.removed && lane.kind === 'result' && lane.fit ? removedMarks(s.tl?.maps?.[lane.fit]).filter((x) => x.at >= v.start && x.at <= endOf(v)) : [];
  const fileTime = lane.kind === 'source' && lane.fit && s.sel && !thin ? outToFile(s.tl?.maps?.[lane.fit] ?? [], ...selOutRange(s)) : [];
  // The selection marked where the same content is.
  const link = s.sel && s.sel.lane !== lane.id && s.tl ? (linked(s.tl.lanes, s.sel.lane, s.sel.a, s.sel.b, s.tl.maps ?? {})[lane.id] ?? []) : [];
  // Match anchors: Source-lane time on a source, output time on the result.
  const anch = show.layers.anchors && lane.fit && (lane.kind === 'source' || lane.kind === 'result')
    ? (s.tl?.anchors?.[lane.fit] ?? []).map((x) => (lane.kind === 'source' ? x[0] : x[1])).filter((t) => t >= v.start && t <= endOf(v)) : [];
  return (
    <div class="df-lane__body" ref={body} onMouseDown={onDown} onMouseEnter={() => setPointer(lane.id)} onMouseLeave={() => setPointer(null)}>
      {wave && !thin && lv.db && !spec && dbLines(row.h - 12).map((g) => <><span class="dbline" style={{ top: `${g.y}px` }}></span>{g.label && <span class="dblabel" style={{ top: `${g.y}px` }}>{g.label}</span>}</>)}
      {wave && <Wave lane={lane} view={v} height={thin ? 18 : row.h - 12} spectro={spec} head={s.tl?.head ?? 0} zoom={thin ? 1 : lv.zoom ?? 1} db={!thin && !!lv.db} ghost={ghost} match={match} />}
      {removed.map((x) => (
        <button type="button" class="removed-mark" style={{ left: `${tToX(v, x.at)}px` }} title={`Removed: ${Math.round(x.secs * 1000)} ms (file ${tc(x.file.a)} – ${tc(x.file.b)}) — click to hear it`}
          onMouseDown={(e) => e.stopPropagation()} onClick={(e) => { e.stopPropagation(); playSequence([`src:${lane.fit}`], x.src.a, x.src.b); }}>{thin ? '▾' : removedWords(x)}</button>
      ))}
      {fileTime.length > 0 && <span class="df-caption lane-note lane-note--src">{laneName(lane)} · source file time {tc(fileTime[0].a)} – {tc(fileTime[fileTime.length - 1].b)}</span>}
      {resHatch.map((r) => { const p = px(v, r.start, r.end); return <span class="reenc-hatch" style={{ left: `${p.left}px`, width: `${p.width}px` }}></span>; })}
      {!thin && lane.kind === 'subtitles' && <CueBlocks lane={lane} />}
      {!thin && lane.kind === 'subtitles' && lane.caption && <span class="df-caption lane-note">{lane.caption}</span>}
      {!thin && s.optPreview && lane.kind === 'result' && lane.fit === s.optPreview.track && <span class="region-tag preview-tag">Preview — not applied · Enter confirms · Esc reverts</span>}
      {!thin && visible.map((r) => <RegionEl r={r} view={v} selected={s.region === r.id} />)}
      {thin && visible.filter((r) => r.kind === 'reencoded').map((r) => <RegionEl r={r} view={v} selected={false} />)}
      {thin && lane.kind === 'result' && visible.filter((r) => r.kind !== 'reencoded' && r.kind !== 'boundary' && r.kind !== 'join').map((r) => {
        const p = px(v, r.start, r.end);
        const k = (r.state === 'needs' || r.state === 'suggested') ? 'open' : layerOf(r) ?? 'edits';
        return <span class={`thinmark thinmark--${k}`} style={{ left: `${p.left}px`, width: `${p.width}px` }} title={r.label}></span>;
      })}
      {anch.map((t) => <span class="anchor-tick" style={{ left: `${tToX(v, t)}px` }}></span>)}
      {link.map((sp) => { const p = px(v, sp.a, sp.b); return <span class="selrange selrange--linked" style={{ left: `${p.left}px`, width: `${p.width}px` }}></span>; })}
      {s.sel && s.sel.lane === lane.id && (() => { const p = px(v, s.sel.a, s.sel.b); return <span class="selrange" style={{ left: `${p.left}px`, width: `${p.width}px` }}></span>; })()}
    </div>
  );
}

/** Mute / Solo of one lane: the state is always shown — the
 * result soloed by default shows its S pressed — and a lane whose audio is
 * not ready says so. */
function MuteSolo({ lane, label }: { lane: Lane; label: string }) {
  const s = useEd();
  if (!['reference', 'source', 'result', 'kept'].includes(lane.kind)) return null;
  const ready = playable([lane]).length > 0;
  const h = hearingNow(s);
  const solo = s.solo.has(lane.id) || h.implicitSolo === lane.id;
  const muted = s.mute.has(lane.id);
  const heard = h.heard.includes(lane.id);
  const wait = lane.audio === 'failed' ? "This lane's audio couldn't be decoded" : 'Audio is being prepared';
  return (
    <span class="row g2 ms-pair">
      <span class={heard ? 'ms-heard on' : 'ms-heard'} title={heard ? 'You hear this lane' : 'Not heard now'} aria-hidden="true">{heard ? '♪' : ''}</span>
      <button class={muted ? 'df-ms ms-on' : 'df-ms'} type="button" disabled={!ready} aria-pressed={muted} aria-label={`Mute ${label}`}
        title={ready ? (muted ? 'Muted — click to hear this lane again' : 'Mute this lane') : wait} onClick={(e) => { e.stopPropagation(); toggleMS(lane.id, 'mute'); }}>M</button>
      <button class={solo ? `df-ms ms-on${h.implicitSolo === lane.id ? ' ms-default' : ''}` : 'df-ms'} type="button" disabled={!ready} aria-pressed={solo} aria-label={`Solo ${label}`}
        title={!ready ? wait : h.implicitSolo === lane.id ? 'Solo (default): only this lane plays — click to hear every lane' : solo ? 'Solo on — click to stop the solo · Ctrl+click: remove only this lane' : 'Solo: hear only this lane · Ctrl+click: add it to the lanes soloed'}
        onClick={(e) => { e.stopPropagation(); toggleMS(lane.id, 'solo', e.ctrlKey || e.metaKey); }}>S</button>
    </span>
  );
}

function LaneHead({ lane, row, alone }: { lane: Lane; row: Row; alone?: boolean }) {
  useEd();
  const roleCls = lane.kind === 'reference' ? 'role-tag role-tag--ref' : lane.role === 'FIT' ? 'role-tag role-tag--fit' : lane.role === 'KEEP' ? 'role-tag role-tag--keep' : 'role-tag';
  // A thin lane is a folded one: the twisty folds and unfolds it.
  const toggle = () => toggleCollapse(lane.id, lane.collapsed);
  const sub = !alone && lane.group !== lane.id && lane.kind !== 'reference' && lane.kind !== 'kept' && lane.kind !== 'subtitles';
  if (row.collapsed) {
    return (
      <div class="df-lane__head lane-head--thin" tabIndex={0} data-lane-head={lane.id} onKeyDown={(e) => laneHeadKey(e, lane)} onFocus={() => setPointer(lane.id)} title="↑ / ↓: the previous / next dub, same time and selection">
        <button class="twisty" type="button" aria-expanded="false" aria-label={`Show ${lane.sub ?? lane.name}`} onClick={toggle}>▸</button>
        {sub ? <span class="sublabel ell">{lane.sub}</span> : <span class="df-lane__name ell small" title={lane.name}>{laneName(lane)}</span>}
        {!sub && lane.role && <span class={roleCls}>{lane.role}</span>}
        <span class="sp"></span>
        <ViewEye lane={lane} />
        <MuteSolo lane={lane} label={`${lane.name}${sub ? ' ' + lane.sub : ''}`} />
      </div>
    );
  }
  const onWheel = (e: WheelEvent) => {
    if (!(e.ctrlKey || e.metaKey) || !['reference', 'source', 'result', 'kept'].includes(lane.kind)) return;
    e.preventDefault();
    e.stopPropagation();
    stepLaneZoom(lane.id, e.deltaY < 0 ? 1 : -1);
  };
  return (
    <div class="df-lane__head" onWheel={onWheel} tabIndex={0} data-lane-head={lane.id} onKeyDown={(e) => laneHeadKey(e, lane)} onFocus={() => setPointer(lane.id)}>
      {sub ? <div class="lane-head-row"><button class="twisty" type="button" aria-expanded="true" aria-label={`Collapse ${lane.sub}`} onClick={toggle}>▾</button><span class="sublabel ell">{lane.sub}</span></div> : (
        <div class="lane-head-row"><button class="twisty" type="button" aria-expanded="true" aria-label={`Collapse ${lane.name}`} onClick={toggle}>▾</button><span class="df-lane__name ell" title={lane.name}>{laneName(lane)}</span></div>
      )}
      <div class="lane-head-row">
        {!sub && lane.role && <span class={roleCls}>{lane.role}</span>}
        {sub && lane.kind === 'source' && <span class="df-caption">placed by its first offset</span>}
        <LinkTag lane={lane} />
        <span class="sp"></span>
        <ViewEye lane={lane} />
        <MuteSolo lane={lane} label={`${lane.name}${sub ? ' ' + lane.sub : ''}`} />
      </div>
      {['reference', 'source', 'result', 'kept'].includes(lane.kind) && <LaneLook lane={lane} />}
      <MatchHead lane={lane} />
    </div>
  );
}

/** A lane's vertical zoom ×1…×32 and Lin / dB / spectrogram:
 * the factor (highlighted when not ×1) and a slider;
 * double-click either to reset; Ctrl+wheel over the header steps it. */
function LaneLook({ lane }: { lane: Lane }) {
  const s = useEd();
  const lv = s.lanes[lane.id] ?? {};
  const z = lv.zoom ?? 1;
  const spec = s.spectro.has(lane.id);
  const look = spec ? 'spec' : lv.db ? 'db' : 'lin';
  const off = spec || !!lv.db;
  const tip = off ? 'Vertical zoom applies to the linear waveform' : 'Vertical zoom ×1–×32 · Ctrl+wheel over the lane header · double-click resets to ×1. A view setting: the audio never changes';
  return (
    <div class="vz" title={tip}>
      <span class={z !== 1 && !off ? 'vz__factor vz__factor--on df-mono' : 'vz__factor df-mono'} onDblClick={() => setLaneZoom(lane.id, 1)}>{zoomWords(z)}</span>
      <input class="vz__range" type="range" min={0} max={ZOOM_STEPS} step={1} value={zoomToStep(z)} disabled={off}
        aria-label={`Vertical zoom of ${lane.name}${lane.sub ? ' ' + lane.sub : ''}`} aria-valuetext={zoomWords(z)}
        onInput={(e) => setLaneZoom(lane.id, stepToZoom(Number((e.target as HTMLInputElement).value)))} onDblClick={() => setLaneZoom(lane.id, 1)}
        onMouseDown={(e) => e.stopPropagation()} />
      <span class="seg seg--xs" role="radiogroup" aria-label="Lane view">
        <button type="button" class={look === 'lin' ? 'on' : ''} aria-pressed={look === 'lin'} title="Waveform, linear amplitude" onClick={() => setLaneLook(lane.id, 'lin')}>Lin</button>
        <button type="button" class={look === 'db' ? 'on' : ''} aria-pressed={look === 'db'} title="Waveform in dB (−60…0 dBFS): for fill levels and join loudness" onClick={() => setLaneLook(lane.id, 'db')}>dB</button>
        <button type="button" class={look === 'spec' ? 'on' : ''} aria-pressed={look === 'spec'} title="Spectrogram" onClick={() => setLaneLook(lane.id, 'spec')}>Spec</button>
      </span>
    </div>
  );
}

function GroupHead({ row, lanes }: { row: Row; lanes: Lane[] }) {
  const s = useEd();
  const l = lanes.find((x) => x.group === row.group)!;
  const all = s.tl?.lanes ?? [];
  return (
    <div class="lanegroup__head row">
      <button class="twisty" type="button" aria-expanded={!row.collapsed} aria-label={`${row.collapsed ? 'Show' : 'Collapse'} ${l.name}`} onClick={() => toggleCollapse(row.group, false)}>{row.collapsed ? '▸' : '▾'}</button>
      <span class="h-heading nowrap" title={l.name}>{trackHead(l.name)}</span>
      <span class="role-tag role-tag--fit">{l.role}</span>
      <span class="df-caption ell">{l.caption}</span>
      <span class="sp"></span>
      <button class="tbtn tbtn--xs" type="button" title="Move this track up" aria-label={`Move ${l.name} up`} onClick={() => setOrder(moveGroup(all, s.layout.order, row.group, -1))}>↑</button>
      <button class="tbtn tbtn--xs" type="button" title="Move this track down" aria-label={`Move ${l.name} down`} onClick={() => setOrder(moveGroup(all, s.layout.order, row.group, 1))}>↓</button>
    </div>
  );
}

// ------------------------------------------------------------ strips

/** The whole episode: a click centres the view there, dragging
 * the window scrolls; Start / End / Whole and the first / last second. */
function Overview() {
  const s = useEd();
  const d = duration();
  const v = s.view;
  const pc = (t: number) => `${(t / d) * 100}%`;
  const regs = (s.tl?.regions ?? []).filter((r) => ['cut', 'fill', 'mute', 'speed', 'review', 'sync'].includes(r.kind) && r.state !== 'rejected');
  const onDown = (e: PointerEvent) => {
    if (e.button !== 0) return;
    const el = e.currentTarget as HTMLElement;
    const r = el.getBoundingClientRect();
    const x = e.clientX - r.left;
    const w = overviewWindow(v, d, r.width);
    const onWin = x >= w.left - 4 && x <= w.left + w.width + 4;
    const v0 = onWin ? v : centreAt(v, d, r.width, x);
    if (!onWin) setView(v0);
    el.setPointerCapture(e.pointerId);
    const x0 = e.clientX;
    const mv = (m: PointerEvent) => setView(dragWindow(v0, d, r.width, m.clientX - x0));
    const up = () => { el.removeEventListener('pointermove', mv); el.removeEventListener('pointerup', up); };
    el.addEventListener('pointermove', mv);
    el.addEventListener('pointerup', up);
  };
  const go2 = (nv: View, t?: number) => { setView(nv); if (t !== undefined) seek(t); };
  return (
    <div class="df-ruler overview" style={{ height: '28px' }}>
      <div class="row ruler-head g4">
        <button class="tbtn tbtn--xs" type="button" title="The start of the episode (Home)" onClick={() => go2(toStart(v, d), 0)}>⇤ Start</button>
        <button class="tbtn tbtn--xs" type="button" title="The end of the episode (End)" onClick={() => go2(toEnd(v, d), Math.max(0, d - v.width * v.spp))}>End ⇥</button>
        <button class="tbtn tbtn--xs" type="button" title="The whole episode (0)" onClick={() => go2(whole(v, d))}>Whole</button>
        <button class="tbtn tbtn--xs" type="button" title="Zoom to the first second" onClick={() => go2(firstSecond(v, d), 0)}>1st s</button>
        <button class="tbtn tbtn--xs" type="button" title="Zoom to the last second" onClick={() => go2(lastSecond(v, d), Math.max(0, d - 1))}>Last s</button>
      </div>
      <div class="overview__body" onPointerDown={onDown} title="Click to jump there · drag the window to scroll">
        {regs.map((r) => (
          <span class={`ov ov--${r.kind}`} style={{ left: pc(r.start), width: `max(2px, ${pc(r.end - r.start)})` }}></span>
        ))}
        <span class="ov-window" style={{ left: pc(v.start), width: `max(3px, ${pc(v.width * v.spp)})` }}></span>
        {(s.tl?.regions ?? []).filter((r) => r.badge).map((r) => (
          <span class={r.state === 'needs' ? 'df-badge ov-badge ov-badge--needs' : 'df-badge ov-badge'} style={{ left: pc(r.start) }}>{r.badge}</span>
        ))}
        {(s.tl?.markers ?? []).map((m) => <span class="ov-marker" style={{ left: pc(m.at_secs) }} title={m.note}></span>)}
        {moments().filter((m) => !m.whole).map((m) => (
          <button type="button" class={`ov-pin ov-pin--${m.state}${s.moment === m.key ? ' ov-pin--on' : ''}`} style={{ left: pc(m.start) }}
            title={`${m.n} · ${momentWhat(m)} · ${momentAt(m)} — click to open it`} aria-label={`Moment ${m.n}`}
            onPointerDown={(e) => e.stopPropagation()} onClick={(e) => { e.stopPropagation(); openMoment(m); }}></button>
        ))}
        <span class="ov-playhead" style={{ left: pc(s.player.pos) }}></span>
      </div>
    </div>
  );
}

function Ruler() {
  const s = useEd();
  const v = s.view;
  // A chapter mark being dragged: one set call on release.
  const [drag, setDrag] = useState<{ n: number; x0: number; t0: number; t: number } | null>(null);
  // The grid track's audio frames.
  const gl = gridLaneOf(s);
  const fr = frameNow(s);
  // Under 2 s on screen: the dub's audio frames (grey) and the base's video frames (blue).
  const frames = frameRulers(v, fr, s.tl?.video?.fps, s.tl?.video?.delay_secs ?? 0);
  return (
    <div class={frames ? 'df-ruler df-ruler--frames' : 'df-ruler'}>
      <div class="row ruler-head"><span class="section-label">Time</span><span class="sp"></span>
        <span class="df-mono df-muted ruler-scale">{frames ? scaleWords(v, gl?.rate || 48000) : `${spanWords(v)} of ${tc(duration(), false)}`}</span></div>
      <div class="df-ruler__ticks" onMouseDown={(e) => { const r = (e.currentTarget as HTMLElement).getBoundingClientRect(); seek(Math.max(0, xToT(v, e.clientX - r.left))); }}>
        {frames?.audio.map((t) => <i class="gridtick gridtick--audio" style={{ left: `${t.x}px` }} title={`Audio frame ${t.n} · ${tc(t.t)}`}></i>)}
        {frames?.video.map((t) => <i class="gridtick gridtick--video" style={{ left: `${t.x}px` }} title={`Video frame ${t.n} · ${tc(t.t)}`}></i>)}
        {frames && frames.video.length < 40 && frames.video.map((t) => <b class="vframe-n" style={{ left: `${t.x}px` }}>v{t.n}</b>)}
        {rulerLabels(v).map((k) => <span style={{ left: `${k.x}px` }}>{k.text}</span>)}
        {(s.tl?.markers ?? []).map((m) => <span class="marker" style={{ left: `${tToX(v, m.at_secs)}px` }} title={`Marker: ${m.note}`}>◆ {m.note}</span>)}
        {chapterMarks(s.tl?.chapters ?? [], v.start, endOf(v)).map((m) => {
          const t = drag?.n === m.n ? drag.t : m.t;
          const cls = `chapter${s.chapter === m.n ? ' chapter--sel' : ''}${drag?.n === m.n ? ' chapter--drag' : ''}`;
          return (
            <span class={cls} style={{ left: `${tToX(v, t)}px` }} title={`${m.title} — drag to move (snaps to the first frame of a scene, else an I-frame), F2 renames; selected, it shows its frames under the video`}
              onMouseDown={(e) => e.stopPropagation()}
              onPointerDown={(e) => {
                e.stopPropagation(); e.preventDefault();
                (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
                setEd({ chapter: m.n });
                setDrag({ n: m.n, x0: e.clientX, t0: m.t, t: m.t });
              }}
              onPointerMove={(e) => { if (drag?.n === m.n) setDrag({ ...drag, t: draggedTime(drag.t0, e.clientX - drag.x0, v.spp, s.tl?.duration_secs) }); }}
              onPointerUp={(e) => {
                if (drag?.n !== m.n) return;
                const d = drag;
                setDrag(null);
                if (Math.abs(e.clientX - d.x0) >= 3) moveChapter(d.n, d.t);
                else seek(d.t0);
              }}
              onPointerCancel={() => setDrag(null)}>{drag?.n === m.n ? `${m.n} ${tc(t)}` : m.label}</span>
          );
        })}
        {s.chapterName && (() => {
          const c = s.chapterName;
          const at = s.tl?.chapters?.[c.n - 1]?.start ?? v.start;
          const x = at >= v.start && at <= endOf(v) ? tToX(v, at) : 44;
          return <input class="cell-input chapter-name" style={{ left: `${x}px` }} value={c.name} aria-label={`Chapter ${c.n} name`} ref={(el) => el?.focus()}
            onMouseDown={(e) => e.stopPropagation()}
            onInput={(e) => setEd({ chapterName: { n: c.n, name: (e.target as HTMLInputElement).value } })}
            onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); saveChapterName(c.n, c.name); } if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); setEd({ chapterName: null }); } }}
            onBlur={() => setEd({ chapterName: null })} />;
        })()}
        {s.player.pos >= v.start && s.player.pos <= endOf(v) && <span class="playhead-label" style={{ left: `${Math.max(44, tToX(v, s.player.pos))}px`, border: 0 }}>{tc(s.player.pos)}</span>}
      </div>
    </div>
  );
}

const cap = (x: string) => x.charAt(0).toUpperCase() + x.slice(1);

function StateChip({ st }: { st: string }) {
  const l = LOOK[st as DState];
  if (!l) return null;
  const cls = st === 'suggested' ? 'df-chip chip-sug' : st === 'needs' ? 'df-chip chip-needs' : st === 'confirmed' ? 'df-chip df-chip--ok' : 'df-chip';
  return <span class={cls}>{l.glyph ? `${l.glyph} ` : ''}{l.word}</span>;
}

// ------------------------------------------------------------ toolbar

/** The Check toolbar: Play, Check, Edit
 * with each tool's key and its cost on the selection (`edit_preview`),
 * View; the subtitle tools. Edit tools act on the dubs ticked in
 * "Do it in" and are off without a selection, except Marker. */
function runTool(id: string) {
  if (id === 'speed') return openSpeed();
  if (id === 'move') return openMove();
  if (id === 'marker') return setEd({ dialog: { kind: 'marker', values: { note: '' } } });
  return edit(id);
}

/** Ctrl+G: Go to time, the one time field in a dialog. */
export function openGoto() {
  setEd({ dialog: { kind: 'goto', values: {} } });
}

/** Go to time's field: Enter (snapped to Check's grid, Alt+Enter exact)
 * moves the playhead, brings it into view and closes the dialog; the snap
 * words go to a toast since the field closes with it. */
function GotoField() {
  const s = useEd();
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => { ref.current?.querySelector('input')?.select(); }, []);
  const go = (t: number, _exact?: boolean, caption?: string) => {
    seek(t);
    const v = ed().view;
    setView({ ...v, start: t - (v.width * v.spp) / 2 });
    setEd({ dialog: null });
    toast(`Playhead at ${tc(t)}${caption ? ` · ${caption}` : ''}`);
  };
  const past = (t: number) => (t < 0 ? 'A time here cannot be before 0' : duration() > 0 && t > duration() + 1e-6 ? `Past the end of the episode (${tc(duration())})` : null);
  return (
    <span ref={ref} class="row g6">
      <TimeInput label="Time" name="Go to time" value={s.player.pos} ctx={edCtx(s)} snap={fieldSnap()} check={past} onSet={go} />
    </span>
  );
}

export function openMove() {
  setEd({ dialog: { kind: 'slip', values: { n: 1, unit: 'frames' } } });
}

function CheckTools() {
  const s = useEd();
  const lanesBtn = useRef<HTMLButtonElement>(null);
  const hasSel = !!(s.sel || region());
  const fits = editFits(s);
  return (
    <div class="tl-toolbar" role="toolbar" aria-label="Check tools">
      <div class="tl-groups">
      <div class="tgroup"><span class="tgroup__name">Play</span>
        <button class={s.player.playing ? 'tbtn on' : 'tbtn'} type="button" title="Play / pause (Space) — with a selection: the selection with 2 s around it" onClick={playContext}><Ico d={s.player.playing ? 'M8 5v14M16 5v14' : 'M7 5v14l11-7z'} /><span class="tb-word">{s.player.playing ? 'Pause' : 'Play'}</span></button>
        <button class={s.loop ? 'tbtn on' : 'tbtn'} aria-pressed={s.loop} type="button" title={`Loop the selection (${K('loop')})`} onClick={toggleLoop}>⟲ Loop</button>
        <button class={s.listen === 'together' ? 'tbtn on' : 'tbtn'} aria-pressed={s.listen === 'together'} type="button" title={`Play the dub and its base together: one voice over the original = in sync; an echo = not (${K('together')})`} onClick={() => setListen('together')}>Together <span class="kbd">{K('together')}</span></button>
        <button class={s.listen === 'split' ? 'tbtn on' : 'tbtn'} aria-pressed={s.listen === 'split'} type="button" title={`Together, split: the base in the left ear, the dub in the right — one centred voice = in sync; a flam between the ears = an offset (Shift+${K('together')})`} onClick={() => setListen('split')}>Split <span class="kbd">⇧{K('together')}</span></button>
        <button class={s.listen === 'ab' ? 'tbtn on' : 'tbtn'} aria-pressed={s.listen === 'ab'} type="button" title={`A/B: the result ⇄ the dub as delivered (or the base) at the same moment (${K('ab')})`} onClick={abSwitch}>A/B{s.listen === 'ab' ? `: ${s.abB ? (s.abWith === 'dub' ? 'dub' : 'base') : 'result'}` : ''} <span class="kbd">{K('ab')}</span></button>
      </div>
      <div class="tgroup tgroup--check"><span class="tgroup__name">Check</span>
        <button class="tbtn" type="button" title={`The next open moment (${K('next')}; Shift+${K('next')} = previous)`} onClick={() => nextMoment(false)}>Next <span class="kbd">{K('next')}</span></button>
        <button class="tbtn" type="button" title="Confirm the decision in the dubs ticked in “Do it in” (Enter)" style={{ color: 'var(--status-ok)' }} onClick={confirmCurrent}>✓ Confirm <span class="kbd">Enter</span></button>
      </div>
      <div class="tgroup"><span class="tgroup__name" title={fits.length > 1 ? `Edits act on the ${fits.length} dubs ticked in “Do it in”` : undefined}>Edit{fits.length > 1 ? ` ×${fits.length}` : ''}</span>
        {EDIT_BUTTONS.map((b) => {
          const st = toolState(b.id, hasSel, s.costs[b.id]);
          const tip = `${b.tip} (${K(b.key)})${st.cost && !st.why ? `\nRe-encodes here: ${st.cost}` : ''}${fits.length > 1 && b.range ? `\nActs on the ${fits.length} dubs ticked in “Do it in”: one undo step.` : ''}${st.why ? `\nNot here: ${st.why}` : ''}`;
          return (
            <button class="tbtn" type="button" disabled={st.off} title={tip} onClick={() => runTool(b.id)}>
              {b.name} <span class="kbd">{K(b.key)}</span>{st.cost && <span class={st.why ? 'cost cost-full err' : st.cost === '0 s' ? 'cost cost-full ok' : 'cost cost-full'}>{st.cost}</span>}{st.why && <span class="cost cost-x err" aria-hidden="true">×</span>}
            </button>
          );
        })}
      </div>
      <div class="tgroup tgroup--view"><span class="tgroup__name">View</span>
        <SubsToolGroup />
        <SnapButton />
        <button class="tbtn" type="button" aria-label="Zoom out (−)" title="Zoom out (−)" onClick={() => zoom(2)}>−</button>
        <button class="tbtn" type="button" aria-label="Zoom in (+)" title="Zoom in (+)" onClick={() => zoom(0.5)}>+</button>
        <button class="tbtn" type="button" title={`Zoom to the selection (${K('zoom_sel')})`} onClick={zoomSel}><span class="lbl-long">Fit selection</span><span class="lbl-short">Fit</span></button>
        <button class="tbtn" type="button" title={`The whole episode (${K('zoom_fit')})`} onClick={zoomFit}>Whole</button>
        <div class="more-wrap">
          <button ref={lanesBtn} class={s.more ? 'tbtn on' : 'tbtn'} type="button" aria-expanded={s.more} aria-haspopup="menu" title="Lane look: waveform / dB / spectrogram, vertical zoom, heights" onClick={() => setEd({ more: !s.more })}>Lanes ▾</button>
          {s.more && <LanesMenu anchor={lanesBtn.current} />}
        </div>
      </div>
      </div>
    </div>
  );
}

function SnapButton() {
  const s = useEd();
  const next = { audio: 'video', video: 'off', off: 'audio' } as const;
  const word = { audio: 'audio frames', video: 'video frames', off: 'off' }[s.snap];
  const tip = 'Snap edits to: audio frames (no re-encode) · video frames · off (edges re-encode a few frames). ' + (s.snap === 'off' ? 'Now off: an edit edge off the audio frame grid re-encodes the frames around it (the cost shows before you apply); a cut must still be whole frames long.' : 'Alt-drag an edge to go to samples.');
  return <button class="tbtn" type="button" title={tip} onClick={() => setSnap(next[s.snap])}>Snap<span class="snap-long">: {word}</span> ▾</button>;
}

/** View → Lanes ▾: the lane look and heights, follow, A/B
 * with; opens under its button. */
function LanesMenu({ anchor }: { anchor: HTMLElement | null }) {
  const s = useEd();
  const close = () => setEd({ more: false });
  const item = (label: string, k: string, tip: string, f: () => void, off = false) => (
    <button class="menu__item" type="button" title={tip} disabled={off} onClick={() => { close(); f(); }}><span>{label}</span>{k && <span class="kbd">{k}</span>}</button>
  );
  const sel = s.sel?.lane ? s.tl?.lanes.find((l) => l.id === s.sel!.lane) : undefined;
  return (
    <Anchored anchor={anchor} onClose={close} label="Lanes">
      {item(`Fit lanes to window: ${s.fitLanes ? 'on' : 'off'}`, 'Shift+F', "Expanded lanes share the timeline's height; off: fixed heights — drag a lane's bottom edge", () => setFitLanes(!s.fitLanes))}
      {item('Reset vertical zoom', '', "Every lane's vertical zoom back to ×1 (a view setting: the audio never changes)", resetVerticalZoom, !anyZoomed(s.lanes))}
      {sel && item(`${laneName(sel)}: waveform`, '', 'Linear waveform', () => setLaneLook(sel.id, 'lin'))}
      {sel && item(`${laneName(sel)}: dB`, '', 'Waveform in dB: for fill levels and join loudness', () => setLaneLook(sel.id, 'db'))}
      {sel && item(`${laneName(sel)}: spectrogram`, '', 'Spectrogram', () => setLaneLook(sel.id, 'spec'))}
      {item(`A/B with: ${s.abWith === 'dub' ? 'the dub as delivered' : 'the base'}`, '', 'A/B compares the result with the dub as delivered, or with the base', () => setEd((x) => ({ abWith: x.abWith === 'dub' ? 'reference' : 'dub' })))}
      {item(`Follow playhead: ${s.follow ? 'on' : 'off'}`, '', 'Scroll with playback', () => setEd((x) => ({ follow: !x.follow })))}
    </Anchored>
  );
}

export function openSpeed() {
  setEd({ dialog: { kind: 'speed', values: { how: 'fps', ratio: 1.0427, from: '25', to: '23.976', tempo: false } } });
}

function Dialog() {
  const s = useEd();
  const d = s.dialog;
  const [v, setV] = useState<Record<string, any>>({});
  useEffect(() => setV(d?.values ?? {}), [d?.kind]);
  // Speed / tempo: measure the selection's pitch against the base when the
  // dialog opens and when its ratio changes; preselect what it says until
  // the user picks one.
  const [pitch, setPitch] = useState<{ state: 'idle' | 'measuring' | 'failed'; a: PitchAnswer | null; why: string }>({ state: 'idle', a: null, why: '' });
  // The match picture's way: the option under the pointer, else
  // the switch's choice, else the chosen option.
  const [way, setWay] = useState<{ hover: Way | null; view: Way | null }>({ hover: null, view: null });
  useEffect(() => setWay({ hover: null, view: null }), [d?.kind]);
  const ratio = d?.kind === 'speed' ? dialogRatio(v) : null;
  useEffect(() => {
    if (d?.kind !== 'speed' || ratio == null) return;
    let live = true;
    setPitch({ state: 'measuring', a: null, why: '' });
    void speedPitch({ ratio, picture: true }).then((r) => {
      if (!live) return;
      if (!r.ok) return setPitch({ state: 'failed', a: null, why: r.why });
      setPitch({ state: 'idle', a: r.r, why: '' });
      const p = preselect(r.r);
      if (p) setV((x) => (x.picked ? x : { ...x, tempo: p.tempo }));
    });
    return () => { live = false; };
  }, [d?.kind, ratio == null ? null : ratio.toFixed(6)]);
  if (!d) return null;
  const close = () => setEd({ dialog: null });
  const fpsVal = (x: string) => (x === '23.976' ? 24000 / 1001 : x === '29.97' ? 30000 / 1001 : Number(x));
  const body = () => {
    switch (d.kind) {
      case 'speed': return (
        <>
          <h2 class="df-dialog__title">Speed / tempo for the selection</h2>
          <p class="m0 df-caption">The dub material from the selection start plays at the new rate across the selection; what follows keeps its sync. The selection is re-encoded.</p>
          <div class="seg"><span class={v.how === 'fps' ? 'on' : ''} onClick={() => setV({ ...v, how: 'fps' })}>From → to fps</span><span class={v.how === 'ratio' ? 'on' : ''} onClick={() => setV({ ...v, how: 'ratio' })}>Ratio</span></div>
          {v.how === 'fps' ? (
            <div class="row">
              <select class="input" value={v.from} onChange={(e) => setV({ ...v, from: (e.target as HTMLSelectElement).value })}>{['25', '24', '23.976', '29.97', '30'].map((x) => <option>{x}</option>)}</select>
              <span>→</span>
              <select class="input" value={v.to} onChange={(e) => setV({ ...v, to: (e.target as HTMLSelectElement).value })}>{['23.976', '24', '25', '29.97', '30'].map((x) => <option>{x}</option>)}</select>
              <span class="df-mono df-muted">×{(fpsVal(v.from) / fpsVal(v.to)).toFixed(4)}</span>
            </div>
          ) : (
            <label class="field"><span>Ratio</span><input class="input input--mono" type="number" step="0.0001" value={v.ratio} onInput={(e) => setV({ ...v, ratio: Number((e.target as HTMLInputElement).value) })} /></label>
          )}
          {pitch.a?.picture && (() => {
            const shown = shownWay(way.hover, way.view, !!v.tempo);
            return (
              <div class="col g2 speed-match">
                <span class="seg seg--xs" role="radiogroup" aria-label="Show the match for">
                  {WAYS.map((w) => <button type="button" class={shown === w.id ? 'on' : ''} aria-pressed={shown === w.id} onClick={() => setWay((x) => ({ ...x, view: w.id }))}>{w.name}</button>)}
                </span>
                <MatchPicture pic={pitch.a!.picture!} way={shown} />
                <span class="df-caption">{wayCaption(shown)} · {legendWords()}</span>
              </div>
            );
          })()}
          <div class="df-options">
            <div class={!v.tempo ? 'df-option df-option--on' : 'df-option'} role="radio" aria-checked={!v.tempo} onMouseEnter={() => setWay((x) => ({ ...x, hover: 'speed' }))} onMouseLeave={() => setWay((x) => ({ ...x, hover: null }))} onClick={() => setV({ ...v, tempo: false, picked: true })}><span class="df-radio"></span><div class="col g0"><b>Speed change {measuredBadge(pitch.a, false) && <span class="df-chip df-chip--ok">{measuredBadge(pitch.a, false)}</span>}</b><span class="df-caption">A resample: the pitch moves with the speed (like a PAL speed-up undone).</span></div></div>
            <div class={v.tempo ? 'df-option df-option--on' : 'df-option'} role="radio" aria-checked={v.tempo} onMouseEnter={() => setWay((x) => ({ ...x, hover: 'tempo' }))} onMouseLeave={() => setWay((x) => ({ ...x, hover: null }))} onClick={() => setV({ ...v, tempo: true, picked: true })}><span class="df-radio"></span><div class="col g0"><b>Tempo change {measuredBadge(pitch.a, true) && <span class="df-chip df-chip--ok">{measuredBadge(pitch.a, true)}</span>}</b><span class="df-caption">The pitch is kept (for a source that was already pitch-corrected).</span></div></div>
          </div>
          {(() => { const l = pitchLine(pitch.a, pitch.state, pitch.why); return l.text ? <p class={`m0 df-caption ${l.cls}`} role="status">{l.text}</p> : null; })()}
          {(() => { const l = spectralLine(pitch.a); return l ? <p class={`m0 df-caption ${l.cls}`}>{l.text}</p> : null; })()}
        </>
      );
      case 'gain': return (
        <>
          <h2 class="df-dialog__title">Gain and fades</h2>
          <p class="m0 df-caption">For the fill or original bed at the selection. Fades 5–80 ms.</p>
          <label class="field"><span>Gain, dB</span><input class="input input--mono" type="number" step="0.5" value={v.gain} onInput={(e) => setV({ ...v, gain: Number((e.target as HTMLInputElement).value) })} /></label>
          <label class="field"><span>Fade in, ms</span><input class="input input--mono" type="number" min="5" max="80" value={v.fin} onInput={(e) => setV({ ...v, fin: Number((e.target as HTMLInputElement).value) })} /></label>
          <label class="field"><span>Fade out, ms</span><input class="input input--mono" type="number" min="5" max="80" value={v.fout} onInput={(e) => setV({ ...v, fout: Number((e.target as HTMLInputElement).value) })} /></label>
        </>
      );
      case 'slip': return (
        <>
          <h2 class="df-dialog__title">Move the dub inside its section</h2>
          <p class="m0 df-caption">The dub content of the section at the selection plays this much later (negative: earlier); the section's edges stay. Audio frames keep it copied; samples re-encode it.</p>
          <div class="row g6">
            <label class="field grow"><span>By</span><input class="input input--mono" type="number" step="1" value={v.n} onInput={(e) => setV({ ...v, n: Number((e.target as HTMLInputElement).value) })} /></label>
            <div class="seg"><span class={v.unit === 'frames' ? 'on' : ''} onClick={() => setV({ ...v, unit: 'frames' })}>audio frames</span><span class={v.unit === 'samples' ? 'on' : ''} onClick={() => setV({ ...v, unit: 'samples' })}>samples</span></div>
          </div>
          <span class="df-caption df-mono">= {((v.n ?? 0) * (v.unit === 'samples' ? 1 / edCtx(s).rate : frameNow(s) || 0.021) * 1000).toFixed(3)} ms</span>
        </>
      );
      case 'goto': return (
        <>
          <h2 class="df-dialog__title">Go to time</h2>
          <p class="m0 df-caption">Type a time in any unit (0:07.744, 9216smp, 363af, 186vf); Enter moves the playhead there{fieldSnap() ? `, on the ${fieldSnap()!.what} grid (Alt+Enter: exactly)` : ''}. Esc closes.</p>
          <GotoField />
        </>
      );
      case 'marker': return (
        <>
          <h2 class="df-dialog__title">Marker at {tc(s.player.pos)}</h2>
          <label class="field"><span>Note</span><input class="input" autoFocus value={v.note} onInput={(e) => setV({ ...v, note: (e.target as HTMLInputElement).value })} /></label>
        </>
      );
    }
  };
  const apply = async () => {
    close();
    if (d.kind === 'speed') {
      const extra = v.how === 'fps' ? { from_fps: fpsVal(v.from), to_fps: fpsVal(v.to), tempo: v.tempo } : { ratio: v.ratio, tempo: v.tempo };
      await edit('speed', extra);
    } else if (d.kind === 'gain') {
      await edit('gain', { gain_db: v.gain });
      await edit('fades', { xfade_ms: v.fin, xfade_out_ms: v.fout });
    } else if (d.kind === 'slip') await edit('slip', { delta: (v.n ?? 0) * (v.unit === 'samples' ? 1 / edCtx(s).rate : frameNow(s) || 0.021), snap: v.unit !== 'samples' });
    else if (d.kind === 'marker' && v.note) await addMarker(v.note);
  };
  // Go to time: the field applies itself on Enter; the dialog has no Apply.
  if (d.kind === 'goto') {
    return (
      <div class="scrim" role="dialog" aria-modal="true" aria-label="Go to time" onKeyDown={(e) => { if (e.key === 'Escape') close(); e.stopPropagation(); }}>
        <div class="df-dialog col">
          {body()}
          <div class="df-actions"><button class="df-btn" type="button" onClick={close}>Close</button></div>
        </div>
      </div>
    );
  }
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-label="Check dialog" onKeyDown={(e) => { if (e.key === 'Escape') close(); if (e.key === 'Enter') { e.preventDefault(); apply(); } e.stopPropagation(); }}>
      <div class="df-dialog col">
        {body()}
        <div class="df-actions">
          <button class="df-btn df-btn--primary" type="button" onClick={apply}>Apply</button>
          <button class="df-btn" type="button" onClick={close}>Cancel</button>
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------ status and inspector

/** The time field's context on the timeline: the grid track's
 * rate, codec frame and codec (the selection's track, else the lane under
 * the pointer, else the first dub), the base video's frame rate. */
export const edCtx = (s: EdState, lane?: string | null): Ctx => laneCtx(gridLaneOf(s, lane), s.tl?.video?.fps ?? null, s.tl?.frame_secs);

/** The selection bar over the lanes. */
function EditorSelBar() {
  const s = useEd();
  const [unit] = useUnit();
  const ctx = edCtx(s);
  const lanes = s.tl?.lanes ?? [];
  // The snapped edges go after the words as their own button;
  // "on N dubs" counts the dubs an edit goes to:
  // "Do it in"'s ticks of the open moment, else the All-dubs switch.
  const on = selOnWords({ sel: s.sel, lanes, maps: s.tl?.maps ?? {}, scopeAll: s.scopeAll, unit, ctx, textLines: s.selLines, name: laneName, fits: [], dubs: editFits(s) });
  const snap = fieldSnap();
  const set = (a: number, b: number, exact?: boolean) => {
    const lane = s.sel?.lane ?? lanes.find((l) => l.kind === 'result')?.id ?? lanes[0]?.id;
    // An edge typed exact (Alt+Enter) stays exact while it is still off the grid.
    const off = (t: number) => !!snap && Math.abs(t / snap.grid - Math.round(t / snap.grid)) * snap.grid > 1e-6;
    const keep = !!exact || (!!s.sel?.exact && (off(a) || off(b)));
    if (lane) select({ a: Math.max(0, a), b: Math.min(duration(), b), lane, ...(keep ? { exact: true } : {}) });
  };
  return <SelBar sel={s.sel} ctx={ctx} duration={duration()} onSet={set} on={on} snap={snap} extra={<SnappedEdges />} />;
}

/** "snapped: StudioB 0–0.209 s · the other 7: 0–0.192 s ▾": only the dubs
 * whose edges differ; a click shows every dub's edges. */
function SnappedEdges() {
  const s = useEd();
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const lanes = s.tl?.lanes ?? [];
  const rows = snappedRows(s.sel, editFits(s), lanes, laneName);
  const line = snappedEdges(s.sel, editFits(s), lanes, laneName);
  if (!rows || !line) return null;
  return (
    <>
      <button ref={btn} class="tbtn tbtn--xs selbar__snap ell" type="button" aria-expanded={open} aria-haspopup="dialog" title="Each dub snaps to its own audio frames — click for every dub's edges" onClick={() => setOpen(!open)}>snapped: {line} ▾</button>
      {open && (
        <Anchored anchor={btn.current} onClose={() => setOpen(false)} cls="menu pop-table" role="dialog" label="Each dub's snapped edges" align="end">
          <span class="section-label">Each dub's snapped edges</span>
          {rows.map((r) => <div class={r.differs ? 'pop-table__row warn' : 'pop-table__row'}><span class="ell">{r.name}</span><span class="df-mono">{r.words}</span></div>)}
        </Anchored>
      )}
    </>
  );
}

/** "Re-encoded 61.5 s in 8 dubs · most: StudioB 4.3 %" with each dub's
 * seconds in a table on click. */
function BudgetEntry() {
  const s = useEd();
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const b = budgetSummary(s.tl?.budgets ?? [], (x) => dubName(x.name, x.track));
  return (
    <>
      <button ref={btn} class="tbtn tbtn--xs warn ell budget-entry" type="button" aria-expanded={open} aria-haspopup="dialog" title="Each dub's re-encoded seconds" onClick={() => setOpen(!open)}>■ {b.line}{b.rows.length ? ' ▾' : ''}</button>
      {open && b.rows.length > 0 && (
        <Anchored anchor={btn.current} onClose={() => setOpen(false)} cls="menu pop-table" role="dialog" label="Re-encoded per dub" align="end">
          <span class="section-label">Re-encoded per dub</span>
          {b.rows.map((r) => <div class="pop-table__row"><span class="ell" title={r.name}>{r.name}</span><span class={`df-mono${r.whole || (r.secs ?? 0) > 0 ? ' warn' : ' df-muted'}`}>{r.words}</span></div>)}
        </Anchored>
      )}
    </>
  );
}

/** Hearing words without their "Hearing" head, for the status bar. */
function hearingShort(w: string): string {
  const m = /^Hearing( together| A| B)?: (.*)$/.exec(w);
  if (!m) return w.replace(/^Hearing:?\s*/, '');
  return m[1] === ' together' ? `${m[2]} together` : m[1] ? `${m[2]} (${m[1].trim()})` : m[2];
}

/** Playhead, Selection, Snap and Hearing in the app's status bar. */
export function EditorTimeStatus() {
  const s = useEd();
  const [unit] = useUnit();
  const ctx = edCtx(s);
  const lanes = s.tl?.lanes ?? [];
  const sel = selStatus({ sel: s.sel, lanes, maps: s.tl?.maps ?? {}, scopeAll: s.scopeAll, unit, ctx, name: laneName, dubs: editFits(s) });
  const snap = s.snap === 'off' ? 'off — off-grid edits are re-encoded' : s.snap === 'video' ? 'video frames' : snapWords(ctx);
  return (
    <>
      <span class="nowrap">Playhead <span class="df-mono sb-playhead">{unit === 'hms' ? tc(s.player.pos) : `${format(s.player.pos, unit, ctx)}`}</span></span>
      <span class="nowrap ell">Selection <span class="df-mono ink">{sel}</span></span>
      <span class="nowrap">Snap: {snap}</span>
      <span class="ell">Hearing: {hearingShort(hearingNow(s).words)}</span>
    </>
  );
}

function StatusBar() {
  const s = useEd();
  const m = s.player.meters;
  const db = (x: number) => (x <= 0.00001 ? '−∞' : (20 * Math.log10(x)).toFixed(0));
  return (
    <div class="statusbar">
      <span>Zoom: {spanWords(s.view)} <span class="kbd">+</span> <span class="kbd">−</span> <span class="kbd">Z</span> <span class="kbd">0</span></span>
      {s.player.playing && <span class="meters" aria-label={`Level L ${db(m[0])} dB, R ${db(m[1])} dB`}><i style={{ width: `${Math.min(100, m[0] * 100)}%` }}></i><i style={{ width: `${Math.min(100, m[1] * 100)}%` }}></i></span>}
      {!s.player.device && <span class="warn">No sound device — playback is silent</span>}
      {anyZoomed(s.lanes) && <span class="ell" title="Vertical zoom is a view setting — it never changes the audio">Vertical zoom: view only</span>}
      {s.tl && hiddenWords(s.tl.lanes, showOf(s)) && <a class="ell acc" href="#" onClick={(e) => { e.preventDefault(); setEd({ leftTab: 'tracks' }); }}>{hiddenWords(s.tl.lanes, showOf(s))}</a>}
      <span class="sp"></span>
      <BudgetEntry />
    </div>
  );
}

function VideoBox() {
  const s = useEd();
  const box = useRef<HTMLDivElement>(null);
  // Settings over Check: the native video steps aside.
  const covered = useStore().settings;
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || covered) { videoRect(null); return; }
    const send = () => videoRect(el.getBoundingClientRect(), el);
    send();
    const ro = new ResizeObserver(send);
    ro.observe(el);
    window.addEventListener('resize', send);
    return () => {
      ro.disconnect();
      window.removeEventListener('resize', send);
      videoRect(null);
    };
  }, [s.video.mode, s.video.under, covered]);
  const fps = s.tl?.video?.fps;
  const vt = s.player.pos + (s.tl?.video?.delay_secs ?? 0);
  return (
    <div class="videobox" ref={box} aria-label="Video preview">
      {s.video.mode === 'frames' && s.video.src && <img src={s.video.src} alt="Video frame at the playhead" />}
      {s.video.mode !== 'mpv' && !s.video.src && <span class="df-caption" style={{ color: '#a3adb8' }}>{s.tl?.video ? 'Video preview · follows playback' : 'No base video'}</span>}
      <span class="df-mono videobox__tc" title="Video frame and time (, and . step one frame)">{frameWords(vt, fps, s.frame && Math.abs(s.frame.t - vt) < 0.0005 ? s.frame : null)}</span>
    </div>
  );
}

/** The frames around the selected chapter mark: thumbnails, the chapter's frame, scene starts. */
function FrameStrip() {
  const s = useEd();
  const n = s.chapter;
  const c = n ? s.tl?.chapters?.[n - 1] : null;
  const [d, setD] = useState<{ frames: VFrame[]; delay_secs?: number; placement?: { on_start: boolean; frames_off: number; start?: number | null; words: string } | null } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const hasVideo = !!s.tl?.video;
  useEffect(() => {
    setD(null);
    setErr(null);
    if (!c || !hasVideo) return;
    let live = true;
    call<any>('video_frames', { t: c.start, before: 2, after: 3, thumbs: true, around_scene: true, width: 160 })
      .then((r) => live && setD(r))
      .catch((e) => live && setErr(e instanceof CallError ? e.message : String(e)));
    return () => { live = false; };
  }, [n, c?.start, hasVideo]);
  if (!c || !hasVideo) return null;
  const p = d?.placement;
  return (
    <div class="framestrip" aria-label={`Frames around chapter ${n}`}>
      <div class="row g6"><span class="section-label">Chapter {n}{c.name ? ` · ${c.name}` : ''} — frames at {tc(c.start)}</span><span class="sp"></span>
        <button class="tbtn tbtn--xs" type="button" aria-label="Close the frame strip" onClick={() => setEd({ chapter: null })}>×</button></div>
      {!d && !err && <span class="df-caption">Reading the frames…</span>}
      {err && <span class="df-caption warn">{err}</span>}
      {d && <div class="framestrip__row">{d.frames.map((f) => (
        <button type="button" class={`framestrip__f${f.offset === 0 ? ' framestrip__f--chapter' : ''}${f.scene_start ? ' framestrip__f--scene' : ''}`}
          title={`Frame ${f.n} · ${f.time ?? tc(f.t)}${f.offset === 0 ? ' · the chapter is here' : ''}${f.scene_start ? ' · first frame of a scene' : ''} — click to go there`}
          onClick={() => { setEd({ frame: f }); seek(Math.max(0, f.t - (d.delay_secs ?? 0))); }}>
          {f.src ? <img src={f.src} alt={`Frame ${f.n}`} /> : <span class="framestrip__ph"></span>}
          <span class="df-mono framestrip__cap">{thumbCaption(f)}</span>
          {f.scene_start && <span class="framestrip__scene">scene</span>}
        </button>
      ))}</div>}
      {p && <div class="row g6"><span class={p.on_start ? 'glyph ok' : 'glyph warn'}>{p.on_start ? '✓' : '!'}</span><span class="grow df-caption">{cap(p.words)}{p.on_start ? '' : p.start != null ? ` (${tc(p.start)})` : ' — no scene start within 2 s (lower the scene threshold on Mux for a fade)'}</span>
        {!p.on_start && p.start != null && <button class="df-btn btn-sm" type="button" onClick={() => moveChapter(n!, c.start, 'scene')}>Snap to the scene start</button>}</div>}
    </div>
  );
}

function Conf({ r }: { r: Region }) {
  const c = String(r.detail?.ad?.confidence ?? (r.state === 'needs' ? 'low' : ''));
  if (!['high', 'medium', 'low'].includes(c)) return null;
  return <span class="row" style={{ gap: '4px' }}><span class={`df-conf df-conf--${c}`}><i></i><i></i><i></i></span><span class="df-caption">{c}</span></span>;
}

/** A cut's origin, its length in whole frames of its dub and, when the
 * options above don't offer it, "Remove this cut". With
 * several `tracks` the length goes to each, snapped to its own frames. */
export function CutBox({ r, tracks, remove }: { r: Region; tracks: string[]; remove: boolean }) {
  const s = useEd();
  const len = Number(r.detail?.length_secs ?? 0);
  const at = Number(r.detail?.at_secs ?? r.start);
  const lane = `res:${r.fit}`;
  const ctx = edCtx(s, lane);
  const fsec = frameNow(s, lane);
  const origin = cutOrigin(r);
  const lanes = s.tl?.lanes ?? [];
  const each = tracks.length > 1 ? tracks.map((t) => lanes.find((l) => l.kind === 'result' && l.fit === t)).filter((l): l is Lane => !!l)
    .map((l) => `${laneName(l)} ${secsWord(wholeFrames(len, frameSecs(l, fsec)))}`) : [];
  return (
    <div class="col g4" aria-label="The cut">
      <span class="section-label">The cut</span>
      <span class="df-caption">{originWords(origin)}</span>
      <TimeInput label="Length" name="Cut length" value={len} ctx={ctx} check={cutLengthCheck}
        onSet={(t) => { if (Math.abs(wholeFrames(t, fsec) - len) > 1e-9) cutEdit(t <= 1e-9 ? 'uncut' : 'cut_length', at, tracks, t <= 1e-9 ? undefined : t); }} />
      <span class="df-caption">Whole {codecWord(ctx.frameSamples, ctx.codec)} frames of this dub ({(fsec * 1000).toFixed(3)} ms): longer skips more of the dub, shorter skips less, 0 removes the cut.{each.length ? ` Each dub in its own frames: ${each.join(' · ')}.` : ''}</span>
      {remove && <>
        <button class="df-btn" type="button" style={{ alignSelf: 'flex-start' }} onClick={() => cutEdit('uncut', at, tracks)}>Remove this cut</button>
        <span class="df-caption">{removeCutWords(len, origin)}</span>
      </>}
    </div>
  );
}

const secsWord = (t: number) => `${+t.toFixed(3)} s`;

/** A review item's options in the inspector, worded like its Review card
 * (`reviewCard`): clicking one previews it on the Result lane and
 * plays it; Confirm (Enter) applies it, Esc or the applied option reverts. */
function InspectorOptions({ r, rv, items }: { r: Region; rv: any; items: ReviewItem[] }) {
  const s = useEd();
  const it = items.find((i) => i.track === r.fit && i.key === r.key);
  const card = it ? reviewCard(it) : null;
  const opts: { name: string; label: string; recommended: boolean; chosen: boolean; possible: boolean; sub?: string; cost?: string; costKind?: string }[] = card
    ? card.options.map((o) => ({ name: o.name, label: o.label, recommended: o.recommended, chosen: o.chosen, possible: o.possible, sub: o.note ?? o.effect, cost: o.cost, costKind: o.costKind }))
    : rv.options.map((o: any) => ({ name: o.name, label: cap(String(o.name).replace(/_/g, ' ')), recommended: o.recommended, chosen: o.chosen, possible: true }));
  const appliedName = opts.find((o) => o.chosen)?.name ?? opts.find((o) => o.recommended)?.name ?? '';
  const t: PreviewTarget | null = r.fit && r.key && r.review != null ? { track: r.fit, key: r.key, item: r.review, applied: appliedName } : null;
  const cur = t ? shownOption(s.optPreview, t, appliedName) : appliedName;
  const pv = s.optPreview && t && s.optPreview.key === t.key && s.optPreview.track === t.track ? s.optPreview : null;
  return (
    <>
      <div class="df-options" role="radiogroup" aria-label="Options">
        {opts.map((o, k) => (
          <div class={cur === o.name ? 'df-option df-option--on' : 'df-option'} role="radio" aria-checked={cur === o.name} aria-disabled={!o.possible} tabIndex={0}
            style={o.possible ? undefined : { opacity: 0.7 }} onClick={() => t && o.possible && previewOption(t, o.name)}>
            <span class="df-radio"></span><div class="col g0">
              <b>{o.label} {o.recommended && <span class="df-caption">(recommended)</span>} {o.name === appliedName && pv && <span class="df-caption">(applied)</span>} <span class="df-kbd">{k + 1}</span></b>
              {o.sub && <span class="df-caption">{o.sub}</span>}
              {o.cost && <span class={o.costKind === 'ok' ? 'ok df-caption' : 'cost'}>{o.cost}</span>}
            </div>
          </div>
        ))}
      </div>
      {pv && <span class="df-caption acc" role="status">Previewing on the Result lane (dashed), not applied{pv.cost ? ` · ${pv.cost} re-encoded` : ''}. Space plays it · A: applied ⇄ preview · E: with the original · Enter confirms · Esc reverts.</span>}
    </>
  );
}

/** The one subtitle line under the video: the chosen track's cue
 * at the playhead, with the picker; never several tracks. */
function OneSubtitle() {
  const s = useEd();
  const lanes = s.tl?.lanes ?? [];
  const subs = lanes.filter((l) => l.kind === 'subtitles');
  if (!subs.length) return null;
  const choice = underChoice();
  const u = underVideo(lanes, choice, s.player.pos);
  const box = underBox(u.text);
  return (
    <div class="onesub" aria-label="Subtitle under the video">
      <select class="input input--xs onesub__pick" aria-label="Subtitle under the video" value={u.lane ?? 'none'} onChange={(e) => setUnder((e.target as HTMLSelectElement).value)}>
        {subs.map((l) => <option value={l.id}>{trackHead(l.name)}</option>)}
        <option value="none">none</option>
      </select>
      <span class={u.empty ? 'onesub__text df-muted' : box.long ? 'onesub__text onesub__text--long' : 'onesub__text'} lang="uk" title={box.note || undefined} tabIndex={box.long ? 0 : undefined}>{u.text.split('\n').map((x, i) => <>{i > 0 && <br />}{x}</>)}</span>
    </div>
  );
}

/** The right column: the video, one subtitle line, the frames of a
 * selected chapter, and the inspector of the opened moment, the
 * selected region or the selection. */
function Inspector() {
  const s = useEd();
  const app = useStore();
  const r = region();
  const m = momentByKey(s.moment ?? s.mSel);
  // A selected cue in a cue context: its panel alone.
  if (cuePanelOn(s.subs.cue, s.bottom)) {
    return (
      <aside class="inspector check-right" aria-label="Inspector · cue">
        <VideoBox />
        <OneSubtitle />
        <FrameStrip />
        <div class="inspector__body inspector__scroll"><SubsPanel /></div>
      </aside>
    );
  }
  // Check keeps its right column at 1366 too (only the left column folds).
  if (m && (s.moment === m.key || !r)) {
    return (
      <aside class="inspector check-right" aria-label="Inspector">
        <VideoBox />
        <OneSubtitle />
        <FrameStrip />
        <div class="inspector__body inspector__scroll">
          {s.moment !== m.key && <a class="acc small" href="#" onClick={(e) => { e.preventDefault(); openMoment(m); }}>Open it — {momentDubs(m, (it) => dubName(it.track_name, it.track))} at {momentAt(m)} (Enter)</a>}
          <MomentInspector m={m} />
          {s.moment !== m.key && <span class="df-caption">Opening a moment zooms the timeline to it with 2 s around, shows only its dubs, and selects it.</span>}
        </div>
      </aside>
    );
  }
  const lane = s.tl?.lanes.find((l) => l.id === (r?.lane ?? s.sel?.lane));
  const laneWords = lane ? `${lane.name}${lane.sub ? ' · ' + lane.sub.split(' — ')[0] : ''}` : '';
  const rv = r?.detail?.review;
  // The frames of the track the region or selection is on.
  const fs = frameNow(s, r?.lane ?? s.sel?.lane);
  const frames = (a: number, b: number) => (fs ? Math.round((b - a) / fs) : 0);
  const p = s.costs;
  return (
    <aside class="inspector check-right" aria-label="Inspector">
      <VideoBox />
      <OneSubtitle />
      <FrameStrip />
      <div class="inspector__head">
        <span class="section-label row">Inspector{r?.badge ? ` · decision ${r.badge} of ${s.tl?.open ?? 0}` : r ? ' · region' : s.sel ? ' · selection' : ''}
</span>
        <span class="h-title">{r ? cap(r.label) : s.sel ? `Selection ${(s.sel.b - s.sel.a).toFixed(3)} s` : 'Nothing selected'}</span>
        {r && <div class="row" style={{ gap: '6px', flexWrap: 'wrap' }}>{r.state && <StateChip st={r.state} />}{laneWords && <span class="df-chip">{laneWords}</span>}<Conf r={r} /></div>}
      </div>
      <div class="inspector__body inspector__scroll">
        {!r && !s.sel && <p class="m0 df-caption">Press <b>N</b> for the next open moment, pick one in Moments, or drag on a lane to select a range and edit it. Everything is undoable (Ctrl+Z).</p>}
        {r && (
          <>
            {(rv?.found || r.detail?.found) && <p class="m0"><b>Found:</b> {rv?.found ?? r.detail.found}</p>}
            {r.detail?.yours && <p class="m0">{r.detail.yours}</p>}
            {(rv?.why || r.detail?.why) && <p class="m0 df-caption"><b>Why it matters:</b> {rv?.why ?? r.detail.why}</p>}
            {r.detail?.ad?.text && <><blockquote class="df-quote m0" lang="uk">«{r.detail.ad.text}»</blockquote><span class="df-caption">Speech found in the range · category: {r.detail.ad.category}</span></>}
            {r.end > r.start && (
              <>
                <div class="field"><span>Start</span><span class="input input--mono">{tc(r.start)}<span class="sp"></span>{r.editable && <><button class="nudge" type="button" aria-label="Start one frame earlier" onClick={() => nudgeAt(r.start, -(fs || 0.021), r.fit)}>◂</button><button class="nudge" type="button" aria-label="Start one frame later" onClick={() => nudgeAt(r.start, fs || 0.021, r.fit)}>▸</button></>}</span></div>
                <div class="field"><span>End</span><span class="input input--mono">{tc(r.end)}<span class="sp"></span>{r.editable && <><button class="nudge" type="button" aria-label="End one frame earlier" onClick={() => nudgeAt(r.end, -(fs || 0.021), r.fit)}>◂</button><button class="nudge" type="button" aria-label="End one frame later" onClick={() => nudgeAt(r.end, fs || 0.021, r.fit)}>▸</button></>}</span></div>
                <div class="field"><span>Length</span><span class="df-tc">{(r.end - r.start).toFixed(3)} s{frames(r.start, r.end) ? ` · ${frames(r.start, r.end).toLocaleString('en').replace(/,/g, ' ')} audio frames` : ''}</span></div>
              </>
            )}
            {r.detail?.gain_db && <div class="field"><span>Gain</span><span class="df-tc">{r.detail.gain_db.map((g: number) => `${g.toFixed(1)} dB`).join(' / ')}</span></div>}
            {rv?.options?.length ? (
              <InspectorOptions r={r} rv={rv} items={app.review?.items ?? []} />
            ) : r.key ? (
              <div class="df-options" role="radiogroup" aria-label="What to do">
                <div class={r.state !== 'rejected' ? 'df-option df-option--on' : 'df-option'} onClick={() => r.state === 'rejected' && decide('confirm', false)}><span class="df-radio"></span><div class="col g0"><b>{r.kind === 'cut' ? (cutOrigin(r) === 'yours' ? 'Keep the cut' : 'Cut it') : 'Keep this'} {!(r.kind === 'cut' && cutOrigin(r) === 'yours') && <span class="df-caption">(recommended)</span>}</b><span class="df-caption">{r.kind === 'cut' ? 'The following dub moves up.' : r.kind === 'speed' ? 'Played at this rate.' : 'As shown on the lane.'}</span></div></div>
                {/* A cut can be removed: the skipped dub comes back. */}
                <div class={r.state === 'rejected' ? 'df-option df-option--on' : 'df-option'} onClick={() => decide('reject')}><span class="df-radio"></span><div class="col g0"><b>{rejectWords(r.kind)}</b><span class="df-caption">{r.kind === 'cut' ? removeCutWords(Number(r.detail?.length_secs ?? 0), cutOrigin(r)) : 'The dub plays here as delivered.'}</span></div></div>
              </div>
            ) : null}
            {r.key && (
              <>
                <div class="row" style={{ flexWrap: 'wrap' }}>
                  <button class="df-btn" type="button" onClick={playContext}>Play <span class="df-kbd">Space</span></button>
                  <button class="df-btn" type="button" onClick={() => setListen('together').then(playContext)}>Play together <span class="df-kbd">{K('together')}</span></button>
                  <button class="df-btn" type="button" onClick={abSwitch}>A/B <span class="df-kbd">{K('ab')}</span></button>
                </div>
                <div class="row">
                  <button class="df-btn" type="button" onClick={() => decide('reject')}>{rejectWords(r.kind, !!r.review)} <span class="df-kbd">⌫</span></button>
                  <button class="df-btn df-btn--primary" type="button" onClick={() => decide('confirm')}>Confirm{r.kind === 'cut' ? ' cut' : ''} <span class="df-kbd">Enter</span></button>
                </div>
                {r.kind === 'cut' && r.fit && <CutBox r={r} tracks={[r.fit]} remove={!!rv?.options?.length} />}
                <span class="df-caption">{r.editable ? "Drag the region's edges to change it (snaps to audio frames). " : ''}{nextWords()}</span>
              </>
            )}
          </>
        )}
        {s.sel && !r && (
          <>
            <span class="df-caption">{(s.sel.b - s.sel.a).toFixed(3)} s{frames(s.sel.a, s.sel.b) ? ` · ${frames(s.sel.a, s.sel.b)} audio frames` : ''} · ←/→ move the end one frame, Shift+←/→ the start, Alt: one sample</span>
            <div class="field"><span>On</span><span class="ell">{laneWords || '—'}</span></div>
            <LinkedList />
            {lane && lane.kind !== 'source' && <div class="col g2" role="radiogroup" aria-label="Apply an edit to">
              <span class="section-label">Do it in</span>
              <label class="row g6"><input type="radio" name="scope" checked={!s.scopeAll} onChange={() => setEd({ scopeAll: false })} /> This dub{lane.fit ? '' : ' (the first fit)'}</label>
              <label class="row g6"><input type="radio" name="scope" checked={s.scopeAll} onChange={() => setEd({ scopeAll: true })} /> All dubs, same base time — one undo step</label>
            </div>}
            <span class="section-label">Edit the selection{editFits(s).length > 1 ? ` — in ${editFits(s).length} dubs` : ''}</span>
            {snappedEdges(s.sel, editFits(s), s.tl?.lanes ?? [], laneName) && <span class="df-caption">Each dub snaps to its own frames: {snappedEdges(s.sel, editFits(s), s.tl?.lanes ?? [], laneName)}</span>}
            {([['delete', 'Delete', 'X'], ['silence', 'Silence', 'G'], ['fill', 'From base', 'F'], ['mute', 'Base bed', 'U'], ['restore', 'As delivered', 'K']] as const).map(([k, label]) => (
              <button class="df-btn tool-row" type="button" disabled={p[k] && !p[k].allowed} title={p[k]?.reason ?? ''} onClick={() => edit(k)}>
                <span>{label}</span><span class="sp"></span>
                {p[k]?.gain_db !== undefined && p[k]?.gain_db !== null && <span class="df-caption">{p[k].gain_db! < 0 ? '−' : '+'}{Math.abs(p[k].gain_db!).toFixed(1)} dB</span>}
                {p[k] && <span class={p[k].allowed ? 'cost' : 'cost err'}>{p[k].allowed ? p[k].cost : 'not here'}</span>}<span class="df-kbd">{K(k)}</span>
              </button>
            ))}
            <button class="df-btn tool-row" type="button" onClick={openSpeed}><span>Speed / tempo…</span><span class="sp"></span><span class="df-kbd">{K('speed')}</span></button>
            {Object.values(p).find((x) => !x.allowed)?.reason && <span class="df-caption warn">{Object.values(p).find((x) => !x.allowed)!.reason}</span>}
          </>
        )}
      </div>
    </aside>
  );
}

/** Where the selected content is on the other lanes. */
function LinkedList() {
  const s = useEd();
  if (!s.sel || !s.tl) return null;
  const show = showOf(s);
  const m = linked(s.tl.lanes, s.sel.lane, s.sel.a, s.sel.b, s.tl.maps ?? {});
  const outs = selOutput(s.tl.lanes.find((l) => l.id === s.sel!.lane), s.sel.a, s.sel.b, s.tl.maps ?? {});
  if (!outs.length) return null;
  const rows = s.tl.lanes.filter((l) => m[l.id]?.length && (l.kind === 'reference' || l.kind === 'source' || (l.kind === 'result' && laneMode(l, show) !== 'off')));
  if (!rows.length) return null;
  const words = (v: { a: number; b: number }[]) => `${tc(v[0].a)}–${tc(v[v.length - 1].b)}`;
  return (
    <div class="col g2 linked-list">
      <span class="section-label">The same content on</span>
      {rows.slice(0, 12).map((l) => {
        const v = m[l.id];
        const span = v[v.length - 1].b - v[0].a;
        const file = l.kind === 'source' && l.fit ? outToFile(s.tl!.maps?.[l.fit] ?? [], outs[0].a, outs[outs.length - 1].b) : [];
        return (
          <div class="df-caption"><span class={l.kind === 'reference' ? 'wave-ref-ink' : l.kind === 'source' ? 'wave-dub-ink' : 'wave-res-ink'}>{laneName(l)}{l.kind === 'source' ? ' · source' : l.kind === 'result' ? ' · result' : ''}</span>{' '}
            <span class="df-mono">{words(v)}</span> · {span.toFixed(3)} s{v.length > 1 ? ` (${spanLen(v).toFixed(3)} s of it plays; the rest was cut)` : ''}
            {file.length > 0 && <> · in the file <span class="df-mono">{tc(file[0].a)}–{tc(file[file.length - 1].b)}</span></>}</div>
        );
      })}
    </div>
  );
}

function nextWords(): string {
  const s = ed();
  const r = region();
  const n = (s.tl?.regions ?? []).filter((x) => isOpen(x.state) && x.id !== r?.id && x.start > (r?.start ?? 0)).sort((a, b) => a.start - b.start)[0];
  if (!n) return '';
  const l = s.tl?.lanes.find((x) => x.id === n.lane);
  return `Next in time order: ${n.badge ?? ''} · ${cap(n.label)} at ${tc(n.start, false)}${l ? ` (${l.name})` : ''}.`;
}

// ------------------------------------------------------------ the screen

export function CheckScreen() {
  const s = useEd();
  const lanesRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Check wants the room: the inspector stays open, without changing
    // the remembered preference.
    setApp({ inspectorOpen: true });
    load(!ed().tl);
    setEd({ views: savedViews() });
    const un = onApiEvent((ev) => {
      if (ev.type === 'head') load();
    });
    let unTick: (() => void) | null = null;
    if (inApp) listen('player-tick', (e) => onTick(e.payload)).then((f) => (unTick = f));
    return () => {
      un.then((f) => f());
      unTick?.();
      videoRect(null);
    };
  }, []);
  useLayoutEffect(() => {
    const el = lanesRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth - HEAD));
    ro.observe(el);
    setWidth(el.clientWidth - HEAD);
    return () => ro.disconnect();
  }, []);
  const bodyRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = lanesRef.current;
    if (!el) return;
    const measure = () => setRoom(Math.max(0, el.clientHeight - (bodyRef.current?.offsetTop ?? 0)));
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    measure();
    return () => ro.disconnect();
  }, [!!s.tl, !!s.error]);
  const tl = s.tl;
  // Only the lanes ticked in the Tracks tab; a folded lane is a thin row.
  const show = showOf(s);
  const shownLanes = tl ? tl.lanes.filter((l) => laneMode(l, show) !== 'off') : [];
  const lay = s.layout;
  const rowsList = tl ? layoutRows(shownLanes, lay, 1, { heights: laneHeights(s), fit: s.fitLanes ? s.room : 0 }) : [];
  const alone = (l: Lane) => shownLanes.filter((x) => x.group === l.group).length === 1;
  /** Drag a lane's bottom edge. With Fit lanes on, the drag turns
   * it off and keeps every lane's current height, so only this one moves. */
  const startResize = (e: MouseEvent, row: Row) => {
    e.preventDefault();
    e.stopPropagation();
    if (ed().fitLanes) {
      const hs: Record<string, number> = {};
      for (const r of rowsList) if (r.kind === 'lane' && !r.collapsed) hs[r.id] = r.h;
      setLaneHeights(hs);
      setFitLanes(false);
    }
    const y0 = e.clientY;
    const h0 = row.h;
    const mv = (m: MouseEvent) => setLaneHeight(row.id, clampHeight(h0 + m.clientY - y0));
    const up = () => {
      window.removeEventListener('mousemove', mv);
      window.removeEventListener('mouseup', up);
    };
    window.addEventListener('mousemove', mv);
    window.addEventListener('mouseup', up);
  };
  /** Alt+wheel over a lane resizes it. */
  const onLaneWheel = (e: WheelEvent, row: Row) => {
    if (!e.altKey || row.collapsed) return;
    e.preventDefault();
    e.stopPropagation();
    if (ed().fitLanes) setFitLanes(false);
    setLaneHeight(row.id, clampHeight(row.h + (e.deltaY < 0 ? 12 : -12)));
  };
  // Ctrl+wheel zooms around the pointer; the wheel over the lane
  // bodies scrolls in time; Shift+wheel (or over the lane heads) scrolls
  // the lanes up and down.
  const onWheel = (e: WheelEvent) => {
    const el = lanesRef.current!;
    const x = e.clientX - el.getBoundingClientRect().left - HEAD;
    if (x < 0) return;
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      zoom(e.deltaY > 0 ? 1.25 : 0.8, xToT(s.view, x));
    } else if (e.altKey) {
      return;
    } else if (!e.shiftKey) {
      e.preventDefault();
      setView(wheelScroll(s.view, duration(), Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY));
    }
  };
  return (
    <div class="check">
      <CheckTools />
      <div class="check__row">
      <LeftColumn />
      <main class="content editor check__centre">
        <EditorSelBar />
        <div class="lanes" ref={lanesRef} aria-label="Timeline" onWheel={onWheel}>
          <Overview />
          <Ruler />
          {s.error && <div class="empty"><span class="h-title ink">The timeline can't open yet.</span><span>{s.error}</span><button class="df-btn" type="button" onClick={() => go('sync')}>Go to Sync</button></div>}
          {tl && tl.lanes.length > 0 && !shownLanes.length && <div class="empty"><span class="h-title ink">No lanes shown.</span><span>Choose lanes in the Tracks tab.</span></div>}
          {tl && !tl.lanes.length && <div class="empty"><span class="h-title ink">Nothing to edit yet.</span><span>Give a track the role Fit to reference and analyze it.</span><button class="df-btn" type="button" onClick={() => go('roles')}>Track roles</button></div>}
          <div class="lanes-body" ref={bodyRef} style={{ height: `${totalHeight(rowsList)}px` }}>
            {rowsList.map((row) => row.kind === 'group' ? (
              <div class="lanegroup__row" style={{ top: `${row.y}px`, height: `${row.h}px` }}><GroupHead row={row} lanes={tl!.lanes} /></div>
            ) : (
              <div class={`${row.collapsed ? 'df-lane df-lane--collapsed lane-abs' : 'df-lane lane-abs'}${isPreviewLane(row.lane, s) ? ' df-lane--preview' : ''}`} style={{ top: `${row.y}px`, height: `${row.h}px` }} role="group" aria-roledescription="lane"
                aria-label={`${row.lane!.name}${row.lane!.sub ? ' — ' + row.lane!.sub : ''}: ${laneRegions(row.id, s).filter((r) => regionShown(r, show)).length} regions; Tab to them, Enter to confirm`}
                onWheel={(e) => onLaneWheel(e, row)}>
                <LaneHead lane={row.lane!} row={row} alone={alone(row.lane!)} />
                <LaneBody lane={row.lane!} row={row} regs={laneRegions(row.id, s).filter((r) => regionShown(r, show))} />
                {!row.collapsed && <span class="lane-resize" title="Drag to resize the lane · double-click: default height" aria-hidden="true"
                  onMouseDown={(e) => startResize(e, row)} onDblClick={() => setLaneHeight(row.id, undefined)}></span>}
              </div>
            ))}
            {s.player.pos >= s.view.start && s.player.pos <= endOf(s.view) && <span class="df-playhead lanes-playhead" style={{ left: `${HEAD + tToX(s.view, s.player.pos)}px` }}></span>}
          </div>
        </div>
        <StatusBar />
        <BottomPanel />
      </main>
      <Inspector />
      </div>
      <Dialog />
      <SubsDialog />
      <AcceptAllDialog />
    </div>
  );
}

/** The bottom panel: Text, Subtitles, Match and Cues; closed, the
 * tab strip says how to open it; the top edge drags its height. */
function BottomPanel() {
  const s = useEd();
  const tabs: [NonNullable<EdState['bottom']>, string][] = [['text', 'Text'], ['subs', 'Subtitles'], ['match', 'Match'], ['cues', 'Cues']];
  const drag = (e: PointerEvent) => {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const y0 = e.clientY, h0 = s.bottom ? s.bottomH : 0;
    let moved = false;
    const mv = (m: PointerEvent) => {
      const h = Math.max(0, Math.min(window.innerHeight * 0.6, h0 + y0 - m.clientY));
      if (Math.abs(m.clientY - y0) > 3) moved = true;
      if (!moved) return;
      if (h < 80) setEd({ bottom: null });
      else setEd({ bottom: ed().bottom ?? 'text', bottomH: Math.max(120, h) });
    };
    const up = () => { el.removeEventListener('pointermove', mv); el.removeEventListener('pointerup', up); if (moved) { setSizes({ bottomH: ed().bottomH }); setBottom(ed().bottom); } };
    el.addEventListener('pointermove', mv);
    el.addEventListener('pointerup', up);
  };
  return (
    <section class={s.bottom ? 'bpanel' : 'bpanel bpanel--closed'} style={s.bottom ? { height: `${s.bottomH}px` } : undefined} aria-label="Bottom panel">
      <span class="bpanel__edge" title="Drag to resize; drag down to close" aria-hidden="true" onPointerDown={drag}></span>
      <div class="bpanel__tabs row" role="tablist">
        {tabs.map(([id, name]) => (
          <button type="button" role="tab" aria-selected={s.bottom === id} class={s.bottom === id ? 'btab on' : 'btab'} onClick={() => setBottom(s.bottom === id ? null : id)}>{name}</button>
        ))}
        <span class="sp"></span>
        {!s.bottom && <span class="df-caption">Panel closed — click a tab, or drag this edge up</span>}
        {s.bottom && <button class="tbtn tbtn--xs" type="button" aria-label="Close the panel" onClick={() => setBottom(null)}>×</button>}
      </div>
      {s.bottom && (
        <div class="bpanel__body">
          {s.bottom === 'text' && <TextPanel />}
          {s.bottom === 'cues' && <SubsPanel mode="cues" />}
          {s.bottom === 'subs' && <SubsTable />}
          {s.bottom === 'match' && <MatchPanel />}
        </div>
      )}
    </section>
  );
}

/** Check's shortcuts (the sheet); true when handled. */
export function checkKey(e: KeyboardEvent): boolean {
  const s = ed();
  if (s.dialog || s.subs.dialog || appState().dialogAccept) return false;
  if (e.key === 'F' && e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); setFitLanes(!s.fitLanes); return true; }
  if (e.key === 'F2' && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
    e.preventDefault();
    // A selected cue with text: edit its text in place; else the
    // chapter's name.
    const cue = s.subs.cue;
    const c = cue ? subsLane(cue.lane)?.cues?.find((x) => x.n === cue.n) : undefined;
    if (cue && c?.t) {
      const inTable = tableLaneIds(s.tl?.lanes ?? [], s.subsCols).includes(cue.lane);
      openCueText(cue.lane, cue.n, f2Place(s.bottom, inTable));
    } else renameChapter();
    return true;
  }
  const k = canonical(e.key);
  if (!k) return false;
  const r = region();
  // One step of the grid track: its audio frame, Alt its sample.
  const frame = frameNow(s) || 0.021;
  const sample = 1 / edCtx(s).rate;
  const handled = () => { e.preventDefault(); return true; };
  if (k === ' ' && e.shiftKey) { playContext(); return handled(); }
  if (k === ' ') { if (r || s.sel) playContext(); else togglePlay(); return handled(); }
  if (k === 'n' || k === 'N') { nextMoment(e.shiftKey); return handled(); }
  if ((k === 'Enter' || k === 'Escape') && subsKey(k)) return handled();
  if (k === 'Enter') { confirmCurrent(); return handled(); }
  if (k === 'Backspace') { decide('reject'); return handled(); }
  // Delete with a cue selected in a cue context (its panel shown): the
  // cue leaves the release; else the region is deleted.
  if (isDeleteKey(e) && s.subs.cue && cuePanelOn(s.subs.cue, s.bottom)) {
    const cue = s.subs.cue;
    if (subsLane(cue.lane)?.cues?.find((x) => x.n === cue.n)?.t) { void deleteCues(cue.lane, [cue.n]); return handled(); }
  }
  if (k === 'x' || k === 'X' || k === 'Delete') { edit('delete'); return handled(); }
  if (k === 'g' || k === 'G') { edit('silence'); return handled(); }
  if (k === 'f' || k === 'F') { edit('fill'); return handled(); }
  if (k === 'u' || k === 'U') { edit('mute'); return handled(); }
  if (k === 'k' || k === 'K') { edit('restore'); return handled(); }
  if (k === 's' || k === 'S') { edit('split'); return handled(); }
  if (k === 't' || k === 'T') { openSpeed(); return handled(); }
  // M = Move…, B = Marker.
  if (k === 'm' || k === 'M') { openMove(); return handled(); }
  if (k === 'b' || k === 'B') { setEd({ dialog: { kind: 'marker', values: { note: '' } } }); return handled(); }
  if (k === 'l' || k === 'L') { toggleLoop(); return handled(); }
  if (k === 'h' || k === 'H') { openSubDialog('shift'); return handled(); }
  if (k === 'c' || k === 'C') { setBottom(tabKey(s.bottom, 'cues')); return handled(); }
  const m = momentByKey(s.moment);
  if (/^[1-9]$/.test(k) && m) { pickNth(m, Number(k)); return handled(); }
  if (k === '2' && !(r?.key && r.fit && r.review != null)) { openSubDialog('two_point'); return handled(); }
  if (k === 'e' || k === 'E') { setListen(e.shiftKey ? 'split' : 'together'); return handled(); }
  if (k === 'a' || k === 'A') { abSwitch(); return handled(); }
  if (k === '+' || k === '=') { zoom(0.5); return handled(); }
  if (k === '-' || k === '_') { zoom(2); return handled(); }
  if (k === 'z' || k === 'Z') { zoomSel(); return handled(); }
  if (k === '0') { zoomFit(); return handled(); }
  if (k === ',' || k === '.') { stepVideoFrame(k === ',' ? -1 : 1); return handled(); }
  if (k === 'Home') {
    if (e.shiftKey && s.sel) select({ ...s.sel, a: 0 });
    seek(0); setView(toStart(s.view, duration())); return handled();
  }
  if (k === 'End') {
    if (e.shiftKey && s.sel) select({ ...s.sel, b: duration() });
    seek(Math.max(0, duration() - s.view.width * s.view.spp)); setView(toEnd(s.view, duration())); return handled();
  }
  if (k === 'ArrowLeft' || k === 'ArrowRight') {
    const dir = k === 'ArrowLeft' ? -1 : 1;
    const n = e.shiftKey ? 10 : 1;
    // Ctrl+←/→ moves the selected boundary or region start (an edit of the
    // dub); Shift: 10 frames, Alt: one sample.
    const t = arrowTarget({ ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey }, !!s.sel, !!r && (r.kind === 'boundary' || !!r.editable));
    if (t === 'boundary' && r) nudgeAt(r.start, dir * (e.altKey ? sample : n * frame), r.fit);
    else if ((t === 'a' || t === 'b') && s.sel) select({ ...s.sel, ...nudgeEdge(s.sel, t, dir, e.altKey ? sample : frame) });
    else if (t === 'playhead') seek(Math.max(0, s.player.pos + dir * (e.altKey ? sample : n * frame)));
    return handled();
  }
  if (/^[1-9]$/.test(k) && r?.key && r.fit && r.review != null) {
    // 1–9: preview that option of the selected review item.
    const it = appState().review?.items.find((i) => i.track === r.fit && i.key === r.key);
    const o = it ? reviewCard(it).options[Number(k) - 1] : undefined;
    if (it && o?.possible) {
      const ap = (it.options.find((x) => x.chosen) ?? it.options.find((x) => x.recommended))?.name ?? '';
      previewOption({ track: r.fit, key: r.key, item: r.review, applied: ap }, o.name);
    }
    return handled();
  }
  if (k === 'Escape') {
    // First Esc reverts an option preview, the next closes the
    // moment, then clears the selection.
    if (s.optPreview) revertPreview();
    else if (s.moment) closeMoment();
    else { select(null); selectRegion(null); }
    return handled();
  }
  return false;
}


export const _forSmoke = { ed, setEd, load, selectRegion, region, seek, appState };

/** Selects an item's region (or its time) in the editor state. */
export function showOnTimeline(regionId: string | undefined, a: number, b: number) {
  const r = ed().tl?.regions.find((x) => x.id === regionId);
  if (r) selectRegion(r, true);
  else {
    setEd({ region: null, sel: null });
    setView(zoomToT(ed().view, a, Math.max(b, a + 0.05)));
    seek(Math.max(0, a - 3));
  }
}

/** Enter: Confirm the opened (or selected) moment in the dubs ticked; a
 * selected moment row not yet open opens; else the selected region's
 * decision. */
export function confirmCurrent() {
  const s = ed();
  const m = momentByKey(s.moment);
  if (m) return confirmMoment(m);
  const sel = momentByKey(s.mSel);
  if (sel && !region()) return openMoment(sel);
  return decide('confirm');
}
