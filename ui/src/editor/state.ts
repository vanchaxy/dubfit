// The timeline editor's state and actions: the timeline from the core,
// the view, selection, mix and player state; every change goes through
// the core (edit_range, decision_set, …) and the timeline is re-read.

import { useEffect, useState } from 'preact/hooks';
import { invoke } from '@tauri-apps/api/core';
import { call, CallError, inApp } from '../bridge';
import { laneName, refresh as refreshApp, toast } from '../actions';
import { get as appGet, set as setApp } from '../store';
import { laneMode, presetShow, withDefaults, type Preset, type Show } from './show';
import { editTracks, playWindow, trackArgs } from '../check/scope';
import type { MomentFilter, MomentOrder } from '../check/moments';
import { selOutput } from './linkmap';
import type { ReviewList } from '../model';
import type { PitchAnswer } from './speedpitch';
import type { Lane, Preview, Region, Timeline } from './model';
import { frameSecs, gridLane } from './grid';
import type { Snap } from '../timefield';
import { isOpen, wire, type Action } from './regions';
import { clamp, fit, follow as followView, snap as snapT, zoomAt, zoomTo, type View } from './timemap';
import type { LayoutState } from './layout';
import { hearing, playable, soloChange, soloPress, type Listen } from './hearing';
import { chapterAt, chapterMoveWords } from '../muxextras';
import { stepFrame, type VFrame } from '../chapterframes';
import { resetZoom as noZoom, stepZoom, withView, type LaneView } from './view';
import { setHole } from './hole';
import { followedWords, shortAudio, SUBS_UI, type SubsUi } from './subwords';
import { confirmOption, onEscape, onOptionClick, onSelect, previewLane, withPreview, type OptionPreview, type PreviewTarget } from './preview';

export type SnapMode = 'audio' | 'video' | 'off';
export type { Listen } from './hearing';

/** `exact`: an edge was typed with Alt+Enter; edits on it go
 * to the core unsnapped. */
export interface Sel { a: number; b: number; lane: string; exact?: boolean }

export interface EdState {
  tl: Timeline | null;
  error: string | null;
  view: View;
  sel: Sel | null;
  region: string | null;
  snap: SnapMode;
  spectro: Set<string>;
  layout: LayoutState;
  mute: Set<string>;
  solo: Set<string>;
  /** The user chose lanes (M/S): no default solo of the result any more. */
  chosen: boolean;
  listen: Listen;
  abB: boolean;
  abWith: 'dub' | 'reference';
  follow: boolean;
  loop: boolean;
  /** `channels`: the output device's (1 = mono: Split plays as Together). */
  player: { pos: number; playing: boolean; meters: [number, number]; device: boolean; channels?: number };
  costs: Record<string, Preview>;
  more: boolean;
  dialog: null | { kind: 'speed' | 'gain' | 'slip' | 'marker' | 'goto'; values: Record<string, any> };
  /** `under`: the native video is below the page, seen through a hole. */
  video: { mode: 'mpv' | 'frames' | 'off'; reason?: string; src?: string; at?: number; under?: boolean };
  /** Per-lane view: vertical zoom, dB view, height. */
  lanes: Record<string, LaneView>;
  /** Fit lanes to window. */
  fitLanes: boolean;
  /** Height the lanes may fill (the lanes box minus the strips), px. */
  room: number;
  /** An option shown before it is confirmed. */
  optPreview: OptionPreview | null;
  /** The chapter mark selected on the ruler (its number), and one being renamed. */
  chapter: number | null;
  chapterName: { n: number; name: string } | null;
  /** The frame the last frame step landed on: its number and time for the video box. */
  frame: VFrame | null;
  /** Subtitles: selected cue, cue list, a hand edit before it is applied,
   * the video overlay, the subtitle dialogs. */
  subs: SubsUi;
  /** Lanes and layers chosen in the Tracks tab; null = the remembered choice, else All dubs. */
  show: Show | null;
  /** Without a moment open: edits on a Result apply to every dub at the same base time. */
  scopeAll: boolean;
  /** Sound in the dubs where every base is silent, and whether the banner was closed. */
  /** Lines selected in the Text panel that made the selection. */
  selLines: number | null;
  /** Check: the moment opened (its key), its dubs, the dubs
   * unticked in "Do it in" and the items decided apart from their
   * moment ("Keep it in one dub…"). */
  moment: string | null;
  momentTracks: string[];
  unticked: string[];
  apart: string[];
  /** The Moments tab's filter, dub, order and selected row. */
  mFilter: MomentFilter;
  mDub: string | null;
  mOrder: MomentOrder;
  mSel: string | null;
  /** The left column's tab and the bottom panel's tab (null = closed). */
  leftTab: 'moments' | 'tracks';
  bottom: 'text' | 'subs' | 'match' | 'cues' | null;
  /** Sizes dragged by the edges: the left column's width, the bottom panel's height. */
  leftW: number;
  bottomH: number;
  /** The subtitle track under the video: a lane id, 'none', or null = the default. */
  under: string | null;
  /** Saved views of the Tracks tab, per project. */
  views: Record<string, Show>;
  /** The lane under the pointer or the focused lane head: the grid's
   * lane when nothing is selected. */
  pointer: string | null;
  /** The dub the Match tab shows when picked there. */
  matchFit: string | null;
  /** The subtitle lanes the Subtitles tab compares. */
  subsCols: string[];
}

