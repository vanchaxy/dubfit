import { describe, expect, it } from 'vitest';
import { arrowTarget, centreAt, dragWindow, firstSecond, lastSecond, nudgeEdge, overviewWindow, parseTime, toEnd, toStart, wheelScroll } from './nav';

describe('editor navigation', () => {
  const D = 1436;
  const v = { start: 605, spp: 0.01, width: 900 }; // 9 s visible

  it('places the overview window and drags it keeping the span', () => {
    const w = overviewWindow(v, D, 908);
    expect(w.left).toBeCloseTo(382.5, 1);
    expect(w.width).toBeGreaterThanOrEqual(3);
    const d = dragWindow(v, D, 908, 90.8);
    expect(d.start).toBeCloseTo(605 + 143.6, 1);
    expect(d.spp).toBe(v.spp);
    expect(dragWindow(v, D, 908, 10000).start).toBeCloseTo(D - 9, 5);
    expect(centreAt(v, D, 908, 454).start).toBeCloseTo(718 - 4.5, 5);
  });

  it('jumps to the start, the end and the first / last second', () => {
    expect(toStart(v, D).start).toBe(0);
    expect(toEnd(v, D).start).toBeCloseTo(D - 9, 5);
    const f = firstSecond(v, D);
    expect(f.start).toBe(0);
    expect(f.spp * f.width).toBeCloseTo(1, 6);
    const l = lastSecond(v, D);
    expect(l.start).toBeCloseTo(D - 1, 6);
  });

  it('scrolls by wheel notches', () => {
    expect(wheelScroll(v, D, 100).start).toBeCloseTo(605.9, 6);
    expect(wheelScroll(v, D, -100).start).toBeCloseTo(604.1, 6);
    expect(wheelScroll({ ...v, start: 0 }, D, -300).start).toBe(0);
  });

  it('parses typed times and nudges the selection by frames', () => {
    expect(parseTime('0:10:07.000')).toBe(607);
    expect(parseTime('10:07.5')).toBe(607.5);
    expect(parseTime('0,128')).toBeCloseTo(0.128, 9);
    expect(parseTime('1:2:3')).toBe(3723);
    expect(parseTime('abc')).toBeNull();
    expect(parseTime('1:')).toBeNull();
    expect(nudgeEdge({ a: 0, b: 0.128 }, 'b', 1, 0.032)).toEqual({ a: 0, b: 0.16 });
    expect(nudgeEdge({ a: 0, b: 0.032 }, 'b', -1, 0.032)).toEqual({ a: 0, b: 0.032 });
    expect(nudgeEdge({ a: 0.064, b: 0.128 }, 'a', -5, 0.032)).toEqual({ a: 0, b: 0.128 });
    expect(nudgeEdge({ a: 0, b: 0.128 }, 'a', 1, 1 / 48000).a).toBeCloseTo(1 / 48000, 12);
  });
});

describe('arrow keys', () => {
  it('plain ←/→ move the selection end, Shift its start, even with a region selected', () => {
    expect(arrowTarget({ ctrl: false, shift: false }, true, true)).toBe('b');
    expect(arrowTarget({ ctrl: false, shift: true }, true, true)).toBe('a');
    expect(arrowTarget({ ctrl: false, shift: false }, true, false)).toBe('b');
  });
  it('only Ctrl moves a boundary (an edit)', () => {
    expect(arrowTarget({ ctrl: true, shift: false }, true, true)).toBe('boundary');
    expect(arrowTarget({ ctrl: true, shift: false }, true, false)).toBe('none');
  });
  it('no selection: the playhead', () => {
    expect(arrowTarget({ ctrl: false, shift: false }, false, false)).toBe('playhead');
  });
});
