// Option preview before confirm: clicking an option of a review
// item only previews it. The core builds a temporary edit list with that
// option (`app_review_preview`); the Result lane is redrawn from it
// (dashed) and the player plays it from the `pre:<fit>` lane. Confirm
// applies it as one history change; Esc, or clicking the option already
// applied, reverts the preview. Nothing is written before Confirm. The
// Review card and the editor inspector share this state machine.

import type { Region } from './model';

/** The decision a preview belongs to. */
export interface PreviewTarget {
  /** The fitted track. */
  track: string;
  /** The decision key (`review:<id>`). */
  key: string;
  /** The review item id. */
  item: number;
  /** The option in effect now (resolved, else the default). */
  applied: string;
}

export interface OptionPreview extends PreviewTarget {
  /** The option shown and played. */
  option: string;
  /** The lanes redrawn from the temporary edit list. */
  regions: Region[];
  /** The planner's cost of the option, in words ("+0 s", "+32.5 s"). */
  cost?: string;
}

export type PreviewStep =
  | { kind: 'show'; option: string }
  | { kind: 'clear' }
  | { kind: 'none' };

const same = (p: PreviewTarget | null, t: PreviewTarget) => !!p && p.track === t.track && p.key === t.key;

/** Clicking `option` of `t`: preview it; the applied option (or the one
 * already previewed) reverts or keeps the preview. */
export function onOptionClick(cur: OptionPreview | null, t: PreviewTarget, option: string): PreviewStep {
  if (option === t.applied) return cur ? { kind: 'clear' } : { kind: 'none' };
  if (same(cur, t) && cur!.option === option) return { kind: 'none' };
  return { kind: 'show', option };
}

/** Esc: reverts a preview. */
export function onEscape(cur: OptionPreview | null): PreviewStep {
  return cur ? { kind: 'clear' } : { kind: 'none' };
}

/** Another decision selected: a preview of a different one is reverted. */
export function onSelect(cur: OptionPreview | null, t: PreviewTarget | null): PreviewStep {
  if (!cur) return { kind: 'none' };
  return t && same(cur, t) ? { kind: 'none' } : { kind: 'clear' };
}

/** The option Confirm applies for `t`: the previewed one, else `fallback`. */
export function confirmOption(cur: OptionPreview | null, t: PreviewTarget, fallback: string): string {
  return same(cur, t) ? cur!.option : fallback;
}

/** The option shown as picked on a card: the previewed one, else `fallback`. */
export function shownOption(cur: OptionPreview | null, t: PreviewTarget, fallback: string): string {
  return confirmOption(cur, t, fallback);
}

/** The player's lane that plays a fit's preview. */
export const previewLane = (track: string) => `pre:${track}`;

/** The timeline's regions with the preview's lanes drawn from the
 * temporary edit list (marked `preview`, drawn dashed). */
export function withPreview(regions: Region[], cur: OptionPreview | null): (Region & { preview?: boolean })[] {
  if (!cur) return regions;
  const lanes = new Set(cur.regions.map((r) => r.lane));
  lanes.add(`res:${cur.track}`);
  return [...regions.filter((r) => !lanes.has(r.lane)), ...cur.regions.map((r) => ({ ...r, preview: true }))];
}

/** The lane whose peaks a Result lane draws: the preview's while one is shown for its fit. */
export function peakLane(laneId: string, fit: string | undefined, cur: OptionPreview | null): string {
  return cur && fit === cur.track && laneId === `res:${fit}` ? previewLane(fit) : laneId;
}

/** What a lane's drawn peaks depend on beyond the lane id: the previewed
 * item and option, so switching from one preview to another redraws. */
export function peakVersion(laneId: string, fit: string | undefined, cur: OptionPreview | null): string {
  return peakLane(laneId, fit, cur) === laneId ? '' : `${cur!.item}:${cur!.option}`;
}