const pref = <T,>(k: string, d: T): T => {
  try {
    const v = localStorage.getItem('df.ed.' + k);
    return v === null ? d : (JSON.parse(v) as T);
  } catch {
    return d;
  }
};
const savePref = (k: string, v: unknown) => {
  try {
    localStorage.setItem('df.ed.' + k, JSON.stringify(v));
  } catch {
    /* storage unavailable */
  }
};

let st: EdState = {
  tl: null, error: null,
  view: { start: 0, spp: 1, width: 1000 },
  sel: null, region: null,
  snap: pref<SnapMode>('snap', 'audio'),
  spectro: new Set(),
  layout: { order: pref<string[]>('order', []), collapsed: new Set(pref<string[]>('collapsed', [])), expanded: new Set() },
  mute: new Set(), solo: new Set(), chosen: false,
  listen: 'normal', abB: false, abWith: 'dub',
  follow: true, loop: false,
  player: { pos: 0, playing: false, meters: [0, 0], device: true },
  costs: {}, more: false, dialog: null,
  video: { mode: 'off' },
  lanes: pref<Record<string, LaneView>>('lanes', {}),
  fitLanes: pref<boolean>('fit', true),
  room: 0,
  optPreview: null,
  chapter: null, chapterName: null, frame: null,
  subs: { ...SUBS_UI },
  show: null,
  scopeAll: false,
  selLines: null,
  moment: null, momentTracks: [], unticked: [], apart: [],
  mFilter: 'open', mDub: null, mOrder: 'time', mSel: null,
  leftTab: 'moments',
  bottom: pref<EdState['bottom']>('bottom', null),
  leftW: pref<number>('leftW', 300),
  bottomH: pref<number>('bottomH', 220),
  under: null,
  views: {},
  pointer: null,
  matchFit: null,
  subsCols: [],
};
const subs = new Set<() => void>();
export const ed = () => st;
export function setEd(p: Partial<EdState> | ((s: EdState) => Partial<EdState>)) {
  st = { ...st, ...(typeof p === 'function' ? p(st) : p) };
  subs.forEach((f) => f());
  followMix();
}
export function useEd(): EdState {
  const [, force] = useState(0);
  useEffect(() => {
    const f = () => force((n) => n + 1);
    subs.add(f);
    return () => {
      subs.delete(f);
    };
  }, []);
  return st;
}

export const duration = () => st.tl?.duration_secs || 1;
/** The lane whose audio frames are the grid: the selection's (or
 * the selected region's) lane, else the one under the pointer or focused,
 * else the first dub. */
export function gridLaneOf(s: EdState = st, lane?: string | null): Lane | undefined {
  const sel = lane ?? s.sel?.lane ?? s.tl?.regions.find((r) => r.id === s.region)?.lane ?? null;
  return gridLane({ lanes: s.tl?.lanes ?? [], sel, pointer: s.pointer });
}
/** The grid lane's audio frame in seconds (the timeline's one frame from an old core). */
export const frameNow = (s: EdState = st, lane?: string | null) => frameSecs(gridLaneOf(s, lane), s.tl?.frame_secs ?? 0);
/** The snap grid in seconds: video frames, else the audio frames of `lane` (default: the grid's lane). */
export const grid = (lane?: string | null) => (st.snap === 'off' ? 0 : st.snap === 'video' && st.tl?.video?.fps ? 1 / st.tl.video.fps : frameNow(st, lane));
export const snapT2 = (t: number, lane?: string | null) => snapT(t, grid(lane));
/** The time field's snap in Check: Snap's grid and its name;
 * null with Snap off. */
export function fieldSnap(lane?: string | null): Snap | null {
  const g = grid(lane);
  if (!(g > 0)) return null;
  return { grid: g, what: st.snap === 'video' && st.tl?.video?.fps ? 'video frame' : 'audio frame' };
}
export const setPointer = (id: string | null) => st.pointer !== id && setEd({ pointer: id });
export const region = (): Region | undefined => st.tl?.regions.find((r) => r.id === st.region);
/** The fitted track an edit applies to: the selection's lane, else the first fit. */
export function fitOf(lane?: string): string | undefined {
  const l = st.tl?.lanes.find((x) => x.id === lane);
  return l?.fit ?? st.tl?.lanes.find((x) => x.fit)?.fit;
}

async function safe<T>(f: () => Promise<T>): Promise<T | undefined> {
  try {
    return await f();
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
    return undefined;
  }
}

let poll: ReturnType<typeof setTimeout> | null = null;
/** What the player's lanes were loaded from: the project, the history
 * head and the lanes whose audio was ready. */
let playerKey = '';
const playerKeyOf = (tl: Timeline) => `${appGet().project ?? ''}|${tl.head}|${tl.lanes.filter((l) => l.audio === 'ready').map((l) => l.id).join(',')}`;

