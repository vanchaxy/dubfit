// A lane's view settings: vertical
// (amplitude) zoom ×1…×32 in half steps of a power of two, the Lin / dB
// view, and the lane's own height. View only: the audio never changes.
// Pure, tested in view.test.ts.

export interface LaneView {
  /** Vertical zoom, 1–32 (absent = 1). */
  zoom?: number;
  /** The dB view (−60…0 dBFS). */
  db?: boolean;
  /** The lane's height set by dragging its bottom edge (absent = default). */
  h?: number;
}

export const ZOOM_MIN = 1;
export const ZOOM_MAX = 32;
/** Slider steps: half powers of two, ×1 … ×32. */
export const ZOOM_STEPS = 10;
export const LANE_H_MIN = 40;
export const LANE_H_MAX = 600;
/** The dB view's floor and the levels its grid marks (dBFS). */
export const DB_FLOOR = -60;
export const DB_GRID = [-6, -20, -40, -60];

export const clampZoom = (z: number) => (Number.isFinite(z) ? Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z)) : 1);

/** Slider position (0…ZOOM_STEPS) of a zoom, and back. */
export const zoomToStep = (z: number) => Math.round(Math.log2(clampZoom(z)) * 2);
export const stepToZoom = (k: number) => clampZoom(2 ** (Math.round(Math.min(ZOOM_STEPS, Math.max(0, k))) / 2));

/** One Ctrl+wheel notch: ×√2 in (dir > 0) or out. */
export const stepZoom = (z: number, dir: number) => stepToZoom(zoomToStep(z) + (dir > 0 ? 1 : -1));

/** "×8", "×1.4", "×23". */
export function zoomWords(z: number): string {
  const v = clampZoom(z);
  return `×${Number.isInteger(v) ? v : v < 10 ? v.toFixed(1) : Math.round(v)}`;
}

/** Fraction of the slider track (0–1) for the fill and knob. */
export const zoomFrac = (z: number) => zoomToStep(z) / ZOOM_STEPS;

/** Height of a level (dBFS) in the dB view as a fraction of the half-lane (0–1). */
export const dbFrac = (db: number) => Math.min(1, Math.max(0, (db - DB_FLOOR) / -DB_FLOOR));

/** The dB view's grid lines on a waveform `height` px tall drawn from `top`:
 * one per level above the midline (labelled) and its mirror below. */
export function dbLines(height: number, top = 6): { y: number; label: string; mirror: boolean }[] {
  const mid = top + height / 2;
  const k = height / 2 - 2;
  const out: { y: number; label: string; mirror: boolean }[] = [];
  for (const d of DB_GRID) {
    const f = dbFrac(d);
    out.push({ y: Math.round(mid - f * k), label: `${d === 0 ? '' : '−'}${Math.abs(d)}`, mirror: false });
    if (f > 0) out.push({ y: Math.round(mid + f * k), label: '', mirror: true });
  }
  return out;
}

export const clampHeight = (h: number) => Math.round(Math.min(LANE_H_MAX, Math.max(LANE_H_MIN, h)));

/** The view of `id` with a change; settings back at their default are dropped. */
export function withView(all: Record<string, LaneView>, id: string, p: Partial<LaneView>): Record<string, LaneView> {
  const v: LaneView = { ...all[id], ...p };
  if (v.zoom !== undefined && clampZoom(v.zoom) === 1) delete v.zoom;
  else if (v.zoom !== undefined) v.zoom = clampZoom(v.zoom);
  if (!v.db) delete v.db;
  if (v.h === undefined || v.h === null) delete v.h;
  else v.h = clampHeight(v.h);
  const out = { ...all };
  if (Object.keys(v).length) out[id] = v;
  else delete out[id];
  return out;
}

/** Every lane back at ×1 (heights and dB views kept). */
export function resetZoom(all: Record<string, LaneView>): Record<string, LaneView> {
  let out = all;
  for (const id of Object.keys(all)) out = withView(out, id, { zoom: 1 });
  return out;
}

export const anyZoomed = (all: Record<string, LaneView>) => Object.values(all).some((v) => (v.zoom ?? 1) !== 1);
