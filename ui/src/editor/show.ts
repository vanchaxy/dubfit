// What Check's timeline shows (the Tracks tab): view presets, saved views,
// per-lane choices and the layers drawn on the lanes. Pure, tested in show.test.ts.

import type { Lane, Region } from './model';

export type Preset = 'moment' | 'dubs' | 'one' | 'subs' | 'all' | 'custom';
/** A Result lane shown or not ("thin" is folding the lane on the
 * timeline; views saved with "thin" read as shown). */
export type ResMode = 'full' | 'off';
export type Layer = 'ghost' | 'match' | 'removed' | 'matched' | 'anchors' | 'edits' | 'ads' | 'credits' | 'notad' | 'open' | 'joins' | 'reencoded' | 'qc' | 'chapters';

export interface Show {
  /** A preset, Custom, or a saved view (`saved:<name>`). */
  preset: Preset | `saved:${string}`;
  /** Base (reference) and kept audio lanes. */
  base: Record<string, boolean>;
  /** Per fit: its Source lane. */
  src: Record<string, boolean>;
  /** Per fit: its Result lane ('thin' only in old saved
   * views: read as 'full'). */
  res: Record<string, ResMode | 'thin'>;
  /** Subtitle lanes. */
  subs: Record<string, boolean>;
  layers: Record<Layer, boolean>;
}

/** The Tracks tab's views. */
export const PRESETS: { id: Exclude<Preset, 'custom'>; name: string; tip: string }[] = [
  { id: 'moment', name: "This moment's dubs", tip: 'The base and the dubs of the moment opened, nothing else' },
  { id: 'dubs', name: 'All dubs', tip: 'Every base track and every result at full height' },
  { id: 'one', name: 'One dub + its source', tip: 'The base of the dub you work on, its source and its result' },
  { id: 'subs', name: 'Subtitles', tip: 'The base, the dub you work on and every subtitle track' },
  { id: 'all', name: 'Everything', tip: 'Every lane and every layer' },
];

/** The layers drawn on the lanes, in the Tracks tab's order. */
export const LAYERS: { id: Layer; name: string; note: string }[] = [
  { id: 'ghost', name: 'Ghost of the base', note: "the base's outline behind each result" },
  { id: 'match', name: 'Match colours', note: 'in a dub’s spectrogram: base orange, dub blue, both grey' },
  { id: 'removed', name: 'Removed audio ▾', note: 'what an edit took out; click to hear it' },
  { id: 'edits', name: 'Cuts, fills, mutes, silence', note: 'what changes the audio' },
  { id: 'ads', name: 'Ads to remove', note: 'muted or cut promos' },
  { id: 'credits', name: 'Allowed credits', note: 'neutral voice-over credits, kept' },
  { id: 'notad', name: 'Cleared, not an ad', note: 'candidates cleared' },
  { id: 'anchors', name: 'Match anchors', note: 'the points each sync was measured on' },
  { id: 'matched', name: 'Section offsets', note: 'late 2.79 s, speed' },
  { id: 'joins', name: 'Joins', note: 'clean / smoothed / click' },
  { id: 'reencoded', name: 'Re-encoded pieces', note: 'their own rows' },
  { id: 'qc', name: 'Last render’s checks', note: 'from the last render' },
  { id: 'open', name: 'Open decisions', note: 'numbered, need you' },
  { id: 'chapters', name: 'Chapters', note: 'on the ruler' },
];

const ALL_LAYERS = Object.fromEntries(LAYERS.map((l) => [l.id, true])) as Record<Layer, boolean>;
/** The defaults: match colours, anchors, credits, cleared, joins and re-encoded pieces off. */
const BASE_LAYERS: Record<Layer, boolean> = { ...ALL_LAYERS, match: false, anchors: false, credits: false, notad: false, joins: false, reencoded: false };

const fitsOf = (lanes: Lane[]) => [...new Set(lanes.filter((l) => l.fit && (l.kind === 'result' || l.kind === 'source')).map((l) => l.fit!))];

/** A preset's choices on these lanes. `focus` is the dub being worked on,
 * `refs` each fit's reference track, `moment` the dubs of the moment
 * opened (without one "This moment's dubs" shows the focus). */
export function presetShow(p: Exclude<Preset, 'custom'>, lanes: Lane[], focus: string | undefined, refs: Record<string, string>, moment: string[] = []): Show {
  const fits = fitsOf(lanes);
  const f = focus && fits.includes(focus) ? focus : fits[0];
  const inMoment = moment.filter((x) => fits.includes(x));
  const chosen = p === 'moment' ? (inMoment.length ? inMoment : f ? [f] : []) : p === 'one' || p === 'subs' ? (f ? [f] : []) : fits;
  const refLanes = new Set(chosen.map((x) => (refs[x] ? `ref:${refs[x]}` : '')).filter(Boolean));
  if (!refLanes.size) {
    const first = lanes.find((l) => l.kind === 'reference')?.id;
    if (first) refLanes.add(first);
  }
  const base: Record<string, boolean> = {}, src: Record<string, boolean> = {}, res: Record<string, ResMode> = {}, subs: Record<string, boolean> = {};
  for (const l of lanes) {
    if (l.kind === 'reference' || l.kind === 'kept') base[l.id] = p === 'all' || (l.kind === 'reference' && (p === 'dubs' || refLanes.has(l.id)));
    if (l.kind === 'subtitles') subs[l.id] = p === 'subs' || p === 'all';
  }
  for (const x of fits) {
    src[x] = p === 'all' || (p === 'one' && x === f);
    res[x] = chosen.includes(x) ? 'full' : 'off';
  }
  const layers: Record<Layer, boolean> = p === 'all' ? { ...ALL_LAYERS } : p === 'subs' ? { ...BASE_LAYERS, matched: false, ads: false } : { ...BASE_LAYERS };
  return { preset: p, base, src, res, subs, layers };
}

