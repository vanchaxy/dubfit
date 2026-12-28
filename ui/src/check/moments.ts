// Check's Moments tab: every decision of every dub in base
// time, where the same decision in several dubs is one moment (same kind
// and template, starts within 5 s, one item per dub) and a decision of one
// dub is a moment of its own. Pure, tested in moments.test.ts.

import type { ReviewItem } from '../model';
import type { Budget, Region } from '../editor/model';
import { lengthOf, NEAR_SECS, DIFFERS } from '../reviewgroups';
import { layerOf } from '../editor/show';
import { at, reviewCard, secs } from '../words';
import { shortDub } from './dubname';

export type MomentState = 'open' | 'changed' | 'done' | 'note';
export type MomentFilter = 'open' | 'all' | 'every';
export type MomentOrder = 'time' | 'dub';

export interface MomentMember { it: ReviewItem; secs: number; differs: boolean }

export interface Moment {
  /** Stable key: the first member's track and key. */
  key: string;
  /** Number in time order over every moment (the same in every filter). */
  n: number;
  kind: string;
  template: string;
  start: number;
  end: number;
  /** A whole-track decision ("Final sync: listen through"). */
  whole: boolean;
  members: MomentMember[];
  state: MomentState;
}

const isOpen = (i: ReviewItem) => i.counts && (i.state === 'suggested' || i.state === 'needs');
/** Ad and promo removals (the original bed or a fill over a dub's own
 * promo) are each dub's own decision with its own level and fades: never
 * shared, even at the same time. */
export const NEVER_SHARED = new Set(['fill', 'mute', 'promo_replaced', 'promo_over_content', 'promo_over_dialogue', 'fundraising', 'long_credits', 'ad_cut']);
/** Subtitle findings belong to a subtitle track, not a dub: never grouped. */
const groupable = (i: ReviewItem) => !i.template.startsWith('subtitle_') && i.kind !== 'ad' && !NEVER_SHARED.has(i.template);
/** Very different lengths are different decisions (a 61 s fill and a
 * 0.36 s one): never one moment. Up to 3× (or 1 s apart) they group and
 * the odd one is marked "differs". */
export function similarLength(a: ReviewItem, b: ReviewItem): boolean {
  const x = lengthOf(a), y = lengthOf(b);
  const lo = Math.min(x, y), hi = Math.max(x, y);
  return hi - lo <= 1 || hi <= 3 * lo;
}

