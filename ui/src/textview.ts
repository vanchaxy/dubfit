// The editor's Text tab: a readable list of a subtitle track's
// cues or a fitted track's recognised speech, following the playhead.

import type { Cue } from './editor/subwords';
import type { ReviewItem } from './model';

/** The ad a speech line belongs to (from `speech_text`). */
export interface LineAd { id: number; category: string; action: string; by: string; review: boolean }

/** One line of the list, in output time (None start = cut from the release). */
export interface TextLine {
  key: string;
  n: number;
  start: number | null;
  end: number | null;
  /** Where it sits on the timeline (its start, or the point it was cut at). */
  at: number;
  text: string;
  /** Subtitle checks (`cut`, `overlap`, …). */
  flags?: string[];
  ad?: LineAd | null;
  image?: boolean;
  /** Speech heard only with the base's audio removed (under music). */
  residual?: boolean;
  /** Recognition noise: not real Ukrainian speech. */
  noise?: boolean;
  /** Noise by rule (no Cyrillic letter): can't be unmarked by hand. */
  noiseByRule?: boolean;
  /** An ad candidate here was cleared as "not an ad": its id. */
  cleared?: number | null;
  /** Dub (file) seconds of a speech line (for `ads_noise`). */
  dubStart?: number;
  dubEnd?: number;
  /** The words with their output times, when the transcript has them. */
  words?: [number, number, string][];
  /** A subtitle ad finding on this cue. */
  subAd?: CueAdMark | null;
}

/** A subtitle ad finding as a cue row shows it:
 * its kind, its state in words, the action in effect and the requests of
 * Remove / Keep / Not an ad; `item` is its review item (its moment). */
export interface CueAdMark {
  item: string;
  key: string;
  track: string;
  kind: string;
  kindWords: string;
  state: 'suggested' | 'needs' | 'confirmed' | 'kept' | 'not_ad' | 'changed';
  stateWords: string;
  action: string;
  /** The removal Remove asks for: the suggestion when it removes, else
   * delete (or the first removal option). */
  remove: string | null;
  /** The first cue of the finding (the others say "· same finding"). */
  first: boolean;
}

const SUB_KIND_WORDS: Record<string, string> = {
  promo: 'promo', link: 'link', payment: 'payment', qr: 'QR code', banner: 'banner', credit_block: 'credit block',
};

/** The marks of a subtitle track's ad findings by cue number, from the
 * review items (`template` subtitle_ad, `numbers.cues`). */
export function subAdMarks(items: ReviewItem[] | undefined, track: string): Map<number, CueAdMark> {
  const out = new Map<number, CueAdMark>();
  for (const it of items ?? []) {
    if (it.template !== 'subtitle_ad' || it.track !== track) continue;
    const x = it.numbers ?? {};
    const action: string = x.action ?? 'keep';
    const suggested: string = x.suggested ?? 'delete';
    const options: string[] = x.options ?? [];
    const state: CueAdMark['state'] =
      it.state === 'needs' ? 'needs'
      : it.state === 'suggested' ? 'suggested'
      : action === 'keep' && x.not_ad ? 'not_ad'
      : action === 'keep' ? 'kept'
      : it.state === 'changed' ? 'changed'
      : 'confirmed';
    const removal = (a: string) => (a === 'trim' ? 'trimmed' : 'removed');
    const stateWords =
      state === 'needs' ? 'needs a decision'
      : state === 'suggested' ? (suggested === 'keep' ? 'suggested · keep' : `suggested · ${suggested === 'trim' ? 'trim' : 'remove'}`)
      : state === 'not_ad' ? 'not an ad · kept'
      : state === 'kept' ? 'kept'
      : `confirmed · ${removal(action)}`;
    const remove = suggested !== 'keep' ? suggested : options.find((o) => o === 'delete') ?? options.find((o) => o !== 'keep') ?? null;
    const cues: number[] = x.cues ?? [];
    cues.forEach((n, i) => {
      if (out.has(n)) return;
      out.set(n, {
        item: it.key, key: x.key ?? it.key.replace(/^subads:/, ''), track, kind: x.kind ?? '', kindWords: SUB_KIND_WORDS[x.kind] ?? (x.kind ?? 'ad'),
        state, stateWords, action, remove, first: i === 0,
      });
    });
  }
  return out;
}

