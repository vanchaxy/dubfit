import { beforeEach, describe, expect, it } from 'vitest';
import { _resetUnit, available, codecWord, ctxOf, format, fpsRational, hms, lengthText, loadUnit, offsetWords, onUnit, parse, placeValue, rangeError, saveUnit, snapTo, snapTyped, step, unitSecs, type Ctx, type Unit } from './timefield';

const aac48: Ctx = ctxOf({ rate: 48000, fps: 23.976, codec: 'aac' });
const secs = (p: ReturnType<typeof parse>) => ('secs' in p ? p.secs : p.error);

describe('time field units', () => {
  it('the same 192 ms in each unit (AAC 48 kHz on 23.976 fps)', () => {
    expect(format(0.192, 'hms', aac48)).toBe('0:00:00.192');
    expect(format(0.192, 'samples', aac48)).toBe('9216');
    expect(format(0.192, 'vframes', aac48)).toBe('4.6');
    expect(format(0.192, 'aframes', aac48)).toBe('9');
  });

  it('NTSC and PAL frame rates are exact rationals', () => {
    expect(fpsRational(23.976)).toEqual({ num: 24000, den: 1001 });
    expect(fpsRational(23.976023976)).toEqual({ num: 24000, den: 1001 });
    expect(fpsRational(29.97)).toEqual({ num: 30000, den: 1001 });
    expect(fpsRational(59.94)).toEqual({ num: 60000, den: 1001 });
    expect(fpsRational(24)).toEqual({ num: 24, den: 1 });
    expect(fpsRational(25)).toEqual({ num: 25, den: 1 });
    expect(fpsRational(null)).toBeNull();
    expect(fpsRational(0)).toBeNull();
  });

  it('video frames at 23.976, 24, 25 and 29.97 fps', () => {
    const at = (fps: number) => ctxOf({ fps });
    // Frame 24 of 23.976 is 1.001 s.
    expect(format(1.001, 'vframes', at(23.976))).toBe('24');
    expect(secs(parse('24vf', 'hms', at(23.976)))).toBeCloseTo(1.001, 9);
    expect(format(1, 'vframes', at(24))).toBe('24');
    expect(format(1, 'vframes', at(25))).toBe('25');
    expect(format(0.04, 'vframes', at(25))).toBe('1');
    expect(format(1.001, 'vframes', at(29.97))).toBe('30');
    expect(secs(parse('30', 'vframes', at(29.97)))).toBeCloseTo(1.001, 9);
  });

  it('samples at 44.1 and 48 kHz', () => {
    const c44 = ctxOf({ rate: 44100 });
    expect(format(1, 'samples', c44)).toBe('44100');
    expect(format(0.5, 'samples', aac48)).toBe('24000');
    expect(secs(parse('22050smp', 'hms', c44))).toBe(0.5);
    expect(secs(parse('9216', 'samples', aac48))).toBe(0.192);
  });

  it('audio frames: AC-3 / E-AC-3 1536, AAC 1024, DTS 512, Opus 960 samples, at any rate', () => {
    expect(unitSecs('aframes', ctxOf({ codec: 'ac3' }))).toBeCloseTo(0.032, 9);
    expect(unitSecs('aframes', ctxOf({ codec: 'E-AC-3' }))).toBeCloseTo(0.032, 9);
    expect(unitSecs('aframes', ctxOf({ codec: 'aac' }))).toBeCloseTo(0.021333, 6);
    expect(unitSecs('aframes', ctxOf({ codec: 'dts' }))).toBeCloseTo(0.010667, 6);
    expect(unitSecs('aframes', ctxOf({ codec: 'opus' }))).toBeCloseTo(0.02, 9);
    expect(unitSecs('aframes', ctxOf({ rate: 44100, codec: 'aac' }))).toBeCloseTo(1024 / 44100, 9);
    expect(format(0.192, 'aframes', ctxOf({ codec: 'ac3' }))).toBe('6');
    expect(format(0.192, 'aframes', ctxOf({ codec: 'dts' }))).toBe('18');
    // A frame length given in seconds (the timeline's frame_secs).
    expect(ctxOf({ frameSecs: 0.032 }).frameSamples).toBe(1536);
    expect(codecWord(1024)).toBe('AAC');
    expect(codecWord(1536)).toBe('AC-3');
  });

  it('round trips: format then parse gives the value back on the grid', () => {
    const c25 = ctxOf({ rate: 44100, fps: 25, codec: 'ac3' });
    for (const c of [aac48, c25]) {
      for (const u of ['hms', 'samples', 'vframes', 'aframes'] as Unit[]) {
        for (const n of [0, 1, 7, 1234]) {
          const t = n * unitSecs(u, c);
          expect(secs(parse(format(t, u, c), u, c))).toBeCloseTo(t, 6);
        }
      }
    }
    expect(secs(parse(format(3723.456, 'hms', aac48), 'hms', aac48))).toBe(3723.456);
  });

  it('reads every typed form, shown back in the field unit', () => {
    expect(secs(parse('0.192', 'hms', aac48))).toBe(0.192);
    expect(secs(parse('0:00.192', 'hms', aac48))).toBe(0.192);
    expect(secs(parse('0:00:00.192', 'hms', aac48))).toBe(0.192);
    expect(secs(parse('1:02:03.5', 'hms', aac48))).toBe(3723.5);
    expect(secs(parse('192ms', 'hms', aac48))).toBe(0.192);
    expect(secs(parse('9216smp', 'aframes', aac48))).toBe(0.192);
    expect(secs(parse('9af', 'hms', aac48))).toBe(0.192);
    expect(secs(parse('4vf', 'hms', aac48))).toBeCloseTo(4 * 1001 / 24000, 9);
    // A plain number is in the field's unit.
    expect(secs(parse('9', 'aframes', aac48))).toBe(0.192);
    expect(format(secs(parse('9af', 'samples', aac48)) as number, 'samples', aac48)).toBe('9216');
  });

  it('refuses bad input with the reason', () => {
    expect(parse('', 'hms', aac48)).toEqual({ error: expect.stringContaining('Type a time') });
    expect(parse('abc', 'hms', aac48)).toHaveProperty('error');
    expect(parse('1:2:3:4', 'hms', aac48)).toHaveProperty('error');
    expect(parse('0:75.000', 'hms', aac48)).toEqual({ error: 'Minutes and seconds go up to 59' });
    expect(parse('-1.0', 'hms', aac48)).toEqual({ error: 'A time here cannot be negative' });
    expect(parse('4vf', 'hms', ctxOf({}))).toEqual({ error: expect.stringContaining('No video') });
  });

  it('negative values are offsets: late / early', () => {
    expect(secs(parse('−3.430', 'hms', aac48, true))).toBe(-3.43);
    expect(format(-3.43, 'hms', aac48)).toBe('−0:00:03.430');
    expect(offsetWords(-3.43)).toBe('late 3.430');
    expect(offsetWords(0.23)).toBe('early 0.230');
    expect(offsetWords(0)).toBe('in sync');
  });

  it('◂ / ▸ step one unit, Shift ten, landing on the grid', () => {
    expect(step(0.192, 'hms', aac48, 1)).toBe(0.193);
    expect(step(0.192, 'hms', aac48, -10)).toBe(0.182);
    expect(step(0.192, 'samples', aac48, 1)).toBeCloseTo(9217 / 48000, 9);
    expect(step(0.192, 'aframes', aac48, 1)).toBeCloseTo(10 * 1024 / 48000, 9);
    expect(step(0.192, 'aframes', aac48, -9)).toBe(0);
    // Off the grid (4.6 video frames): ▸ goes to 5, ◂ to 4.
    expect(format(step(0.192, 'vframes', aac48, 1), 'vframes', aac48)).toBe('5');
    expect(format(step(0.192, 'vframes', aac48, -1), 'vframes', aac48)).toBe('4');
    expect(step(1, 'vframes', ctxOf({ fps: 25 }), 10)).toBeCloseTo(1.4, 9);
  });

  it('the wheel over a digit changes that digit', () => {
    const t = '0:01:23.456';
    expect(placeValue(t, 0, 'hms', aac48)).toBe(3600);
    expect(placeValue(t, 2, 'hms', aac48)).toBe(600);
    expect(placeValue(t, 3, 'hms', aac48)).toBe(60);
    expect(placeValue(t, 5, 'hms', aac48)).toBe(10);
    expect(placeValue(t, 6, 'hms', aac48)).toBe(1);
    expect(placeValue(t, 8, 'hms', aac48)).toBeCloseTo(0.1, 9);
    expect(placeValue(t, 10, 'hms', aac48)).toBeCloseTo(0.001, 9);
    expect(placeValue(t, 1, 'hms', aac48)).toBeNull();
    expect(placeValue('9216', 0, 'samples', aac48)).toBeCloseTo(1000 / 48000, 9);
    expect(placeValue('9216', 3, 'samples', aac48)).toBeCloseTo(1 / 48000, 9);
    expect(placeValue('4.6', 2, 'vframes', aac48)).toBeCloseTo(0.1 * 1001 / 24000, 9);
  });

  it('a typed time snaps on Enter, Alt+Enter keeps it exact', () => {
    const eac3 = ctxOf({ rate: 48000, fps: 23.976, codec: 'eac3' });
    const snap = { grid: unitSecs('aframes', eac3), what: 'audio frame' };
    // 7.750 s on 32 ms frames: frame 242 starts at 7.744 s.
    expect(snapTyped(7.75, snap, false, 'hms', eac3)).toEqual({ secs: 7.744, caption: '→ 0:00:07.744 (snapped to audio frame 242)' });
    expect(snapTyped(7.75, snap, false, 'aframes', eac3).caption).toBe('→ 242 (snapped to audio frame 242)');
    expect(snapTyped(7.75, snap, true, 'hms', eac3)).toEqual({ secs: 7.75, caption: 'kept exact · 6 ms off the audio frame grid — the audio frame holding it is re-encoded (32 ms)' });
    // On the grid already, or Snap off: as typed, nothing to say.
    expect(snapTyped(7.744, snap, false, 'hms', eac3)).toEqual({ secs: 7.744, caption: null });
    expect(snapTyped(7.75, null, false, 'hms', eac3)).toEqual({ secs: 7.75, caption: null });
    // The video frame grid (23.976 fps): frame 186 is 7.758 s.
    const v = { grid: 1001 / 24000, what: 'video frame' };
    expect(snapTyped(7.75, v, false, 'hms', eac3)).toEqual({ secs: 7.75775, caption: '→ 0:00:07.758 (snapped to video frame 186)' });
    expect(snapTyped(7.75, v, true, 'hms', eac3).caption).toBe('kept exact · 7.75 ms off the video frame grid');
  });

  it('snap words and refused ranges', () => {
    const f = unitSecs('aframes', aac48);
    expect(snapTo(0.19, f, 'audio frame')).toEqual({ secs: 0.192, words: '0.19 → 0.192 (snapped to audio frame 9)' });
    expect(snapTo(0.192, f, 'audio frame').words).toBeNull();
    expect(rangeError(10, 5)).toBe('The end is before the start');
    expect(rangeError(-1, 5)).toBe('A time here cannot be before 0');
    expect(rangeError(10, 2000, 1420)).toBe('Past the end of the episode (0:23:40.000)');
    expect(rangeError(1, 2, 1420)).toBeNull();
    expect(lengthText(10.000, 10.192, 'aframes', aac48)).toBe('9');
  });

  it('video frames need a video; h:mm:ss.mmm stands in', () => {
    const none = ctxOf({});
    expect(available('vframes', none)).toBe(false);
    expect(format(0.192, 'vframes', none)).toBe('0:00:00.192');
    expect(hms(-0.0001)).toBe('0:00:00.000');
  });
});