function median(xs: number[]): number {
  const s = [...xs].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

function stateOf(items: ReviewItem[]): MomentState {
  if (items.some(isOpen)) return 'open';
  if (items.every((i) => !i.counts)) return 'note';
  if (items.some((i) => i.state === 'changed')) return 'changed';
  return 'done';
}

/** Every moment of `items` (notes the user closed with "dismissed" left
 * out), numbered in time order; whole-track ones last. Items in `apart`
 * (`track|key`, "Keep it in one dub…") are never grouped. */
export function buildMoments(items: ReviewItem[], dismissed: string[] = [], apart: string[] = []): Moment[] {
  const list = items
    .filter((i) => i.counts || !dismissed.includes(i.key))
    .sort((a, b) => Number(!!a.whole_track) - Number(!!b.whole_track) || a.start_secs - b.start_secs);
  const used = new Set<string>();
  const out: Omit<Moment, 'n'>[] = [];
  const id = (i: ReviewItem) => `${i.track}|${i.key}`;
  for (const a of list) {
    if (used.has(id(a))) continue;
    const mem: ReviewItem[] = [a];
    used.add(id(a));
    if (groupable(a) && !apart.includes(id(a))) {
      for (const b of list) {
        if (used.has(id(b)) || mem.some((m) => m.track === b.track) || !groupable(b) || apart.includes(id(b))) continue;
        const near = a.whole_track ? !!b.whole_track : !b.whole_track && Math.abs(b.start_secs - a.start_secs) <= NEAR_SECS;
        // Open and decided don't mix: a dub decided apart ("Keep it in one dub…") stays its own moment.
        if (b.kind === a.kind && b.template === a.template && near && isOpen(b) === isOpen(a) && (a.whole_track || similarLength(a, b))) {
          mem.push(b);
          used.add(id(b));
        }
      }
    }
    const lens = mem.map(lengthOf);
    const med = median(lens);
    out.push({
      key: id(a),
      kind: a.kind,
      template: a.template,
      start: Math.min(...mem.map((m) => m.start_secs)),
      end: Math.max(...mem.map((m) => m.end_secs)),
      whole: !!a.whole_track,
      members: mem.map((m, k) => ({ it: m, secs: lens[k], differs: mem.length > 1 && med > 0 && Math.abs(lens[k] - med) / med > DIFFERS })),
      state: stateOf(mem),
    });
  }
  out.sort((x, y) => Number(x.whole) - Number(y.whole) || x.start - y.start);
  return out.map((m, k) => ({ ...m, n: k + 1 }));
}

/** What it is in words: the card's title ("Sting at the start · click"). */
export function momentWhat(m: Moment): string {
  return reviewCard(m.members[0].it).title;
}

/** The time or range: "0:00.0", "10:04 – 10:09", "whole". */
export function momentAt(m: Moment): string {
  if (m.whole) return 'whole';
  return m.end - m.start >= 0.5 ? `${at(m.start, false)} – ${at(m.end, false)}` : at(m.start);
}

/** "5 dubs", or the one dub's short name. */
export function momentDubs(m: Moment, name: (it: ReviewItem) => string = (it) => shortDub(it.track_name)): string {
  // The dub's short name, its studio.
  return m.members.length === 1 ? name(m.members[0].it) : `${m.members.length} dubs`;
}

export function stateGlyph(s: MomentState): string {
  return s === 'open' ? '● open' : s === 'changed' ? '✎' : s === 'note' ? 'i' : '✓';
}

export interface MomentQuery { filter: MomentFilter; dub: string | null; order: MomentOrder }

/** The Moments tab's "Subtitles" choice in the dub picker:
 * only the subtitle tracks' moments (ad findings, a track to scan,
 * an image track to check by eye). */
export const SUBS_FILTER = 'subs';
export const isSubtitleItem = (i: ReviewItem) => i.template.startsWith('subtitle_') || i.kind === 'sub_ad';
export const isSubtitleMoment = (m: Moment) => m.members.some((x) => isSubtitleItem(x.it));
const ofDub = (m: Moment, dub: string | null) => !dub || (dub === SUBS_FILTER ? isSubtitleMoment(m) : m.members.some((x) => x.it.track === dub));

/** The moments a filter shows: Open / All (of the chosen dub when one is
 * chosen: a shared moment shows when that dub is in it); order by time,
 * or by dub (the dub's own moments together, in the dubs' order). */
export function filterMoments(list: Moment[], q: MomentQuery, dubOrder: string[] = []): Moment[] {
  let v = list.filter((m) => ofDub(m, q.dub));
  if (q.filter === 'open') v = v.filter((m) => m.state === 'open');
  if (q.order === 'dub') {
    const rank = (m: Moment) => {
      const t = m.members.length > 1 ? '' : m.members[0].it.track;
      const i = dubOrder.indexOf(t);
      return t === '' ? -1 : i < 0 ? dubOrder.length : i;
    };
    v = [...v].sort((a, b) => rank(a) - rank(b) || a.n - b.n);
  }
  return v;
}

/** Open / All counts for the filter buttons (for the chosen dub, if any). */
export function momentCounts(list: Moment[], dub: string | null): { open: number; all: number } {
  const v = list.filter((m) => ofDub(m, dub));
  return { open: v.filter((m) => m.state === 'open').length, all: v.length };
}

/** N / Shift+N: the next (previous) open moment in time order after
 * `current`, wrapping around; null when nothing is open. */
export function nextOpen(list: Moment[], current: string | null, back = false): Moment | null {
  const open = list.filter((m) => m.state === 'open').sort((a, b) => a.n - b.n);
  if (!open.length) return null;
  const cur = list.find((m) => m.key === current);
  if (!cur) return back ? open[open.length - 1] : open[0];
  if (back) return [...open].reverse().find((m) => m.n < cur.n) ?? open[open.length - 1];
  return open.find((m) => m.n > cur.n) ?? open[0];
}

/** Ad candidates cleared as "not an ad": not listed as moments, only
 * counted (one per fit and key). */
export function clearedCount(regions: Region[]): number {
  const seen = new Set<string>();
  for (const r of regions) if (r.kind === 'ad' && layerOf(r) === 'notad') seen.add(`${r.fit}|${r.key ?? r.id}`);
  return seen.size;
}

export function clearedLine(n: number): string {
  if (!n) return '';
  return `Not listed: ${n} ad ${n === 1 ? 'candidate' : 'candidates'} cleared as “not an ad” — Text tab, or the “cleared” layer in Tracks.`;
}

/** The view of an opened moment, 2 s on each side (clamped to the episode). */
export const MOMENT_CONTEXT = 2;
export function momentView(m: { start: number; end: number; whole?: boolean }, duration: number): { a: number; b: number } {
  if (m.whole) return { a: 0, b: duration };
  return { a: Math.max(0, m.start - MOMENT_CONTEXT), b: Math.min(duration || Infinity, m.end + MOMENT_CONTEXT) };
}

/** The tracks (fits) of a moment, in member order. */
export const momentTracks = (m: Moment): string[] => m.members.map((x) => x.it.track);

// ------------------------------------------------------------ every decision

export interface DecisionRow { key: string; glyph: string; what: string; at: string; state: string; start: number; end: number; changed: boolean }

const EVERY_KINDS = ['matched', 'cut', 'fill', 'mute', 'silence', 'speed'];
const GLYPH: Record<string, string> = { matched: '≡', cut: '✂', fill: '▣', mute: '▣', silence: '▣', speed: '⇆' };

/** "Every decision" of one dub: its matched
 * sections, cuts, fills, mutes, silences and speed sections from the
 * timeline (those that are review items are listed as moments), its review
 * items, and the re-encoded total. */
export function everyDecision(items: ReviewItem[], regions: Region[], track: string, budget?: Budget): { rows: DecisionRow[]; words: string } {
  const rows: DecisionRow[] = [];
  for (const r of regions) {
    if (r.fit !== track || !EVERY_KINDS.includes(r.kind) || r.review != null) continue;
    const st = r.state ?? 'auto';
    rows.push({
      key: r.id, glyph: GLYPH[r.kind] ?? '·', what: r.label, at: r.end - r.start >= 0.5 ? `${at(r.start)} – ${at(r.end)}` : at(r.start),
      state: st === 'confirmed' ? '✓' : st === 'changed' ? '✎ changed' : st === 'suggested' || st === 'needs' ? '● suggested' : 'auto',
      start: r.start, end: r.end, changed: st === 'changed',
    });
  }
  for (const i of items) {
    if (i.track !== track) continue;
    rows.push({
      key: `${i.track}|${i.key}`, glyph: i.kind === 'ad' ? '▣' : i.template === 'qc_problem' ? '×' : '?', what: reviewCard(i).title, at: i.whole_track ? 'whole' : at(i.start_secs),
      state: isOpen(i) ? '● open' : i.state === 'changed' ? '✎ changed' : i.counts ? '✓' : 'info', start: i.start_secs, end: i.end_secs, changed: i.state === 'changed',
    });
  }
  rows.sort((a, b) => a.start - b.start);
  if (budget && budget.reencoded_secs != null) {
    rows.push({ key: `enc:${track}`, glyph: '◇', what: budget.whole_track ? 'Re-encoded once (whole track)' : `Re-encoded ${secs(budget.reencoded_secs)}`, at: 'cost', state: 'info', start: Infinity, end: Infinity, changed: false });
  }
  const changed = rows.filter((r) => r.changed).length;
  return { rows, words: `${rows.length}${changed ? ` · ${changed} changed by you` : ''}` };
}

/** The moment a region on the lanes belongs to (its review item's region,
 * else the same dub and key): selecting the region makes it the decision
 * Enter, Backspace and 1–9 act on. */
export function momentOfRegion(list: Moment[], r: { id: string; fit?: string; key?: string }): Moment | undefined {
  return list.find((m) => m.members.some((x) => x.it.region === r.id))
    ?? (r.fit && r.key ? list.find((m) => m.members.some((x) => x.it.track === r.fit && x.it.key === r.key)) : undefined);
}

/** The moment of one dub around time `t` (a Text row with an ad finding):
 * the shortest one that holds it. */
export function momentAtTime(list: Moment[], track: string, t: number): Moment | undefined {
  return list
    .filter((m) => !m.whole && m.members.some((x) => x.it.track === track) && m.start - 0.05 <= t && t <= m.end + 0.05)
    .sort((a, b) => a.end - a.start - (b.end - b.start))[0];
}

/** Enter on a moment row: confirm it when it is the open one, else open it. */
export const rowEnter = (open: string | null, key: string): 'confirm' | 'open' => (open === key ? 'confirm' : 'open');