/** The `subtitle_ad_decide` request of a cue row's button. */
export function subAdReq(m: CueAdMark, what: 'remove' | 'keep' | 'not_ad'): Record<string, unknown> | null {
  if (what === 'remove') return m.remove ? { track: m.track, finding: m.key, action: m.remove } : null;
  return { track: m.track, finding: m.key, action: 'keep', not_ad: what === 'not_ad' };
}

/** What `speech_text` returns. */
export interface SpeechText {
  track: string;
  model?: string;
  whole?: boolean;
  lines: {
    n: number; start: number | null; end: number | null; at: number; text: string; ad?: LineAd | null; residual?: boolean; noise?: boolean;
    noise_by_rule?: boolean; cleared?: number | null; dub_start?: number; dub_end?: number; words?: [number, number, string][];
  }[];
  missing?: string;
}

export function subLines(cues: Cue[] | undefined, marks?: Map<number, CueAdMark>): TextLine[] {
  return (cues ?? []).map((c) => ({
    key: `c${c.n}`, n: c.n, start: c.s, end: c.e, at: c.s, text: c.t, flags: c.f, image: !c.t, subAd: marks?.get(c.n) ?? null,
  }));
}

export function speechLines(d: SpeechText | null | undefined): TextLine[] {
  return (d?.lines ?? []).map((l, i) => ({
    key: l.n ? `s${l.n}` : `r${i}`, n: l.n, start: l.start, end: l.end, at: l.at, text: l.text, ad: l.ad ?? null, residual: !!l.residual, noise: !!l.noise,
    noiseByRule: !!l.noise_by_rule, cleared: l.cleared ?? null, dubStart: l.dub_start, dubEnd: l.dub_end, words: l.words ?? [],
  }));
}

/** The line on screen at `t`: the last line starting at or before `t`
 * that hasn't ended (else none); lines cut from the release never are. */
export function currentLine(lines: TextLine[], t: number): string | null {
  let hit: string | null = null;
  for (const l of lines) {
    if (l.start == null || l.end == null) continue;
    if (l.start <= t && t < l.end) hit = l.key;
  }
  return hit;
}

/** The output range of the selected lines, or why it can't be marked. */
export function selectionRange(lines: TextLine[], keys: string[]): { start: number; end: number } | { why: string } {
  const sel = lines.filter((l) => keys.includes(l.key));
  if (!sel.length) return { why: 'Select one or more lines first' };
  if (sel.some((l) => l.start == null || l.end == null)) return { why: 'A selected line was cut from the release: it is already gone' };
  return { start: Math.min(...sel.map((l) => l.start!)), end: Math.max(...sel.map((l) => l.end!)) };
}

/** The lines a timeline range holds: a line counts when its
 * middle lies inside; lines cut from the release never do. */
export function linesIn(lines: TextLine[], a: number, b: number): string[] {
  return lines.filter((l) => l.start != null && l.end != null && (l.start + l.end) / 2 >= a && (l.start + l.end) / 2 <= b).map((l) => l.key);
}

/** An allowed credit (a voice-over credit that's kept), not an ad to remove. */
export const isCredit = (l: TextLine) => !!l.ad && l.ad.category === 'voiceover_credit' && l.ad.action === 'keep' && !l.ad.review;

/** Click / Shift+click / Ctrl+click selection over the list's order. */
export function pick(lines: TextLine[], sel: string[], key: string, mode: 'one' | 'range' | 'toggle', anchor: string | null): string[] {
  if (mode === 'toggle') return sel.includes(key) ? sel.filter((k) => k !== key) : [...sel, key];
  if (mode === 'range' && anchor) {
    const i = lines.findIndex((l) => l.key === anchor);
    const j = lines.findIndex((l) => l.key === key);
    if (i >= 0 && j >= 0) return lines.slice(Math.min(i, j), Math.max(i, j) + 1).map((l) => l.key);
  }
  return [key];
}

/** Text search: any case; `#12` or `12` for a line number. */
export function findLines(lines: TextLine[], q: string): TextLine[] {
  const x = q.trim().toLowerCase();
  if (!x) return lines;
  const num = /^#?(\d+)$/.exec(x);
  if (num) return lines.filter((l) => l.n === Number(num[1]));
  return lines.filter((l) => l.text.toLowerCase().includes(x));
}

/** The Text tab's filters: All, Ads, Cleared (candidates cleared
 * as "not an ad") and Noise (recognition noise). */
export type TextFilter = 'all' | 'ads' | 'cleared' | 'noise';

