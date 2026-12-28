// What the editor's player plays: every lane with audio can be
// heard; a muted lane is never heard, soloed or not; with nothing chosen,
// the result of the fit being worked on plays alone (shown as its Solo, so
// the state is never hidden). Only the lanes the timeline shows take part
// (a lane turned off in Tracks is neither heard nor left playing unseen),
// except the lanes A/B and Play together name. The same function feeds the
// player's mix and the transport's "Hearing:" words, so what is shown is
// what is played: the mix names every lane, heard or muted, and the player
// keeps any other lane silent.

import type { Lane } from './model';

/** `split`: Together's second form: the base in the left ear,
 * the dub in the right. */
export type Listen = 'normal' | 'together' | 'ab' | 'split';

export interface HearState {
  mute: Set<string>;
  solo: Set<string>;
  listen: Listen;
  abB: boolean;
  abWith: 'dub' | 'reference';
  /** The user pressed M/S: no default solo of the result. */
  chosen?: boolean;
  /** A lane's short name in the words ("StudioB"). */
  name?: (l: Lane) => string;
  /** The output device has one channel: Split plays as Together. */
  mono?: boolean;
}

export interface Hearing {
  /** Lane ids heard now. */
  heard: string[];
  /** The result lane soloed by default (no lane chosen), if any. */
  implicitSolo: string | null;
  /** "Hearing: …" for the transport. */
  words: string;
  /** The player's mix (`app_player` `mix`). */
  mix: Record<string, unknown>;
}

/** Lanes that can play: every lane with decoded audio (re-encoded pieces and subtitles have none). */
export function playable(lanes: Lane[]): Lane[] {
  return lanes.filter((l) => l.audio === 'ready' && ['reference', 'source', 'result', 'kept'].includes(l.kind));
}

/** A lane's name in the "Hearing:" line. */
export function laneWords(l: Lane, name?: (l: Lane) => string): string {
  const who = name ? name(l) : l.name.replace(/\s*\(.*\)\s*$/, '');
  switch (l.kind) {
    case 'reference': return `${who} (reference)`;
    case 'source': return `${who} as delivered`;
    case 'result': return `${who} result`;
    case 'kept': return who;
    default: return who;
  }
}

/** What plays for `lanes` and the state; `fit` is the fit being worked on.
 * With `pre` (the `pre:<fit>` lane of an option preview) the
 * preview plays wherever the result would: Space plays it, A/B switches
 * between the applied result (A) and the preview (B), together pairs the
 * preview with the reference. `shown` tells the lanes the timeline shows
 * (default all): the others are not heard in the normal mode. */
export function hearing(lanes: Lane[], s: HearState, fit: string | undefined, pre?: string | null, shown: (l: Lane) => boolean = () => true): Hearing {
  const play = playable(lanes);
  const byId = new Map(play.map((l) => [l.id, l]));
  const vis = play.filter(shown);
  const res = `res:${fit ?? ''}`;
  const src = `src:${fit ?? ''}`;
  const refLane = lanes.find((l) => l.kind === 'reference');
  const ref = refLane?.id ?? '';
  const prev = pre && byId.has(res) ? pre : null;
  let heard: string[];
  let implicitSolo: string | null = null;
  let mix: Record<string, unknown>;
  if (s.listen === 'together' || (s.listen === 'split' && s.mono)) {
    const a = prev ?? res;
    heard = [a, ref];
    mix = { mode: 'together', a, b: ref, balance: 0.5 };
  } else if (s.listen === 'split') {
    const dub = prev ?? res;
    heard = [ref, dub];
    mix = { mode: 'split', base: ref, dub };
  } else if (s.listen === 'ab') {
    const b = prev ?? (s.abWith === 'dub' ? src : ref);
    heard = [s.abB ? b : res];
    mix = { mode: 'ab', a: res, b, b_on: s.abB };
  } else {
    if (!s.chosen && !s.mute.size && !s.solo.size) {
      // The worked-on dub's result, else the first result shown.
      const r = vis.find((l) => l.id === res) ?? vis.find((l) => l.kind === 'result');
      implicitSolo = r?.id ?? null;
      heard = implicitSolo ? [implicitSolo] : vis.map((l) => l.id);
    } else {
      const anySolo = vis.some((l) => s.solo.has(l.id));
      heard = vis.filter((l) => !s.mute.has(l.id) && (!anySolo || s.solo.has(l.id))).map((l) => l.id);
    }
    // The preview takes the result's place.
    if (prev) heard = heard.map((id) => (id === res ? prev : id));
    mix = { mode: 'normal' };
  }
  // Every lane named: the heard ones soloed, the others muted, and the
  // player keeps a lane it is not told about silent (`only`). A/B and
  // together pick their lanes by name, mute aside.
  const ids = [...play.map((l) => l.id), ...(prev ? [prev] : [])];
  const on = new Set(heard);
  mix = { lanes: ids.map((id) => ({ id, mute: !on.has(id), solo: on.has(id) })), ...mix, only: true };
  if (prev) byId.set(prev, { ...byId.get(res)!, id: prev });
  heard = heard.filter((id) => byId.has(id));
  const lw = (id: string) => laneWords(byId.get(id)!, s.name);
  const word = (id: string) => (id === prev ? `${lw(id)} — preview` : prev && id === res && s.listen === 'ab' ? `${lw(id)} (applied)` : lw(id));
  const names = heard.map(word);
  // Split names the sides: "Split: base left · StudioA right".
  const short = (id: string) => {
    const l = byId.get(id)!;
    return s.name ? s.name(l) : (/\(([^)]+)\)\s*$/.exec(l.name)?.[1] ?? l.name);
  };
  const splitWords = () => {
    const dub = heard.find((id) => id !== ref);
    if (s.mono) return `Split needs two speakers — this device is mono; hearing together: ${names.join(' + ')}`;
    return `Split: base left · ${dub ? short(dub) + (dub === prev ? ' preview' : '') : 'no dub'} right`;
  };
  const words = !play.length
    ? 'Hearing: nothing yet — the audio is being prepared'
    : !names.length
      ? !vis.length ? 'Hearing: nothing — no lane with audio is shown' : 'Hearing: nothing — every lane is muted'
      : s.listen === 'split'
        ? splitWords()
        : s.listen === 'together'
        ? `Hearing together: ${names.join(' + ')}`
        : s.listen === 'ab'
          ? `Hearing ${s.abB ? 'B' : 'A'}: ${names[0]}`
          : `Hearing: ${names.join(', ')}`;
  return { heard, implicitSolo, words, mix };
}

/** S pressed on a lane while Together, Split or A/B plays: that mode ends and
 * the lane plays alone; E or A goes back. In the
 * normal mode it is `soloChange`. */
export function soloPress(s: Pick<HearState, 'solo' | 'listen'>, id: string, add: boolean): { solo: Set<string>; listen: Listen; abB?: boolean } {
  if (s.listen !== 'normal') return { solo: new Set([id]), listen: 'normal', abB: false };
  return { solo: soloChange(s.solo, id, add), listen: 'normal' };
}

/** The soloed lanes after clicking S on `id`: exclusive (only this lane;
 * clicking the only soloed lane ends the solo), or with `add` (Ctrl+click)
 * the lane is added or removed to hear several together. */
export function soloChange(solo: ReadonlySet<string>, id: string, add: boolean): Set<string> {
  if (add) {
    const n = new Set(solo);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    return n;
  }
  return solo.has(id) && solo.size === 1 ? new Set() : new Set([id]);
}