/** Re-reads the timeline (after every change and on history events). */
export async function load(first = false) {
  if (!inApp) return;
  try {
    const tl = await call<Timeline>('editor_timeline');
    const was = st.tl;
    // A change to the project ends a preview (it was built on the old edit list).
    if (was && was.head !== tl.head && st.optPreview) dropPreview();
    setEd((s) => ({
      tl,
      error: null,
      view: first || !was ? fit(s.view.width, tl.duration_secs) : clamp(s.view, tl.duration_secs),
      region: s.region && tl.regions.some((r) => r.id === s.region) ? s.region : s.region ? sameRegion(tl, s.region) : null,
    }));
    // The inspector words its options like the Review cards (review_items).
    if (first || !was || was.head !== tl.head) call<ReviewList>('review_items').then((review) => setApp({ review })).catch(() => null);
    if (poll) clearTimeout(poll);
    if (tl.preparing) poll = setTimeout(() => load(), 1500);
    // The player reloads whenever its lanes would differ: another
    // project, an edit (the result's edit list), or a lane whose audio
    // became ready, also while others are still being prepared.
    const key = playerKeyOf(tl);
    if (key !== playerKey) {
      playerKey = key;
      await call('app_player', { cmd: 'load', duration: tl.duration_secs, mix: mixNow() }).catch(() => null);
    }
    if (first && tl.video) openVideo();
  } catch (e) {
    setEd({ error: e instanceof CallError ? e.message : String(e) });
  }
}

/** After an edit a region's id changes with its range: keep the one at the same place. */
function sameRegion(tl: Timeline, old: string): string | null {
  const prev = st.tl?.regions.find((r) => r.id === old);
  if (!prev) return null;
  const c = tl.regions.find((r) => r.lane === prev.lane && r.kind === prev.kind && Math.abs(r.start - prev.start) < 2);
  return c?.id ?? null;
}

// ------------------------------------------------------------ view

export function setWidth(w: number) {
  if (Math.abs(w - st.view.width) < 1) return;
  setEd((s) => ({ view: s.tl ? clamp({ ...s.view, width: w, spp: s.view.spp * (s.view.width / w) }, duration()) : { ...s.view, width: w } }));
}
export const setView = (v: View) => setEd({ view: clamp(v, duration()) });
export const zoom = (f: number, at?: number) => setView(zoomAt(st.view, f, at ?? (st.player.pos >= st.view.start && st.player.pos <= st.view.start + st.view.width * st.view.spp ? st.player.pos : st.view.start + (st.view.width * st.view.spp) / 2), duration()));
export const zoomFit = () => setView(fit(st.view.width, duration()));
export function zoomSel() {
  const r = region();
  const a = st.sel?.a ?? r?.start;
  const b = st.sel?.b ?? r?.end;
  if (a !== undefined && b !== undefined) setView(zoomTo(st.view, a, Math.max(b, a + 0.05), duration(), 0.5));
}

export function setSnap(m: SnapMode) {
  savePref('snap', m);
  setEd({ snap: m });
}

export function toggleCollapse(id: string, collapsedByDefault: boolean) {
  setEd((s) => {
    const c = new Set(s.layout.collapsed);
    const x = new Set(s.layout.expanded);
    if (collapsedByDefault) {
      if (x.has(id)) x.delete(id);
      else x.add(id);
    } else if (c.has(id)) c.delete(id);
    else c.add(id);
    savePref('collapsed', [...c]);
    return { layout: { ...s.layout, collapsed: c, expanded: x } };
  });
}
export function setOrder(order: string[]) {
  savePref('order', order);
  setEd((s) => ({ layout: { ...s.layout, order } }));
}

// ------------------------------------------------------------ lane view

function setLanes(lanes: Record<string, LaneView>) {
  savePref('lanes', lanes);
  setEd({ lanes });
}
/** A lane's vertical zoom (view only; the audio never changes). */
export const setLaneZoom = (id: string, zoom: number) => setLanes(withView(st.lanes, id, { zoom }));
export const stepLaneZoom = (id: string, dir: number) => setLaneZoom(id, stepZoom(st.lanes[id]?.zoom ?? 1, dir));
/** Lin / dB / spectrogram for a lane. */
export function setLaneLook(id: string, look: 'lin' | 'db' | 'spec') {
  setLanes(withView(st.lanes, id, { db: look === 'db' }));
  const n = new Set(st.spectro);
  if (look === 'spec') n.add(id);
  else n.delete(id);
  setEd({ spectro: n });
}
export const setLaneHeight = (id: string, h: number | undefined) => setLanes(withView(st.lanes, id, { h }));
/** Heights of several lanes at once (when a drag turns Fit lanes off). */
export function setLaneHeights(hs: Record<string, number>) {
  let l = st.lanes;
  for (const [id, h] of Object.entries(hs)) l = withView(l, id, { h });
  setLanes(l);
}
export const resetVerticalZoom = () => setLanes(noZoom(st.lanes));
export function setFitLanes(on: boolean) {
  savePref('fit', on);
  setEd({ fitLanes: on });
}
export const setRoom = (h: number) => Math.abs(h - st.room) >= 1 && setEd({ room: h });
/** Hand-set lane heights, for the layout. */
export function laneHeights(s: EdState = st): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [id, v] of Object.entries(s.lanes)) if (v.h) out[id] = v.h;
  return out;
}

