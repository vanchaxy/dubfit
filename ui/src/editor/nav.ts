// Editor navigation: the overview strip's window, start / end /
// first and last second views, wheel steps, typed times and frame nudges
// of the selection. Pure, tested in nav.test.ts.

import { clamp, endOf, fit, type View } from './timemap';

/** The overview's window over a strip `w` px wide: left and width in px. */
export function overviewWindow(v: View, duration: number, w: number): { left: number; width: number } {
  const d = Math.max(duration, 1e-9);
  return { left: (v.start / d) * w, width: Math.max(3, ((endOf(v) - v.start) / d) * w) };
}

/** The view after dragging the overview's window by `dx` px (span kept). */
export function dragWindow(v: View, duration: number, w: number, dx: number): View {
  return clamp({ ...v, start: v.start + (dx / Math.max(w, 1)) * duration }, duration);
}

/** The view centred on the time under `x` of the overview strip. */
export function centreAt(v: View, duration: number, w: number, x: number): View {
  const t = (x / Math.max(w, 1)) * duration;
  return clamp({ ...v, start: t - (v.width * v.spp) / 2 }, duration);
}

/** The view at the start or the end, keeping the zoom. */
export function toStart(v: View, duration: number): View {
  return clamp({ ...v, start: 0 }, duration);
}
export function toEnd(v: View, duration: number): View {
  return clamp({ ...v, start: duration - v.width * v.spp }, duration);
}

/** The first or the last `secs` of the episode in the width. */
export function firstSecond(v: View, duration: number, secs = 1): View {
  return clamp({ ...v, start: 0, spp: Math.min(secs, duration) / Math.max(v.width, 1) }, duration);
}
export function lastSecond(v: View, duration: number, secs = 1): View {
  const span = Math.min(secs, duration);
  return clamp({ ...v, start: duration - span, spp: span / Math.max(v.width, 1) }, duration);
}

export const whole = (v: View, duration: number): View => fit(v.width, duration);

/** A wheel step scrolls 10 % of the visible span per notch (100 delta). */
export function wheelScroll(v: View, duration: number, delta: number): View {
  const span = v.width * v.spp;
  return clamp({ ...v, start: v.start + (delta / 100) * span * 0.1 }, duration);
}

/** "1:02:03.456", "2:03.5", "123.25", "0.128" → seconds; null when not a time. */
export function parseTime(s: string): number | null {
  const t = s.trim().replace(',', '.');
  if (!/^\d+(:\d{1,2}){0,2}(\.\d+)?$/.test(t)) return null;
  const parts = t.split(':').map(Number);
  let secs = 0;
  for (const p of parts) secs = secs * 60 + p;
  return Number.isFinite(secs) ? secs : null;
}

/** `x` moved `n` lines of a grid of `step` seconds; off the grid, the
 * first step lands on the grid in that direction (a selection
 * moved to a dub with other frames steps onto that dub's frames). */
function onGrid(x: number, n: number, step: number): number {
  const i = x / step;
  const k = n > 0 ? Math.floor(i + 1e-6) + n : n < 0 ? Math.ceil(i - 1e-6) + n : Math.round(i);
  return Math.round(k * step * 1e12) / 1e12;
}

/** The selection with its end (or start) moved by `frames` frames of
 * `step` seconds (the grid track's audio frame, or one sample) onto that
 * grid; never shorter than one step, never before 0. */
export function nudgeEdge(sel: { a: number; b: number }, edge: 'a' | 'b', frames: number, step: number): { a: number; b: number } {
  if (edge === 'b') return { a: sel.a, b: Math.max(sel.a + step, onGrid(sel.b, frames, step)) };
  return { a: Math.max(0, Math.min(sel.b - step, onGrid(sel.a, frames, step))), b: sel.b };
}

/** What ←/→ do in the editor: Ctrl moves the selected boundary or
 * region start (an edit), otherwise a selection's end (Shift: its start),
 * else the playhead. A selected region's own selection counts as a
 * selection, so plain arrows never edit the dub. */
export function arrowTarget(k: { ctrl: boolean; shift: boolean }, hasSel: boolean, editableRegion: boolean): 'boundary' | 'none' | 'a' | 'b' | 'playhead' {
  if (k.ctrl) return editableRegion ? 'boundary' : 'none';
  if (hasSel) return k.shift ? 'a' : 'b';
  return 'playhead';
}
