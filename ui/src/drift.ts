// Small drift: the two plans
// of a fit with a constant drift of tens of ppm, in words, the per-part
// bars, the frame-correction card and the act-break pauses card.

import type { ReviewItem } from './model';

export interface DriftPart { segment: number; start_secs: number; end_secs: number; drift_ms: number; worst_ms: number; fixes: number }
export interface DriftPlans {
  ratio: number; ppm: number; drift_ms: number; runtime_secs: number;
  cause?: { rounded: string; exact: string; text: string } | null;
  limit_ms: number; choice: 'auto' | 'frame_copy' | 'retime'; picked: 'frame_copy' | 'retime'; reason: string;
  frame_copy: { worst_ms: number; reach_ms: number; meets_limit: boolean; corrections: number; drop: boolean; frame_ms: number; reencoded_secs?: number | null; percent?: number | null; parts: DriftPart[] };
  retime: { num: number; den: number; worst_ms: number; reencoded_secs: number; percent: number };
}
export interface ActBreakPause { start_secs: number; end_secs: number; black_secs: number; key: string }

/** `42:10`, `1:02:03`. */
export function clock(t: number): string {
  const s = Math.round(Math.max(0, t));
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = s % 60;
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(x).padStart(2, '0')}` : `${m}:${String(x).padStart(2, '0')}`;
}

/** `0:07:41.300`. */
export function tcMs(t: number): string {
  const ms = Math.round(Math.max(0, t) * 1000);
  const h = Math.floor(ms / 3_600_000), m = Math.floor(ms / 60_000) % 60, s = Math.floor(ms / 1000) % 60;
  return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(ms % 1000).padStart(3, '0')}`;
}

const ms = (x: number) => `${Math.round(x)} ms`;
const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? '' : 's'}`;

/** "Drifts 43 ppm, about 109 ms over 42:10 — converted with 0.959 instead of 0.959040959." */
export function driftSentence(d: DriftPlans): string {
  const c = d.cause ? ` — converted with ${d.cause.rounded} instead of ${d.cause.exact} (rounded conversion)` : '';
  return `Drifts ${Math.abs(d.ppm).toFixed(0)} ppm, about ${ms(d.drift_ms)} over ${clock(d.runtime_secs)}${c}.`;
}

export interface PlanCardWords {
  key: 'frame_copy' | 'retime'; title: string; numbers: string; caption: string;
  on: boolean; suggested: boolean; chip: { ok: boolean; text: string };
}

/** The two radio cards: Frame copy and Full re-encode, with numbers. */
export function planCards(d: DriftPlans): PlanCardWords[] {
  const fc = d.frame_copy;
  const reenc = fc.reencoded_secs != null
    ? `${fc.reencoded_secs.toFixed(1)} s re-encoded (${(fc.percent ?? 0).toFixed(2)} %)`
    : 'fills only re-encoded';
  const fixes = fc.corrections === 0 ? 'no frame correction' : `${plural(fc.corrections, 'frame correction')} in silence`;
  const fixParts = fc.parts.filter((p) => p.fixes > 0).map((p) => `part ${fc.parts.indexOf(p) + 1}`);
  const caption = fc.corrections === 0
    ? `Each part's offset is centred; the frame grid leaves ±${Math.round(fc.frame_ms / 2)} ms. Only the fills from the original are re-encoded.`
    : `Each part's offset is centred; the frame grid leaves ±${Math.round(fc.frame_ms / 2)} ms. Where a part drifts too far (${fixParts.join(', ')}), one ${Math.round(fc.frame_ms)} ms frame is ${fc.drop ? 'dropped' : 'inserted'} at a silent point. Only the fills from the original are re-encoded.`;
  const auto = d.choice === 'auto';
  return [
    {
      key: 'frame_copy', title: 'Frame copy',
      numbers: `Worst sync ${ms(fc.worst_ms)} · ${fixes} · ${reenc}`,
      caption, on: d.picked === 'frame_copy', suggested: auto && d.picked === 'frame_copy',
      chip: fc.worst_ms <= d.limit_ms + 1e-6 ? { ok: true, text: `within ${ms(d.limit_ms)}` } : { ok: false, text: `over ${ms(d.limit_ms)}` },
    },
    {
      key: 'retime', title: 'Full re-encode',
      numbers: `Exact speed ${exactSpeed(d)} · sync < 1 ms · ${clock(d.retime.reencoded_secs)} re-encoded (100 %)`,
      caption: 'One re-encode of the whole track at the exact speed, the dialogue level kept.',
      on: d.picked === 'retime', suggested: auto && d.picked === 'retime',
      chip: { ok: true, text: 'sync < 1 ms' },
    },
  ];
}