// ------------------------------------------------------------ selection

export function select(sel: Sel | null) {
  // A range off the subtitle lanes ends the cue panel.
  const onSubs = !!sel && st.tl?.lanes.some((l) => l.id === sel.lane && l.kind === 'subtitles');
  setEd((s) => ({ sel, region: null, selLines: null, ...(onSubs || !s.subs.cue ? {} : { subs: { ...s.subs, cue: null } }) }));
  previewSoon();
}

export function selectRegion(r: Region | null, zoomIn = false) {
  if (!r) {
    setEd({ region: null });
    previewFollowsSelection(null);
    return;
  }
  previewFollowsSelection(r.fit && r.key ? { track: r.fit, key: r.key, item: r.review ?? -1, applied: '' } : null);
  const z = zoomIn ? zoomTo(st.view, r.start, Math.max(r.end, r.start + 0.05), duration()) : st.view;
  // A region brings the decision panel back in place of a cue's.
  setEd((s) => ({ region: r.id, sel: r.end > r.start ? { a: r.start, b: r.end, lane: r.lane } : null, view: z, subs: { ...s.subs, cue: null } }));
  seek(Math.max(0, r.start - 2));
  previewSoon();
}

/** Confirm / reject / reset the selected decision (Enter / Backspace). */
/** `advance`: after Confirm, select the next open decision (the buttons and
 * Enter); picking an option in the inspector stays on this one. */
export async function decide(a: Action, advance = true) {
  const r = region();
  if (!r?.key || !r.fit) {
    toast('Select a decision first (N walks them in time order).', true);
    return;
  }
  const p = st.optPreview;
  if (a === 'confirm' && p && p.track === r.fit && p.key === r.key) {
    // Confirm applies the option previewed, one history change.
    const o = await confirmPreview(p, p.option);
    if (o === undefined) return;
  } else {
    const state = wire(a);
    if (!state) return;
    const out = await safe(() => call('decision_set', { track: r.fit, key: r.key, state }));
    if (out === undefined) return;
  }
  await load();
  await refreshApp();
  if (a === 'confirm' && advance) {
    // The next one is offered.
    const open = st.tl?.regions.filter((x) => isOpen(x.state) && x.start > r.start).sort((x, y) => x.start - y.start)[0];
    if (open) selectRegion(open, true);
  }
}

// ------------------------------------------------------------ edits

export const EDIT_TOOLS = ['delete', 'silence', 'fill', 'mute', 'restore', 'split'] as const;
const RANGE_ACTIONS = ['delete', 'silence', 'fill', 'mute', 'restore', 'speed'];

/** The dubs an edit acts on: the open moment's dubs ticked in
 * "Do it in" when the selection is on one of them, every dub for "All
 * dubs, same base time", else the selection's dub. */
export function editFits(s: EdState = st): string[] {
  const lane = s.sel?.lane ?? s.tl?.regions.find((r) => r.id === s.region)?.lane;
  const l = s.tl?.lanes.find((x) => x.id === lane);
  const selFit = l?.fit ?? (l ? undefined : fitOf(lane));
  const all = [...new Set((s.tl?.lanes ?? []).filter((x) => x.kind === 'result' && x.fit).map((x) => x.fit!))];
  if (l?.kind === 'source') return selFit ? [selFit] : [];
  return editTracks({ selFit: selFit ?? (s.moment ? undefined : fitOf(lane)), moment: s.momentTracks, unticked: s.unticked, all, scopeAll: s.scopeAll });
}

function editArgs(action: string, extra: Record<string, unknown> = {}) {
  const s = st.sel;
  const pos = st.player.pos;
  const range = RANGE_ACTIONS.includes(action);
  const several = RANGE_ACTIONS.includes(action) && action !== 'speed';
  const fits = editFits();
  return {
    ...(several ? trackArgs(fits) : { track: fits[0] ?? fitOf(s?.lane) }),
    action,
    start: range ? s?.a : action === 'split' ? snapT2(pos) : s?.a ?? region()?.start ?? pos,
    end: range ? s?.b : undefined,
    snap: st.snap !== 'off' && !s?.exact,
    ...extra,
  };
}

let previewTimer: ReturnType<typeof setTimeout> | null = null;
/** The inline cost of every edit tool for the current selection. */
export function previewSoon() {
  if (previewTimer) clearTimeout(previewTimer);
  previewTimer = setTimeout(async () => {
    const costs: Record<string, Preview> = {};
    for (const a of EDIT_TOOLS) {
      const args = editArgs(a);
      if (args.start === undefined || (a !== 'split' && args.end === undefined) || (!('track' in args && args.track) && !('tracks' in args && args.tracks))) continue;
      const p = await call<Preview>('edit_preview', args).catch(() => null);
      if (p) costs[a] = p;
    }
    setEd({ costs });
  }, 250);
}

