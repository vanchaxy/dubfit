import { describe, expect, it } from 'vitest';
import type { Lane, MapPiece } from './model';
import { NO_SELECTION, selOnWords, selStatus, shortTc, type SelWordsIn } from './selwords';
import { ctxOf } from '../timefield';

const lane = (id: string, kind: Lane['kind'], name: string, fit?: string): Lane => ({ id, group: fit ?? 'base', kind, name, role: '', caption: '', audio: 'ready', collapsed: false, fit });

// StudioA: late 2.79 s, then 3.43 s after the 0.64 s removed at 10:09.195.
const sa: MapPiece[] = [
  { out_a: 0, out_b: 609.195, src_a: 2.79, src_b: 611.985, file_a: 2.79, file_b: 611.985 },
  { out_a: 609.195, out_b: 1400, src_a: 612.625, src_b: 1403.43, file_a: 612.625, file_b: 1403.43 },
];
const lanes = [
  lane('ref', 'reference', 'Japanese'),
  lane('src:sa', 'source', 'StudioA', 'sa'), lane('res:sa', 'result', 'StudioA', 'sa'),
  ...['a', 'b', 'c', 'd', 'e', 'f', 'g'].map((x) => lane(`res:${x}`, 'result', `Dub ${x}`, x)),
  lane('sub:1', 'subtitles', 'Ukrainian Forced'),
];
const base = (p: Partial<SelWordsIn>): SelWordsIn => ({ sel: null, lanes, maps: { sa }, scopeAll: false, unit: 'hms', ctx: ctxOf({ rate: 48000, fps: 23.976, codec: 'aac' }), name: (l) => l.name, ...p });

describe('the selection bar\'s "on …"', () => {
  it('nothing selected', () => {
    expect(selOnWords(base({}))).toBe(NO_SELECTION);
    expect(selStatus(base({}))).toBe('none');
  });

  it('one dub with a cut inside: its range in its own file', () => {
    const w = selOnWords(base({ sel: { a: 607, b: 611, lane: 'res:sa' } }));
    expect(w).toBe('on StudioA · in its file 10:09.790 – 10:14.430 (4.640 s)');
    expect(selStatus(base({ sel: { a: 607, b: 611, lane: 'res:sa' } }))).toBe('10:07.000 – 10:11.000 · StudioA');
  });

  it('on its source lane: source time → the same file range', () => {
    expect(selOnWords(base({ sel: { a: 609.79, b: 614.43, lane: 'src:sa' } }))).toBe('on StudioA source · in its file 10:09.790 – 10:14.430 (4.640 s)');
  });

  it('on several results', () => {
    expect(selOnWords(base({ sel: { a: 608.6, b: 609.8, lane: 'res:sa' }, scopeAll: true }))).toBe("on the 8 dubs' results · same content on every lane");
    expect(selStatus(base({ sel: { a: 608.6, b: 609.8, lane: 'res:sa' }, scopeAll: true }))).toBe('10:08.600 – 10:09.800 · 8 dubs');
  });

  it('"on N dubs" follows Do it in, not the All-dubs switch', () => {
    // A moment with 5 dubs ticked: 5 dubs, whatever the switch says.
    const five = ['sa', 'a', 'b', 'c', 'd'];
    const sel = { a: 0, b: 0.192, lane: 'res:sa' };
    expect(selOnWords(base({ sel, scopeAll: false, dubs: five }))).toBe("on 5 of the 8 dubs' results · the ones ticked in “Do it in”");
    expect(selStatus(base({ sel, scopeAll: true, dubs: five }))).toBe('0:00.000 – 0:00.192 · 5 dubs');
    expect(selOnWords(base({ sel, unit: 'samples', dubs: five }))).toBe('samples at 48 kHz · on 5 dubs · = 0.192 s, 9 AAC frames');
    // Every dub ticked: the same words as the switch.
    expect(selOnWords(base({ sel, dubs: ['sa', 'a', 'b', 'c', 'd', 'e', 'f', 'g'] }))).toBe("on the 8 dubs' results · same content on every lane");
    // One dub ticked (or the switch on but the dubs given as one): that dub's own words.
    expect(selStatus(base({ sel, scopeAll: true, dubs: ['sa'] }))).toBe('0:00.000 – 0:00.192 · StudioA');
  });

  it('from the Text tab', () => {
    expect(selOnWords(base({ sel: { a: 1339.811, b: 1353.211, lane: 'res:sa' }, textLines: 2 }))).toBe('2 lines selected in Text · on StudioA');
  });

  it('in samples: the seconds and the codec frames too', () => {
    const p = base({ sel: { a: 0, b: 0.192, lane: 'res:sa' }, scopeAll: true, unit: 'samples' });
    expect(selOnWords(p)).toBe('samples at 48 kHz · on 8 dubs · = 0.192 s, 9 AAC frames');
    expect(selStatus(p)).toBe('0 – 9216 smp (0.192 s) · 8 dubs');
  });

  it('on the base and a subtitle lane', () => {
    expect(selOnWords(base({ sel: { a: 1, b: 2, lane: 'ref' } }))).toBe('on Japanese (base) · the same base time on every lane');
    expect(selOnWords(base({ sel: { a: 1, b: 2, lane: 'sub:1' } }))).toBe('on Ukrainian Forced');
  });

  it('short times', () => {
    expect(shortTc(609.79)).toBe('10:09.790');
    expect(shortTc(3723.5)).toBe('1:02:03.500');
  });
});
