// A cut in the inspector: whether the analysis found it
// or the user made it, what removing it does, and its length in whole
// frames of its dub. A cut is two Dub items in a row with different
// mappings: the dub between is skipped and the dub after it moves up.
// Pure, tested in cutwords.test.ts.

import { secs } from '../words';

export type CutOrigin = 'found' | 'yours';

/** A cut region's origin: `yours` for a hand edit (the core's
 * `detail.origin`), else found by the analysis. */
export const cutOrigin = (r: { detail?: any } | null | undefined): CutOrigin => (r?.detail?.origin === 'yours' ? 'yours' : 'found');

/** "Found automatically" / "Your cut — made by hand". */
export const originWords = (o: CutOrigin) => (o === 'yours' ? 'Your cut — made by hand (Delete on a selection)' : 'Found automatically');

/** What "Remove this cut" does: "The 0.16 s comes back; the dub after it
 * moves back 0.16 s." A found cut also warns of the sync. */
export function removeCutWords(len: number, o: CutOrigin): string {
  const l = secs(len);
  const base = `The ${l} comes back; the dub after it moves back ${l}.`;
  return o === 'found' ? `${base} The base has nothing there, so the dub after it will be ${l} out of sync with the base.` : base;
}

/** The cut's length snapped to whole frames of its dub (`frameSecs`), as
 * the core's `cut_length` snaps it. */
export function wholeFrames(len: number, frameSecs: number): number {
  if (!(frameSecs > 0)) return len;
  return Math.max(0, Math.round(len / frameSecs)) * frameSecs;
}

/** What a new length does: "0.16 s → 0.192 s: the dub after it moves up
 * 0.032 s more"; 0 removes it. */
export function cutLengthWords(old: number, next: number): string {
  if (next <= 1e-9) return `Removes the cut: the ${secs(old)} comes back; the dub after it moves back ${secs(old)}.`;
  const d = next - old;
  if (Math.abs(d) < 1e-9) return `Already ${secs(old)}.`;
  return `${secs(old)} → ${secs(next)}: the dub after it moves ${d > 0 ? 'up' : 'back'} ${secs(Math.abs(d))} ${d > 0 ? 'more' : ''}`.trim();
}

/** A refusal of a new length in words, before asking the core; null when
 * it can be tried. */
export function cutLengthCheck(next: number): string | null {
  if (next < 0) return "A cut can't be shorter than nothing; 0 removes it";
  return null;
}
