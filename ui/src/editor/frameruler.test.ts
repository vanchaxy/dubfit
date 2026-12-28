import { describe, expect, it } from 'vitest';
import { FRAME_RULER_SECS, frameRulers, frameTicks, scaleWords, showFrameRulers } from './frameruler';

const view = (start: number, secs: number, width = 760) => ({ start, spp: secs / width, width });

describe('frame rulers', () => {
  it('show only below 2 s on screen', () => {
    expect(FRAME_RULER_SECS).toBe(2);
    expect(showFrameRulers(view(0, 0.3))).toBe(true);
    expect(showFrameRulers(view(0, 1.999))).toBe(true);
    expect(showFrameRulers(view(0, 2))).toBe(false);
    expect(frameRulers(view(0, 6), 1024 / 48000, 24000 / 1001)).toBeNull();
  });

  it('puts AAC frames at 48 kHz and video frames at 23.976 fps', () => {
    const r = frameRulers(view(0, 0.3), 1024 / 48000, 24000 / 1001)!;
    // 0, 21.333, … 298.667 ms: 15 audio frames; 0, 41.708, … 291.958 ms: 8 video frames.
    expect(r.audio).toHaveLength(15);
    expect(r.audio[1].t).toBeCloseTo(0.021333, 5);
    expect(r.audio[9].t).toBeCloseTo(0.192, 6);
    expect(r.audio[9].x).toBeCloseTo((0.192 / 0.3) * 760, 6);
    expect(r.video).toHaveLength(8);
    expect(r.video[1].t).toBeCloseTo(1001 / 24000, 6);
    expect(r.video[7].n).toBe(7);
  });

  it('numbers frames from the start of the track, not of the view', () => {
    const t = frameTicks(view(10, 0.1), 1024 / 48000);
    expect(t[0].n).toBe(469);
    expect(t[0].t).toBeGreaterThanOrEqual(10);
    // A video delay moves the video frames.
    expect(frameTicks(view(0, 0.1), 0.04, -0.01)[0].t).toBeCloseTo(0.03, 9);
  });

  it('states the scale', () => {
    expect(scaleWords(view(0, 0.3))).toBe('0.000 – 0.300 s / 1 px ≈ 19 samples');
    expect(scaleWords(view(1, 0.01, 1000))).toBe('1.000 – 1.010 s / 1 px ≈ 0.48 samples');
  });
});