/** The dub being worked on: the app's selected track when it is a fit,
 * else the first fit. */
export function focusFit(): string | undefined {
  const sel = appGet().selected;
  const fits = (st.tl?.lanes ?? []).filter((l) => l.kind === 'result' && l.fit).map((l) => l.fit!);
  return sel && fits.includes(sel) ? sel : fits[0];
}

const showKey = () => `show:${appGet().project ?? ''}`;

/** The lanes and layers shown: the project's remembered choice,
 * else the Sync check preset for the dub worked on. */
export function showOf(s: EdState = st): Show {
  const lanes = s.tl?.lanes ?? [];
  if (s.show) return s.show;
  const saved = pref<Show | null>(showKey(), null);
  const base = presetShow('dubs', lanes, focusFit(), refsOf(), s.momentTracks);
  // Lanes the saved choice doesn't know take the preset's choice.
  return saved && saved.layers ? withDefaults(saved, base) : base;
}

const refsOf = () => Object.fromEntries((appGet().summary?.tracks ?? []).filter((t) => t.reference_track).map((t) => [t.track, t.reference_track!]));

const viewsKey = () => `views:${appGet().project ?? ''}`;
/** The saved views of this project. */
export function savedViews(): Record<string, Show> {
  return pref<Record<string, Show>>(viewsKey(), {});
}
export function setSavedViews(v: Record<string, Show>) {
  savePref(viewsKey(), v);
  setEd({ views: v });
}
/** Recalls a saved view on today's lanes. */
export function applySaved(name: string) {
  const v = savedViews()[name];
  if (!v) return;
  setShow(withDefaults(v, presetShow('dubs', st.tl?.lanes ?? [], focusFit(), refsOf(), st.momentTracks)));
}

const underKey = () => `under:${appGet().project ?? ''}`;
/** The subtitle track under the video, remembered per project. */
export function underChoice(): string | null {
  return st.under ?? pref<string | null>(underKey(), null);
}
export function setUnder(v: string | null) {
  savePref(underKey(), v);
  setEd({ under: v });
}

/** The bottom panel's tab (null closes it), remembered. */
export function setBottom(b: EdState['bottom']) {
  savePref('bottom', b);
  setEd({ bottom: b });
}
export function setSizes(p: { leftW?: number; bottomH?: number }) {
  if (p.leftW !== undefined) savePref('leftW', p.leftW);
  if (p.bottomH !== undefined) savePref('bottomH', p.bottomH);
  setEd(p);
}

export function setShow(show: Show) {
  setEd({ show });
  savePref(showKey(), show);
}

export function applyPreset(p: Exclude<Preset, 'custom'>) {
  setShow(presetShow(p, st.tl?.lanes ?? [], focusFit(), refsOf(), st.momentTracks));
}

/** An edit tool on the selection: in every dub it acts on, one
 * history node (`edit_range` with `tracks`). A selection on a
 * Source lane is mapped to output time first. */
export async function edit(action: string, extra: Record<string, unknown> = {}) {
  const lane = st.tl?.lanes.find((l) => l.id === st.sel?.lane);
  let args: Record<string, any> = editArgs(action, extra);
  if (st.sel && lane?.kind === 'source' && RANGE_ACTIONS.includes(action)) {
    const outs = selOutput(lane, st.sel.a, st.sel.b, st.tl?.maps ?? {});
    if (outs.length === 1) args = { ...args, start: outs[0].a, end: outs[0].b };
  }
  if (!args.track && !args.tracks) return toast('No dub to edit: tick one in "Do it in", or select on a dub\'s lane.', true);
  if (args.start === undefined || (RANGE_ACTIONS.includes(action) && args.end === undefined)) {
    return toast('Select a range on a lane first (drag on the waveform).', true);
  }
  const r = await safe(() => call<{ label: string; subtitles?: { track: string; moved: number; cut: number[] }[]; skipped?: { name: string; reason: string }[] }>('edit_range', args));
  if (r) {
    const audio = st.tl?.lanes.find((l) => l.kind === 'result' && l.fit === args.track)?.name ?? 'the audio';
    const skipped = (r.skipped ?? []).map((x) => `not in ${x.name}: ${x.reason}`).join('; ');
    toast(`${followedWords(r.subtitles, shortAudio(audio)) ?? r.label}${skipped ? ` — ${skipped}` : ''}`);
    await load();
    await refreshApp();
    previewSoon();
  }
}

/** The pitch of the selection for the Speed / tempo dialog (the
 * dub against its base for a speed change by the dialog's ratio); null
 * with the reason in words when it can't be measured. Records nothing. */
