import { describe, expect, it } from 'vitest';
import { findingChapter, frameIndex, frameWords, sceneShort, stepFrame, thumbCaption, type VFrame } from './chapterframes';

// 23.976 fps, ms timestamps (as an MKV has them).
const frames: VFrame[] = [698, 699, 700, 701, 702, 703].map((n) => ({ n, t: Math.round((n * 1001) / 24) / 1000 }));

describe('frame steps', () => {
  it('lands on the next and the previous frame of the list', () => {
    expect(frames[4].t).toBe(29.279);
    expect(frameIndex(frames, 29.279)).toBe(4);
    expect(stepFrame(frames, 29.279, 1)?.t).toBe(29.321);
    expect(stepFrame(frames, 29.279, -1)?.t).toBe(frames[3].t);
    // Between frames: back goes to the frame the time falls in.
    expect(stepFrame(frames, 29.3, -1)?.t).toBe(29.279);
    expect(stepFrame(frames, 29.3, 1)?.t).toBe(29.321);
  });
  it('asks for more frames at the ends of the list', () => {
    expect(stepFrame(frames, frames[5].t, 1)).toBeNull();
    expect(stepFrame(frames, frames[0].t, -1)).toBeNull();
    expect(stepFrame(frames, 1.0, 1)).toBeNull();
  });
  it('says the frame number and time', () => {
    expect(frameWords(29.279, 24000 / 1001, frames[4])).toBe('frame 702 · 0:00:29.279');
    expect(frameWords(29.279, 24000 / 1001)).toBe('frame 702 · 0:00:29.279');
    expect(frameWords(3600, 25)).toBe('frame 90 000 · 1:00:00.000');
    expect(frameWords(1.5, undefined)).toBe('0:00:01.500');
    expect(thumbCaption({ t: 29.279, n: 702, offset: -2 })).toBe('−2 · 0:00:29.279');
    expect(thumbCaption({ t: 29.279, n: 702, offset: 3, time: '0:00:29.279' })).toBe('+3 · 0:00:29.279');
  });
});

describe('scene check words', () => {
  it('words each row', () => {
    expect(sceneShort({ on_start: true, frames_off: 0, start: 10, words: '' })?.text).toBe('on a scene start');
    expect(sceneShort({ on_start: false, frames_off: 6, start: 29.279, words: '' })).toEqual({ text: '6 frames early', ok: false });
    expect(sceneShort({ on_start: false, frames_off: -1, start: 9, words: '' })?.text).toBe('1 frame late');
    expect(sceneShort({ on_start: false, frames_off: 0, start: null, words: 'mid-scene' })?.text).toBe('mid-scene');
    expect(sceneShort(null)).toBeNull();
  });
  it('finds the chapter of a finding for Go to chapter', () => {
    expect(findingChapter({ severity: 'warn', rule: 'chapter_scene', text: "chapter 2 'Opening' at 0:00:09.800 is 5 frames before the first frame of a scene (0:00:10.000)" })).toBe(2);
    expect(findingChapter({ severity: 'warn', rule: 'chapters', text: 'chapter 2 …' })).toBeNull();
  });
});