export function filterLines(lines: TextLine[], f: TextFilter): TextLine[] {
  if (f === 'ads') return lines.filter((l) => !!l.ad || !!l.subAd);
  if (f === 'cleared') return lines.filter((l) => l.cleared != null);
  if (f === 'noise') return lines.filter((l) => l.noise);
  return lines;
}

export function filterCounts(lines: TextLine[]): Record<TextFilter, number> {
  return { all: lines.length, ads: filterLines(lines, 'ads').length, cleared: filterLines(lines, 'cleared').length, noise: filterLines(lines, 'noise').length };
}

/** Selected words of one line (indices into its `words`). */
export interface WordSel { line: string; from: number; to: number }

/** The output range of the selected words, or why not ("mute only
 * the selected words"). */
export function wordsRange(lines: TextLine[], w: WordSel): { start: number; end: number } | { why: string } {
  const l = lines.find((x) => x.key === w.line);
  const ws = l?.words ?? [];
  if (!l || !ws.length) return { why: 'This line has no word times: mark the whole line' };
  const a = Math.max(0, Math.min(w.from, w.to)), b = Math.min(ws.length - 1, Math.max(w.from, w.to));
  if (a > b) return { why: 'Select words first' };
  return { start: ws[a][0], end: ws[b][1] };
}

/** The words a selection covers, for the button's words. */
export function wordsText(lines: TextLine[], w: WordSel): string {
  const ws = lines.find((x) => x.key === w.line)?.words ?? [];
  const a = Math.min(w.from, w.to), b = Math.max(w.from, w.to);
  return ws.slice(a, b + 1).map((x) => x[2]).join(' ');
}

/** The calls of a marking action on the selected lines. `mute`:
 * one `ads_mark` over their range (or the selected words'); `not_ad`: an
 * `ads_label` none for each ad among them; `credit`: an allowed credit
 * (`ads_label` voiceover_credit / keep for an ad, else `ads_mark` keep);
 * `noise`: an `ads_noise` per line (`unnoise` takes a hand mark back). */
export type MarkKind = 'mute' | 'not_ad' | 'credit' | 'noise' | 'unnoise';

export function markCalls(kind: MarkKind, lines: TextLine[], keys: string[], fit: string, category: string, words?: WordSel | null): { calls: { tool: string; args: Record<string, unknown> }[] } | { why: string } {
  const sel = lines.filter((l) => keys.includes(l.key));
  if (!sel.length && !words) return { why: 'Select one or more lines first' };
  if (kind === 'mute') {
    const r = words ? wordsRange(lines, words) : selectionRange(lines, keys);
    if ('why' in r) return r;
    if (sel.some((l) => l.noise) && !words) return { why: 'Recognition noise is never an ad: unmark it first' };
    return { calls: [{ tool: 'ads_mark', args: { track: fit, start: r.start, end: r.end, category } }] };
  }
  if (kind === 'not_ad') {
    const ads = sel.filter((l) => l.ad);
    if (!ads.length) return { why: 'None of the selected lines is an ad' };
    return { calls: [...new Set(ads.map((l) => l.ad!.id))].map((id) => ({ tool: 'ads_label', args: { track: fit, item: id, category: 'none' } })) };
  }
  if (kind === 'credit') {
    const ads = sel.filter((l) => l.ad);
    if (ads.length) return { calls: [...new Set(ads.map((l) => l.ad!.id))].map((id) => ({ tool: 'ads_label', args: { track: fit, item: id, category: 'voiceover_credit', action: 'keep' } })) };
    const r = selectionRange(lines, keys);
    if ('why' in r) return r;
    return { calls: [{ tool: 'ads_mark', args: { track: fit, start: r.start, end: r.end, category: 'voiceover_credit', action: 'keep' } }] };
  }
  const want = kind === 'noise';
  const todo = sel.filter((l) => l.dubStart != null && l.dubEnd != null && (want ? !l.noise : l.noise && !l.noiseByRule));
  if (!todo.length) return { why: want ? 'The selected lines are recognition noise already' : 'None of the selected lines is marked as noise by hand' };
  return { calls: todo.map((l) => ({ tool: 'ads_noise', args: { track: fit, dub_start: l.dubStart, dub_end: l.dubEnd, noise: want } })) };
}

/** Space in the Text tab: the selected lines (or words) with 2 s around
 * them. */
export function playRange(lines: TextLine[], keys: string[], words?: WordSel | null): { from: number; to: number } | null {
  const r = words ? wordsRange(lines, words) : selectionRange(lines, keys);
  if ('why' in r) return null;
  return { from: Math.max(0, r.start - 2), to: r.end + 2 };
}