export async function speedPitch(extra: Record<string, unknown>): Promise<{ ok: true; r: SpeedPitchResult } | { ok: false; why: string }> {
  const lane = st.tl?.lanes.find((l) => l.id === st.sel?.lane);
  let args: Record<string, any> = editArgs('speed', extra);
  if (st.sel && lane?.kind === 'source') {
    const outs = selOutput(lane, st.sel.a, st.sel.b, st.tl?.maps ?? {});
    if (outs.length === 1) args = { ...args, start: outs[0].a, end: outs[0].b };
  }
  if (!args.track) return { ok: false, why: 'Select a range on a dub’s lane to measure its pitch' };
  if (args.start === undefined || args.end === undefined) return { ok: false, why: 'Select a range on a lane first' };
  delete args.action;
  try {
    return { ok: true, r: await call<SpeedPitchResult>('speed_pitch', args) };
  } catch (e) {
    return { ok: false, why: e instanceof CallError ? e.message : String(e) };
  }
}

/** What `speed_pitch` returns. */
export type SpeedPitchResult = PitchAnswer & { ratio: number; aligned_by: string };

/** Removes the cut at output second `at` (`uncut`) or gives it a
 * new length (`cut_length`, whole frames of each dub), in one or several
 * dubs as one history node. Returns the refusal in words, else null. */
export async function cutEdit(action: 'uncut' | 'cut_length', at: number, tracks: string[], length?: number): Promise<string | null> {
  if (!tracks.length) return 'No dub to change';
  const args: Record<string, unknown> = { ...(tracks.length > 1 ? { tracks } : { track: tracks[0] }), action, start: at, snap: true };
  if (length !== undefined) args.length = length;
  try {
    const r = await call<{ label: string; skipped?: { name: string; reason: string }[] }>('edit_range', args);
    const skipped = (r.skipped ?? []).map((x) => `not in ${x.name}: ${x.reason}`).join('; ');
    toast(`${r.label}${skipped ? ` — ${skipped}` : ''}`);
    await load();
    await refreshApp();
    return null;
  } catch (e) {
    const m = e instanceof CallError ? e.message : String(e);
    toast(m, true);
    return m;
  }
}

/** Moves a region edge / boundary at `at` by `delta` seconds. */
export async function nudgeAt(at: number, delta: number, track?: string, exact = false) {
  const r = await safe(() => call<{ label: string }>('edit_range', { track: track ?? fitOf(st.sel?.lane), action: 'nudge', start: at, delta, snap: st.snap !== 'off' && !exact }));
  if (r) {
    await load();
    await refreshApp();
  }
}

/** Ctrl+M: a chapter at the playhead, snapped to a scene start, else an I-frame. */
export async function addChapter() {
  const r = await safe(() => call<any>('mux_chapters_edit', { op: 'add', at: st.player.pos, snap: 'auto' }));
  if (r) toast(`${r.done ?? 'Chapter added'} — name it on Mux (Cover · Chapters · Tags · Fonts)`);
  await load();
}

/** A chapter mark dragged on the ruler: one `set` call (one undo step), snapped like the Mux time field; `scene` from the frame strip. */
export async function moveChapter(n: number, at: number, snap: 'auto' | 'scene' = 'auto') {
  const r = await safe(() => call<any>('mux_chapters_edit', { op: 'set', n, at, snap }));
  if (r) {
    // The moved chapter: the one now nearest the drop (the list is kept in time order).
    const c = ((r.chapter_list ?? []) as { n: number; start: number; note?: string | null }[])
      .reduce<{ n: number; start: number; note?: string | null } | null>((b, x) => (!b || Math.abs(x.start - at) < Math.abs(b.start - at) ? x : b), null);
    toast(chapterMoveWords(r.done ?? `Chapter ${n} moved`, c?.note));
    setEd({ chapter: c?.n ?? n });
  }
  await load();
}

/** F2: rename the selected chapter, or the one the playhead is in. */
export function renameChapter() {
  const list = st.tl?.chapters ?? [];
  const n = st.chapter ?? chapterAt(list, st.player.pos);
  if (!n || !list[n - 1]) {
    toast('No chapter to rename: add one with Ctrl+M');
    return;
  }
  setEd({ chapter: n, chapterName: { n, name: list[n - 1].name } });
}

export async function saveChapterName(n: number, name: string) {
  setEd({ chapterName: null });
  const r = await safe(() => call<any>('mux_chapters_edit', { op: 'set', n, name }));
  if (r) toast(r.done ?? `Chapter ${n} renamed`);
  await load();
}

export async function addMarker(note: string) {
  await safe(() => call('marker_add', { t: st.player.pos, note }));
  await load();
}

// ------------------------------------------------------------ playback

/** What plays now (one source for the player's mix and the "Hearing:" words). */
export function hearingNow(s: EdState = st) {
  const r = s.region ? s.tl?.regions.find((x) => x.id === s.region) : undefined;
  const p = s.optPreview;
  const fit = p?.track ?? fitOf(r?.lane ?? s.sel?.lane);
  const show = showOf(s);
  return hearing(s.tl?.lanes ?? [], { ...s, name: laneName, mono: s.player.channels === 1 }, fit, p ? previewLane(p.track) : null, (l) => laneMode(l, show) !== 'off');
}

/** The timeline's regions of one lane, with an option preview drawn in. */
export function laneRegions(id: string, s: EdState = st): (Region & { preview?: boolean })[] {
  return withPreview(s.tl?.regions ?? [], s.optPreview).filter((r) => r.lane === id);
}

