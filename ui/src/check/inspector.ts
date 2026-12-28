// The moment inspector's remaining parts: Back to automatic,
// Measure again, bed level and fades in every ticked dub, the last
// render's finding on the decision, and "Keep it in one dub…" saved in the
// project. Pure: tested in inspector.test.ts.

import type { ReviewItem } from '../model';
import type { Moment } from './moments';

/** `decision_set automatic` for the ticked dubs' changed or decided
 * members (back to what the analysis made there). */
export function autoCalls(m: Moment, ticks: string[]): { tool: string; args: Record<string, unknown> }[] {
  return m.members
    .filter((x) => ticks.includes(x.it.track) && x.it.state !== 'suggested' && x.it.state !== 'needs')
    .map((x) => ({ tool: 'decision_set', args: { track: x.it.track, key: x.it.key, state: 'automatic' } }));
}

/** The `edit_range` call of the bed level, fades or "Measure again" (no
 * gain: each dub's own level estimate) over the decision's range in every
 * ticked dub, one undo step. */
export function bedCall(kind: 'gain' | 'fades' | 'measure', what: 'mute' | 'fill', start: number, end: number, tracks: string[], v: { gain?: number; fin?: number; fout?: number } = {}): { tool: string; args: Record<string, unknown> } | null {
  if (!tracks.length || !(end > start)) return null;
  const who = tracks.length > 1 ? { tracks } : { track: tracks[0] };
  if (kind === 'gain') return { tool: 'edit_range', args: { ...who, action: 'gain', start, end, gain_db: v.gain ?? 0 } };
  if (kind === 'fades') return { tool: 'edit_range', args: { ...who, action: 'fades', start, end, xfade_ms: v.fin ?? 20, xfade_out_ms: v.fout ?? 20 } };
  return { tool: 'edit_range', args: { ...who, action: what, start, end, snap: false } };
}

/** The last render's finding on a moment: the QC lines (`qc_problem`) of
 * its dubs within 0.5 s of it, in words with their fix. */
export function renderFindings(items: ReviewItem[], m: Moment): { text: string; track: string; fix?: string }[] {
  const tracks = new Set(m.members.map((x) => x.it.track));
  const own = new Set(m.members.map((x) => `${x.it.track}|${x.it.key}`));
  return items
    .filter((i) => i.template === 'qc_problem' && tracks.has(i.track) && !own.has(`${i.track}|${i.key}`))
    .filter((i) => i.start_secs <= m.end + 0.5 && i.end_secs >= m.start - 0.5)
    .map((i) => ({
      track: i.track,
      text: `The last render found: ${String(i.numbers?.text ?? 'a problem')} at ${clock(i.start_secs)}${tracks.size > 1 ? ` (${i.track_name})` : ''}`,
      fix: i.options.some((o) => o.name === 'smooth_join' && o.possible) ? 'Smooth this join' : undefined,
    }));
}

function clock(t: number): string {
  const m = Math.floor(t / 60), s = t - m * 60;
  return `${m}:${s.toFixed(1).padStart(4, '0')}`;
}

/** The items kept apart from their moment: this session's and the
 * project's (`review_items.apart`, saved by `moment_apart`). */
export function apartOf(session: string[], project: string[] | undefined): string[] {
  return [...new Set([...session, ...(project ?? [])])];
}
