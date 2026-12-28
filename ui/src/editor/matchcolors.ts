// Match colours: a dub's spectrogram and its base's on one grid,
// drawn in one picture. The base's energy in orange, the dub's in blue and
// where both sound at the same time and frequency the match grey: a mostly
// grey picture is in sync; orange and blue fringes side by side are an
// offset; harmonic lines splitting apart with frequency are a wrong speed
// or pitch. Colour-blind safe, the same in the light and dark themes.

export type Rgb = [number, number, number];

export const MATCH_COLOURS = {
  base: [0xe8, 0x89, 0x2b] as Rgb,
  dub: [0x3d, 0x8b, 0xd9] as Rgb,
  match: [0x9a, 0x9a, 0x9a] as Rgb,
};

/** A spectrogram byte (0 = −90 dBFS, 255 = 0 dBFS) as a level 0…1: the
 * spectrogram view's own brightness (the core's `match_level`). */
export function level(byte: number): number {
  return Math.min(1, Math.max(0, (byte / 255 - 0.25) * 1.4));
}

/** A cell is lit when its brighter side reaches this level (the core's
 * `MATCH_LIT`). */
export const LIT = 0.1;

/** Two levels within this (3 dB on the view's scale) read as the match
 * colour (the core's `MATCH_TOL`); at twice it a cell is all its own
 * side's colour. */
export const TOL = (3 * 1.4) / 90;

/** How much of a cell is its brighter side's own colour (0 = all match,
 * 1 = all base or dub): the level difference against 2 × `TOL`. */
function own(b: number, d: number): number {
  return Math.min(1, Math.abs(b - d) / (2 * TOL));
}

/** One cell's colour over `bg`: the brighter side's level sets how far
 * from the background; equal levels read as the match grey, a difference
 * of 6 dB or more as the base's orange or the dub's blue. */
export function cellColour(b: number, d: number, bg: Rgb): Rgb {
  const w = Math.max(b, d);
  const c = own(b, d);
  const side = b >= d ? MATCH_COLOURS.base : MATCH_COLOURS.dub;
  return [0, 1, 2].map((i) => Math.round(bg[i] + w * ((1 - c) * MATCH_COLOURS.match[i] + c * side[i] - bg[i]))) as Rgb;
}

/** What a cell shows: nothing, the base only, the dub only, or mostly the match. */
export function cellKind(b: number, d: number): 'none' | 'base' | 'dub' | 'match' {
  const hi = Math.max(b, d);
  if (hi < LIT) return 'none';
  if (Math.abs(b - d) <= TOL) return 'match';
  return b > d ? 'base' : 'dub';
}

/** The share of lit cells drawn mostly grey (the core's `match_share`). */
export function matchShare(base: Uint8Array, dub: Uint8Array): number | null {
  let lit = 0;
  let grey = 0;
  for (let i = 0; i < Math.min(base.length, dub.length); i++) {
    const k = cellKind(level(base[i]), level(dub[i]));
    if (k === 'none') continue;
    lit++;
    if (k === 'match') grey++;
  }
  return lit ? grey / lit : null;
}

/** One cell as a colour with coverage (the brighter side's level): drawn
 * over the lane it gives `cellColour` on that background, so the lane
 * keeps its theme. */
export function cellRgba(b: number, d: number): [number, number, number, number] {
  const w = Math.max(b, d);
  if (w <= 0) return [0, 0, 0, 0];
  const c = own(b, d);
  const side = b >= d ? MATCH_COLOURS.base : MATCH_COLOURS.dub;
  const mix = [0, 1, 2].map((i) => Math.round((1 - c) * MATCH_COLOURS.match[i] + c * side[i]));
  return [mix[0], mix[1], mix[2], Math.round(w * 255)];
}

/** An RGBA image of `cols × bins` cells (column-major, low band first, as
 * the core sends them), top row = the highest band, to draw over the lane. */
export function matchImage(base: Uint8Array, dub: Uint8Array, cols: number, bins: number): Uint8ClampedArray {
  const px = new Uint8ClampedArray(cols * bins * 4);
  for (let k = 0; k < cols; k++)
    for (let j = 0; j < bins; j++) {
      const i = k * bins + j;
      const c = cellRgba(level(base[i] ?? 0), level(dub[i] ?? 0));
      px.set(c, ((bins - 1 - j) * cols + k) * 4);
    }
  return px;
}

/** The legend at the lane head. */
export const LEGEND: { kind: 'base' | 'dub' | 'match'; words: string }[] = [
  { kind: 'base', words: 'base only' },
  { kind: 'dub', words: 'dub only' },
  { kind: 'match', words: 'both — in sync' },
];

/** The legend's words ("orange base only · blue dub only · grey both — in sync"). */
export function legendWords(): string {
  const name = { base: 'orange', dub: 'blue', match: 'grey' };
  return LEGEND.map((l) => `${name[l.kind]} ${l.words}`).join(' · ');
}