// ------------------------------------------------------------ option preview

async function reloadPlayer(extra = 0) {
  const d = Math.max(st.tl?.duration_secs ?? 0, extra) || undefined;
  await call('app_player', { cmd: 'load', duration: d, mix: mixNow() }).catch(() => null);
}

/** Forgets a preview here and in the core (no project change). */
function dropPreview() {
  const p = st.optPreview;
  if (!p) return;
  setEd({ optPreview: null });
  call('app_review_preview', { track: p.track, item: p.item, option: null }).catch(() => null);
}

/** Clicking an option: previews it (the Result lane redrawn dashed, the
 * player plays it); the applied option reverts the preview. */
export async function previewOption(t: PreviewTarget, option: string) {
  const step = onOptionClick(st.optPreview, t, option);
  if (step.kind === 'none') return;
  if (step.kind === 'clear') return revertPreview();
  const r = await safe(() => call<{ regions: Region[]; cost?: string; duration_secs?: number }>('app_review_preview', { track: t.track, item: t.item, option: step.option }));
  if (!r) return;
  setEd({ optPreview: { ...t, option: step.option, regions: r.regions ?? [], cost: r.cost } });
  await reloadPlayer(r.duration_secs ?? 0);
}

/** Esc / the applied option: back to what is applied. */
export async function revertPreview() {
  if (onEscape(st.optPreview).kind === 'none') return false;
  dropPreview();
  await reloadPlayer();
  return true;
}

/** Another decision selected: a preview of a different one is reverted. */
export function previewFollowsSelection(t: PreviewTarget | null) {
  if (onSelect(st.optPreview, t).kind === 'clear') revertPreview();
}

/** Confirm: applies the previewed option (else `fallback`) as one history
 * change; the preview ends. Returns the option applied, or undefined. */
export async function confirmPreview(t: PreviewTarget, fallback: string): Promise<string | undefined> {
  const option = confirmOption(st.optPreview, t, fallback);
  const r = await safe(() => call('review_accept', { track: t.track, item: t.item, option }));
  if (r === undefined) return undefined;
  dropPreview();
  return option;
}

function mixArgs() {
  return hearingNow().mix;
}

/** The mix the player has now (JSON), as last sent. */
let pushed = '';
/** The mix for the player, remembered as sent. */
function mixNow() {
  const m = mixArgs();
  pushed = JSON.stringify(m);
  return m;
}

export async function pushMix() {
  await call('app_player', { cmd: 'mix', ...mixNow() }).catch(() => null);
}

/** What the mix depends on; unchanged, nothing is recomputed. */
let mixDeps: unknown[] = [];
/** Whatever changes what is heard (a selection in another dub moves the
 * default solo, a view hides a lane, a moment opens) reaches the player at
 * once, so the "Hearing:" words are always what plays. A one-off mix
 * (Base, then each dub; the removed audio) stays until it ends. */
function followMix() {
  if (!inApp || !playerKey) return;
  const d = [st.tl, st.region, st.sel, st.optPreview, st.mute, st.solo, st.listen, st.abB, st.abWith, st.chosen, st.show, st.momentTracks, st.player.channels === 1];
  if (d.length === mixDeps.length && d.every((x, i) => x === mixDeps[i])) return;
  mixDeps = d;
  if (JSON.stringify(mixArgs()) !== pushed) pushMix();
}

/** M toggles one lane; S is exclusive, Ctrl+click adds (`soloChange`). */
export function toggleMS(id: string, which: 'mute' | 'solo', add = false) {
  setEd((s) => {
    if (which === 'mute') {
      const n = new Set(s.mute);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      // The default solo of the result, shown pressed, stays: M on it
      // silences it, M on another lane changes nothing heard.
      const imp = hearingNow(s).implicitSolo;
      return { mute: n, chosen: true, ...(imp ? { solo: new Set([imp]) } : {}) } as Partial<EdState>;
    }
    // S while Together or A/B plays ends that mode: the lane plays alone.
    if (s.listen !== 'normal') return { ...soloPress(s, id, add), chosen: true } as Partial<EdState>;
    // The default solo of the result is shown pressed: pressing it makes
    // the choice explicit (off = every lane plays).
    if (hearingNow(s).implicitSolo === id) return { chosen: true } as Partial<EdState>;
    return { solo: soloChange(s.solo, id, add), chosen: true } as Partial<EdState>;
  });
  pushMix();
}

export async function seek(t: number) {
  setEd((s) => ({ player: { ...s.player, pos: t } }));
  await call('app_player', { cmd: 'seek', t }).catch(() => null);
}

export async function togglePlay() {
  await call('app_player', { cmd: st.player.playing ? 'pause' : 'play' }).catch(() => null);
}