function exactSpeed(d: DriftPlans): string {
  if (d.cause) return d.cause.exact;
  return (d.retime.num / d.retime.den).toFixed(9);
}

export interface PartBar { n: number; range: string; before: string; after: string; over: boolean; limit: string; text: string }

/** "Sync per part": drift before centring (outline), worst after (filled),
 * the limit dashed; scaled to the largest drift (or the limit). */
export function partBars(d: DriftPlans): PartBar[] {
  const parts = d.frame_copy.parts;
  const scale = Math.max(d.limit_ms * 1.1, ...parts.map((p) => p.drift_ms), 1);
  const pct = (x: number) => `${Math.min(100, (x / scale) * 100).toFixed(2)}%`;
  return parts.map((p, i) => ({
    n: i + 1,
    range: `${clock(p.start_secs)}–${clock(p.end_secs)}`,
    before: pct(p.drift_ms),
    after: pct(p.worst_ms),
    over: p.worst_ms > d.limit_ms + 1e-6,
    limit: pct(d.limit_ms),
    text: `drift ${ms(p.drift_ms)} → worst ±${ms(p.worst_ms)}${p.fixes ? ` · ${plural(p.fixes, 'frame fix').replace('fixs', 'fixes')}` : ''}`,
  }));
}

/** The frame-correction review card. */
export function frameFixCard(it: ReviewItem): { found: string; why: string } {
  const x = it.numbers ?? {};
  const frame = x.frame_ms != null ? `${Math.round(x.frame_ms)} ms` : 'one frame';
  const at = tcMs(x.at_secs ?? it.start_secs);
  const quiet = x.quiet_secs != null ? `, in ${Number(x.quiet_secs).toFixed(1)} s of quiet` : '';
  const too = x.drift_ms != null ? ` drifts ${ms(x.drift_ms)}, too far for the frame grid` : ' drifts too far for the frame grid';
  const found = x.drop === false
    ? `Part ${x.part ?? '?'}${too}. One silence frame (${frame}) is inserted at ${at}${quiet}.`
    : `Part ${x.part ?? '?'}${too}. One frame (${frame}) is dropped at ${at}${quiet}.`;
  const without = x.without_ms != null ? `Without it, part ${x.part ?? '?'} ends ${ms(x.without_ms)} out of sync. ` : '';
  const why = `${without}Nothing is re-encoded: a whole frame is ${x.drop === false ? 'added' : 'skipped'}.`;
  return { found, why };
}

/** An option of a frame-correction card: "0:07:41.300 · quiet 0.9 s · worst 19 ms". */
export function frameFixOption(detail?: string): string {
  if (!detail) return 'Another quiet point';
  return detail.replace(/^(drop|insert) one frame at /, '');
}

/** The act-break pauses card. */
export function pausesCard(items: ReviewItem[]): { title: string; text: string; caption: string; keys: { track: string; key: string }[] } | null {
  const p = items.filter((i) => i.numbers?.pause);
  if (!p.length) return null;
  const avg = p.reduce((a, i) => a + (i.end_secs - i.start_secs), 0) / p.length;
  const auto = p.every((i) => i.state === 'confirmed');
  return {
    title: `${plural(p.length, 'act-break pause')}`,
    text: `Black frames on the base (about ${avg.toFixed(1)} s each) where the dub has nothing. Filled from the original.`,
    caption: auto ? 'Auto-accepted; still shown on the timeline and revertible.' : 'Reverted to suggestions: confirm them in the list.',
    keys: p.map((i) => ({ track: i.track, key: i.key })),
  };
}
