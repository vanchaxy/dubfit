import { describe, expect, it } from 'vitest';
import { cellColour, cellKind, cellRgba, legendWords, level, MATCH_COLOURS, matchImage, matchShare, type Rgb } from './matchcolors';

const DARK: Rgb = [0x14, 0x16, 0x1a];
const LIGHT: Rgb = [0xff, 0xff, 0xff];

describe('match colours', () => {
  it('base only → base colour, dub only → dub colour, both → match, silence → background', () => {
    for (const bg of [DARK, LIGHT]) {
      expect(cellColour(1, 0, bg)).toEqual(MATCH_COLOURS.base);
      expect(cellColour(0, 1, bg)).toEqual(MATCH_COLOURS.dub);
      expect(cellColour(1, 1, bg)).toEqual(MATCH_COLOURS.match);
      expect(cellColour(0, 0, bg)).toEqual(bg);
    }
  });
  it('the same mapping in both themes: only the background differs', () => {
    expect(cellKind(1, 0)).toBe('base');
    expect(cellKind(0.2, 0.9)).toBe('dub');
    expect(cellKind(0.8, 0.77)).toBe('match');
    expect(cellKind(0.8, 0.6)).toBe('base');
    expect(cellKind(0.05, 0.02)).toBe('none');
    // 6 dB or more apart: all the brighter side's colour.
    expect(cellColour(0.9, 0.9 - (6 * 1.4) / 90, DARK)).toEqual(cellColour(0.9, 0, DARK));
    // Half levels: halfway from each background to the colour.
    const d = cellColour(0.5, 0.5, DARK);
    const l = cellColour(0.5, 0.5, LIGHT);
    for (let i = 0; i < 3; i++) {
      expect(d[i]).toBe(Math.round(DARK[i] + 0.5 * (MATCH_COLOURS.match[i] - DARK[i])));
      expect(l[i]).toBe(Math.round(LIGHT[i] + 0.5 * (MATCH_COLOURS.match[i] - LIGHT[i])));
    }
  });
  it('levels follow the spectrogram view: nothing below a quarter, full near the top', () => {
    expect(level(0)).toBe(0);
    expect(level(60)).toBe(0);
    expect(level(255)).toBe(1);
  });
  it('the grey share counts lit cells drawn mostly in both', () => {
    expect(matchShare(new Uint8Array([255, 255, 0, 0, 200]), new Uint8Array([255, 0, 255, 0, 198]))).toBeCloseTo(2 / 4);
    expect(matchShare(new Uint8Array([0]), new Uint8Array([0]))).toBeNull();
  });
  it('the image puts the low band at the bottom, silence transparent', () => {
    const img = matchImage(new Uint8Array([255, 0]), new Uint8Array([0, 0]), 1, 2);
    expect(Array.from(img.slice(4, 8))).toEqual([...MATCH_COLOURS.base, 255]);
    expect(Array.from(img.slice(0, 4))).toEqual([0, 0, 0, 0]);
  });
  it('drawn over either theme, a cell gives its colour on that background', () => {
    for (const bg of [DARK, LIGHT])
      for (const [b, d] of [[0.7, 0.2], [0.3, 0.9], [0.6, 0.6], [0.4, 0], [0.7, 0.66]]) {
        const [r, g, bl, a] = cellRgba(b, d);
        const over = [r, g, bl].map((c, i) => Math.round(bg[i] + (a / 255) * (c - bg[i])));
        const want = cellColour(b, d, bg);
        over.forEach((x, i) => expect(Math.abs(x - want[i])).toBeLessThanOrEqual(2));
      }
  });
  it('the legend names the three colours', () => {
    expect(legendWords()).toBe('orange base only · blue dub only · grey both — in sync');
  });
});