/** Space: the selected region (or selection) with 2 s around it; else play/pause. */
export async function playContext() {
  if (st.player.playing) return togglePlay();
  const r = region();
  const a = st.sel?.a ?? r?.start;
  const b = st.sel?.b ?? r?.end;
  if (a === undefined || b === undefined) return togglePlay();
  await pushMix();
  const w = playWindow(a, b, st.tl?.duration_secs);
  await call('app_player', { cmd: 'play', from: w.from, to: w.to }).catch(() => null);
}

/** Plays `lanes` one after another over `[a, b]`, each alone ("Base, then
 * each dub"; a removed piece on its Source lane). The mix
 * goes back to what it was after. A new call stops the one before. */
let seqToken = 0;
export async function playSequence(lanes: string[], a: number, b: number) {
  const my = ++seqToken;
  const all = playable(st.tl?.lanes ?? []).map((l) => l.id);
  for (const id of lanes) {
    if (my !== seqToken) return;
    if (!all.includes(id)) continue;
    await call('app_player', { cmd: 'mix', lanes: all.map((x) => ({ id: x, mute: x !== id, solo: x === id })), mode: 'normal' }).catch(() => null);
    await call('app_player', { cmd: 'play', from: a, to: b }).catch(() => null);
    await new Promise((res) => setTimeout(res, Math.max(200, (b - a) * 1000 + 150)));
  }
  if (my === seqToken) await pushMix();
}

export async function setListen(l: Listen) {
  setEd((s) => ({ listen: s.listen === l && l !== 'normal' ? 'normal' : l, abB: false }));
  await pushMix();
}

/** A: toggles A/B, then switches A ⇄ B at the same moment. */
export async function abSwitch() {
  if (st.listen !== 'ab') setEd({ listen: 'ab', abB: false });
  else setEd((s) => ({ abB: !s.abB }));
  await pushMix();
}

export async function toggleLoop() {
  const on = !st.loop;
  setEd({ loop: on });
  const a = st.sel?.a ?? region()?.start;
  const b = st.sel?.b ?? region()?.end;
  await call('app_player', on && a !== undefined && b !== undefined ? { cmd: 'loop', a, b } : { cmd: 'loop' }).catch(() => null);
}

/** A player-tick event. */
export function onTick(p: any) {
  const pos = Number(p.pos ?? 0);
  setEd((s) => ({
    player: { pos, playing: !!p.playing, meters: (p.meters ?? [0, 0]) as [number, number], device: p.device !== false, channels: typeof p.channels === 'number' ? p.channels : undefined },
    view: s.follow && p.playing ? followView(s.view, pos, duration()) : s.view,
  }));
  if (!p.playing && st.video.mode === 'frames') frameSoon(pos);
}

// ------------------------------------------------------------ frames

/** The base video's frame timestamps around the playhead (from `video_frames`). */
let frameList: VFrame[] = [];

/** `,` / `.`: one video frame back or forward, on the frame's own timestamp. */
export async function stepVideoFrame(dir: -1 | 1) {
  const v = st.tl?.video;
  if (!v) {
    toast('No base video to step through', true);
    return;
  }
  if (st.player.playing) await call('app_player', { cmd: 'pause' }).catch(() => null);
  const delay = v.delay_secs ?? 0;
  const vt = st.player.pos + delay;
  let f = stepFrame(frameList, vt, dir);
  if (!f) {
    const r = await safe(() => call<{ frames: VFrame[] }>('video_frames', { t: vt, before: 48, after: 48 }));
    if (!r) return;
    frameList = r.frames;
    f = stepFrame(frameList, vt, dir);
  }
  if (!f) return;
  setEd({ frame: f });
  await seek(Math.max(0, f.t - delay));
}

// ------------------------------------------------------------ video

let frameTimer: ReturnType<typeof setTimeout> | null = null;
function frameSoon(t: number) {
  if (st.video.at !== undefined && Math.abs(st.video.at - t) < 0.02) return;
  if (frameTimer) clearTimeout(frameTimer);
  frameTimer = setTimeout(async () => {
    const r = await call<{ src: string }>('app_video_frame', { t, width: 480 }).catch(() => null);
    if (r) setEd((s) => ({ video: { ...s.video, src: r.src, at: t } }));
  }, 120);
}

export async function openVideo() {
  const v = st.tl?.video;
  frameList = [];
  if (!v || !inApp) return;
  const r = (await invoke('video_open', { path: v.path, delay: v.delay_secs }).catch((e) => ({ mode: 'frames', reason: String(e) }))) as { mode: 'mpv' | 'frames'; reason?: string; under?: boolean };
  setHole(null, null);
  setEd({ video: { mode: r.mode, reason: r.reason, under: r.mode === 'mpv' && !!r.under } });
  if (r.mode === 'frames') frameSoon(st.player.pos);
}

/** The placeholder's rectangle → the docked player window. */
export async function videoRect(r: DOMRect | null, el: HTMLElement | null = null) {
  if (!inApp || st.video.mode !== 'mpv') return;
  if (st.video.under) setHole(r ? el : null, r);
  await invoke('video_rect', { x: r?.x ?? 0, y: r?.y ?? 0, width: r?.width ?? 0, height: r?.height ?? 0, visible: !!r && r.width > 0 }).catch(() => null);
}

export { snapT, savePref };