/** A result's choice: shown or not ('thin' from an old saved view is shown). */
const resOn = (s: Show, fit: string | undefined) => !!fit && (s.res[fit] === 'full' || s.res[fit] === 'thin');

/** Whether a lane is drawn: 'full' or 'off' (folding is the timeline's own). */
export function laneMode(l: Lane, s: Show): ResMode {
  switch (l.kind) {
    case 'reference': case 'kept': return s.base[l.id] ? 'full' : 'off';
    case 'source': return l.fit && s.src[l.fit] ? 'full' : 'off';
    case 'result': return resOn(s, l.fit) ? 'full' : 'off';
    case 'reencoded': return s.layers.reencoded && resOn(s, l.fit) ? 'full' : 'off';
    case 'subtitles': return s.subs[l.id] ? 'full' : 'off';
    case 'qc': return s.layers.qc ? 'full' : 'off';
    default: return 'full';
  }
}

/** The layer a region belongs to (null: always drawn). */
export function layerOf(r: Region): Layer | null {
  switch (r.kind) {
    case 'matched': case 'boundary': return 'matched';
    case 'cut': case 'fill': case 'mute': case 'silence': case 'speed': return 'edits';
    case 'ad': {
      const c = String(r.detail?.ad?.category ?? '');
      if (!c || c === 'not an ad') return 'notad';
      if (c === 'voice-over credits' && String(r.detail?.ad?.action ?? '') === 'keep') return 'credits';
      return 'ads';
    }
    case 'review': case 'sync': case 'subs_low': case 'sub_ad': return 'open';
    case 'join': return 'joins';
    case 'reencoded': return 'reencoded';
    case 'qc': return 'qc';
    default: return null;
  }
}

/** Open decisions show whenever "Open decisions" is on, whatever their kind. */
export function regionShown(r: Region, s: Show): boolean {
  if ((r.state === 'needs' || r.state === 'suggested') && s.layers.open) return true;
  const l = layerOf(r);
  return l === null || s.layers[l];
}

/** "Tracks · 9 of 37 shown": lanes drawn (full or thin) of every lane. */
export function countWords(lanes: Lane[], s: Show): string {
  const n = lanes.filter((l) => laneMode(l, s) !== 'off').length;
  return `${n} of ${lanes.length} shown`;
}

export function presetName(p: Show['preset']): string {
  if (p.startsWith('saved:')) return `Saved: ${p.slice(6)}`;
  return PRESETS.find((x) => x.id === p)?.name ?? 'Custom';
}

/** A change by hand makes the preset Custom. */
export function custom(s: Show, patch: Partial<Omit<Show, 'preset'>>): Show {
  return { ...s, ...patch, preset: 'custom' };
}

/** A saved view on lanes it may not know: lanes it doesn't name take the
 * `fallback`'s choice (new dubs, a renamed track). */
export function withDefaults(saved: Show, fallback: Show): Show {
  return {
    ...saved,
    base: { ...fallback.base, ...saved.base }, src: { ...fallback.src, ...saved.src }, res: noThin({ ...fallback.res, ...saved.res }), subs: { ...fallback.subs, ...saved.subs },
    layers: { ...fallback.layers, ...saved.layers },
  };
}

/** A view saved with "thin" results (an older app): those are shown. */
export function noThin(res: Show['res']): Record<string, ResMode> {
  return Object.fromEntries(Object.entries(res).map(([k, v]) => [k, v === 'off' ? 'off' : 'full']));
}

/** Saves the current choice under `name` (Save…, per project). */
export function saveView(views: Record<string, Show>, name: string, s: Show): Record<string, Show> {
  const n = name.trim();
  if (!n) return views;
  return { ...views, [n]: { ...s, preset: `saved:${n}` } };
}

/** What the lanes hide, under the lanes: "3 dubs hidden ·
 * subtitles hidden · source lanes off — Tracks tab to change". */
export function hiddenWords(lanes: Lane[], s: Show): string {
  const parts: string[] = [];
  const res = lanes.filter((l) => l.kind === 'result');
  const off = res.filter((l) => laneMode(l, s) === 'off').length;
  if (off) parts.push(`${off} ${off === 1 ? 'dub' : 'dubs'} hidden`);
  const subs = lanes.filter((l) => l.kind === 'subtitles');
  if (subs.length && subs.every((l) => laneMode(l, s) === 'off')) parts.push('subtitles hidden');
  const src = lanes.filter((l) => l.kind === 'source');
  if (src.length && src.every((l) => laneMode(l, s) === 'off')) parts.push('source lanes off');
  return parts.length ? `${parts.join(' · ')} — Tracks tab to change` : '';
}
