// The frame rulers of Check's timeline:
// when less than 2 s are on screen the ruler adds the audio frames of the
// selected dub's codec (grey) and the base's video frames (blue), and the
// view states its scale. Pure, tested in frameruler.test.ts.

import type { View } from './timemap';

/** Frame rulers appear below this many seconds on screen. */
export const FRAME_RULER_SECS = 2;

export interface FrameTick { x: number; n: number; t: number }

const span = (v: View) => v.width * v.spp;

/** Whether the frame rulers show for this view. */
export const showFrameRulers = (v: View) => span(v) < FRAME_RULER_SECS;

/** Ticks every `step` seconds from `origin` inside the view (at most 400). */
export function frameTicks(v: View, step: number, origin = 0): FrameTick[] {
  if (!(step > 0)) return [];
  const out: FrameTick[] = [];
  const end = v.start + span(v);
  let n = Math.ceil((v.start - origin) / step - 1e-9);
  for (let t = origin + n * step; t <= end + 1e-9 && out.length < 400; n++, t = origin + n * step) {
    if (t < v.start - 1e-9) continue;
    out.push({ x: (t - v.start) / v.spp, n, t });
  }
  return out;
}

/** Both rulers, or null above the threshold: audio frames of `frameSecs`
 * (1024 / 48000 for AAC), video frames of `fps` from the video's `delay`. */
export function frameRulers(v: View, frameSecs: number | null | undefined, fps: number | null | undefined, delay = 0): { audio: FrameTick[]; video: FrameTick[] } | null {
  if (!showFrameRulers(v)) return null;
  return {
    audio: frameSecs ? frameTicks(v, frameSecs) : [],
    video: fps ? frameTicks(v, 1 / fps, -delay) : [],
  };
}

/** "0.000 – 0.300 s / 1 px ≈ 19 samples". */
export function scaleWords(v: View, rate = 48000): string {
  const end = v.start + span(v);
  const per = v.spp * rate;
  const px = per >= 10 ? Math.round(per).toString() : per >= 1 ? per.toFixed(1) : per.toFixed(2);
  return `${v.start.toFixed(3)} – ${end.toFixed(3)} s / 1 px ≈ ${px} samples`;
}
