// Time ↔ pixel mapping of the timeline: a view is the time at the left
// edge and the seconds per pixel; zoom goes from the whole film to single
// samples. Pure, tested in timemap.test.ts.

export interface View {
  /** Output second at x = 0. */
  start: number;
  /** Seconds per pixel. */
  spp: number;
  /** Lane body width in pixels. */
  width: number;
}

export const SAMPLE = 1 / 48000;
/** Deepest zoom: 1/16 sample per pixel. */
export const MIN_SPP = SAMPLE / 16;

export const tToX = (v: View, t: number) => (t - v.start) / v.spp;
export const xToT = (v: View, x: number) => v.start + x * v.spp;
export const endOf = (v: View) => v.start + v.width * v.spp;

/** Keeps the view inside [0, duration] (or at 0 when it all fits). */
export function clamp(v: View, duration: number): View {
  const maxSpp = Math.max(duration, 1) / Math.max(v.width, 1);
  const spp = Math.min(Math.max(v.spp, MIN_SPP), maxSpp * 1.02);
  const span = spp * v.width;
  const start = Math.min(Math.max(0, v.start), Math.max(0, duration - span));
  return { ...v, spp, start };
}

/** The whole film in the width. */
export function fit(width: number, duration: number): View {
  return clamp({ start: 0, spp: Math.max(duration, 1) / Math.max(width, 1), width }, duration);
}

/** Zooms by `factor` (< 1 = in) keeping time `at` under the same pixel. */
export function zoomAt(v: View, factor: number, at: number, duration: number): View {
  const x = tToX(v, at);
  const spp = v.spp * factor;
  return clamp({ ...v, spp, start: at - x * spp }, duration);
}

/** `[a, b]` with `context` seconds on each side. */
/** Zooms to `[a, b]` with `context` seconds on each side (2 s). */
export function zoomTo(v: View, a: number, b: number, duration: number, context = 2): View {
  const s = Math.max(0, a - context);
  const e = b + context;
  return clamp({ ...v, start: s, spp: Math.max((e - s) / Math.max(v.width, 1), MIN_SPP) }, duration);
}

/** Scrolls so `t` is visible (follow playhead), paging by 80 %. */
export function follow(v: View, t: number, duration: number): View {
  const e = endOf(v);
  if (t >= v.start && t <= e - v.width * v.spp * 0.05) return v;
  return clamp({ ...v, start: t - v.width * v.spp * 0.1 }, duration);
}

/** Snaps `t` to a grid of `grid` seconds (none for 0). */
export const snap = (t: number, grid: number) => (grid > 0 ? Math.round(t / grid) * grid : t);

const STEPS = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];

/** Ruler ticks: a "nice" step leaving at least `minPx` between labels. */
export function ticks(v: View, minPx = 90): { t: number; x: number }[] {
  const want = v.spp * minPx;
  const step = STEPS.find((s) => s >= want) ?? 3600;
  const out: { t: number; x: number }[] = [];
  const first = Math.ceil(v.start / step) * step;
  for (let t = first; t <= endOf(v) + 1e-9; t += step) out.push({ t: +t.toFixed(6), x: tToX(v, t) });
  return out;
}

/** The ruler's labels: whole seconds while every tick is on a whole
 * second, else with milliseconds (a step under 1 s never repeats a label). */
export function rulerLabels(v: View, minPx = 90): { t: number; x: number; text: string }[] {
  const ks = ticks(v, minPx);
  const fine = ks.some((k) => Math.abs(k.t - Math.round(k.t)) > 1e-6);
  return ks.map((k) => ({ ...k, text: tc(k.t, fine) }));
}

/** h:mm:ss.mmm. */
export function tc(t: number, ms = true): string {
  const neg = t < 0;
  const total = Math.round(Math.abs(t) * 1000);
  const h = Math.floor(total / 3600000);
  const m = Math.floor(total / 60000) % 60;
  const s = Math.floor(total / 1000) % 60;
  const f = total % 1000;
  const base = `${neg ? '−' : ''}${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  return ms ? `${base}.${String(f).padStart(3, '0')}` : base;
}

/** "60 s visible", "1.2 ms visible", "the whole film". */
export function spanWords(v: View): string {
  const s = v.width * v.spp;
  if (s >= 120) return `${Math.round(s / 60)} min visible`;
  if (s >= 1) return `${+s.toFixed(1)} s visible`;
  if (s * 48000 < 2000) return `${Math.max(1, Math.round(s * 48000))} samples visible`;
  return `${+(s * 1000).toFixed(1)} ms visible`;
}