describe('the remembered unit', () => {
  beforeEach(() => _resetUnit());
  it('is h:mm:ss.mmm by default, kept, and every field hears a change', () => {
    const store: Record<string, string> = {};
    (globalThis as any).localStorage = { getItem: (k: string) => store[k] ?? null, setItem: (k: string, v: string) => { store[k] = v; } };
    expect(loadUnit()).toBe('hms');
    let heard: Unit | null = null;
    const off = onUnit((u) => (heard = u));
    saveUnit('aframes');
    off();
    expect(heard).toBe('aframes');
    _resetUnit();
    expect(loadUnit()).toBe('aframes');
    // A kind of field can keep its own.
    saveUnit('vframes', 'chapter');
    expect(loadUnit('chapter')).toBe('vframes');
    expect(loadUnit()).toBe('aframes');
    delete (globalThis as any).localStorage;
  });
  it('works without storage', () => {
    (globalThis as any).localStorage = { getItem: () => { throw new Error('blocked'); }, setItem: () => { throw new Error('blocked'); } };
    expect(loadUnit()).toBe('hms');
    expect(() => saveUnit('samples')).not.toThrow();
    delete (globalThis as any).localStorage;
  });
});

describe('the millisecond unit', () => {
  const c: Ctx = { rate: 48000, fps: { num: 24000, den: 1001 }, frameSamples: 1024 };
  it('reads and writes "40" in ms, a video frame in v.fr', () => {
    expect(format(0.04, 'ms', c)).toBe('40');
    expect(parse('40', 'ms', c)).toEqual({ secs: 0.04 });
    expect(parse('1vf', 'ms', c)).toEqual({ secs: Math.round((1001 / 24000) * 1e9) / 1e9 });
    expect(unitSecs('ms', c)).toBe(0.001);
    expect(step(0.04, 'ms', c, 1)).toBe(0.041);
    expect(format(1001 / 24000, 'vframes', c)).toBe('1');
  });
  it('is remembered for its own kind of field', () => {
    const store: Record<string, string> = {};
    (globalThis as any).localStorage = { getItem: (k: string) => store[k] ?? null, setItem: (k: string, v: string) => { store[k] = v; } };
    saveUnit('ms', 'tolerance');
    expect(loadUnit('tolerance')).toBe('ms');
    delete (globalThis as any).localStorage;
  });
});

