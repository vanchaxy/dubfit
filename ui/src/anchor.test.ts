import { describe, expect, it } from 'vitest';
import { anchorPos } from './anchor';

const win = { w: 1600, h: 1000 };

describe('menus open under their button', () => {
  it('under the button, left edges together', () => {
    // The Lanes ▾ button in the middle of Check's toolbar.
    expect(anchorPos({ left: 900, right: 960, top: 40, bottom: 66 }, { w: 280, h: 240 }, win)).toEqual({ left: 900, top: 70, maxHeight: 922 });
  });
  it('kept inside the window near the right edge, never at the window edge far from its button', () => {
    const p = anchorPos({ left: 1500, right: 1560, top: 40, bottom: 66 }, { w: 280, h: 240 }, win);
    expect(p.left).toBe(1600 - 280 - 8);
    expect(p.left + 280).toBeGreaterThan(1500);
  });
  it('right edges together with end', () => {
    expect(anchorPos({ left: 900, right: 960, top: 40, bottom: 66 }, { w: 280, h: 240 }, win, 'end').left).toBe(680);
  });
  it('above the button when there is no room below (a button in the selection bar near the bottom)', () => {
    const p = anchorPos({ left: 100, right: 200, top: 900, bottom: 926 }, { w: 300, h: 400 }, win);
    expect(p.top).toBe(900 - 4 - 400);
    expect(anchorPos({ left: 100, right: 200, top: 900, bottom: 926 }, { w: 300, h: 40 }, win).top).toBe(930);
  });
});
