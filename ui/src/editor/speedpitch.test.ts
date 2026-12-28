import { describe, expect, it } from 'vitest';
import { dialogRatio, measuredBadge, pitchLine, preselect, shownWay, spectralLine, WAYS, wayCaption, type PitchAnswer } from './speedpitch';

const a = (suggest: PitchAnswer['suggest'], m: number | null, conf = 0.9): PitchAnswer => ({
  suggest, measured_semitones: m, expected_semitones: 0.725, confidence: conf, frames_used: 60, words: `words ${suggest}`,
});

describe('Speed / tempo dialog: the measured pitch', () => {
  it('reads the ratio from fps or a typed ratio', () => {
    expect(dialogRatio({ how: 'fps', from: '25', to: '23.976' })).toBeCloseTo(1.04271, 5);
    expect(dialogRatio({ how: 'fps', from: '23.976', to: '25' })).toBeCloseTo(0.95904, 5);
    expect(dialogRatio({ how: 'ratio', ratio: 1.001 })).toBe(1.001);
    expect(dialogRatio({ how: 'ratio', ratio: Number.NaN })).toBeNull();
  });
  it('preselects Speed for a pitch that moved and Tempo for a corrected one; nothing when uncertain', () => {
    expect(preselect(a('speed', 0.72))).toEqual({ tempo: false });
    expect(preselect(a('tempo', 0.01))).toEqual({ tempo: true });
    expect(preselect(a('uncertain', 0.4))).toBeNull();
    expect(preselect(null)).toBeNull();
  });
  it('shows the value, the confidence and uncertain', () => {
    expect(pitchLine(a('speed', 0.72), 'idle')).toEqual({ text: 'words speed · 90 % sure', cls: 'ok' });
    expect(pitchLine(a('uncertain', null, 0), 'idle')).toEqual({ text: 'words uncertain', cls: 'warn' });
    expect(pitchLine(null, 'measuring').text).toMatch(/^Measuring/);
    expect(pitchLine(null, 'failed', 'select a range').text).toBe('Pitch not measured: select a range');
    expect(measuredBadge(a('tempo', 0), true)).toBe('measured');
    expect(measuredBadge(a('tempo', 0), false)).toBe('');
    expect(measuredBadge(a('uncertain', 0), true)).toBe('');
  });
});

describe('Speed / tempo dialog: the second opinion and the match picture', () => {
  it('preselects what the core decided after the spectrum', () => {
    expect(preselect({ ...a('uncertain', 0.4), preselect: 'tempo' })).toEqual({ tempo: true });
    expect(preselect({ ...a('speed', 0.5), preselect: null })).toBeNull();
    expect(preselect({ ...a('speed', 0.72), preselect: 'speed' })).toEqual({ tempo: false });
  });
  it('shows the spectral line, warning when it disagrees or can\'t tell', () => {
    expect(spectralLine(a('speed', 0.72))).toBeNull();
    const agree = { ...a('uncertain', 0.4), preselect: 'speed' as const, spectral: { speed: 1, tempo: 2, winner: 'speed' as const, closer: 0.5 }, spectral_words: 'Spectrum lines up with Speed change (50 % closer)' };
    expect(spectralLine(agree)).toEqual({ text: 'Spectrum lines up with Speed change (50 % closer)', cls: 'ok' });
    const differ = { ...agree, suggest: 'tempo' as const, preselect: null, spectral_words: 'The pitch says Tempo change, the spectrum lines up with Speed change (50 % closer) — listen and choose' };
    expect(spectralLine(differ)?.cls).toBe('warn');
    expect(spectralLine({ ...agree, spectral: { ...agree.spectral, winner: null }, spectral_words: "Spectrum can't tell either" })?.cls).toBe('warn');
  });
  it('the switch has three ways; hovering an option previews it, the picked choice stays', () => {
    expect(WAYS.map((w) => w.name)).toEqual(['Speed change', 'Tempo change', 'As is']);
    // Nothing hovered or switched: the chosen option.
    expect(shownWay(null, null, false)).toBe('speed');
    expect(shownWay(null, null, true)).toBe('tempo');
    // Hover previews; leaving goes back to the switch's choice.
    expect(shownWay('tempo', 'as_is', false)).toBe('tempo');
    expect(shownWay(null, 'as_is', false)).toBe('as_is');
    expect(wayCaption('as_is')).toMatch(/^As is/);
    expect(wayCaption('speed')).toMatch(/grey harmonic lines/);
  });
});
