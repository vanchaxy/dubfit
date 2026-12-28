// The grouping rule of Check's moments: items of
// different dubs with the same kind whose starts lie within 5 s on the base
// timeline are one moment; a member whose length differs by more than 30 %
// is marked. Used by `check/moments.ts`.

import type { ReviewItem } from './model';

export const NEAR_SECS = 5;
/** A length this far from the group's median marks a dub as "differs". */
export const DIFFERS = 0.3;

/** The length a member is compared by: the dub's own length when the item
 * has one (a cut), else its span. */
export function lengthOf(i: ReviewItem): number {
  const n = i.numbers ?? {};
  const v = typeof n.dub_secs === 'number' ? n.dub_secs : typeof n.secs === 'number' ? n.secs : i.end_secs - i.start_secs;
  return Math.max(0, v);
}
