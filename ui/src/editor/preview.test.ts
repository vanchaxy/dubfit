import { describe, expect, it } from 'vitest';
import { confirmOption, onEscape, onOptionClick, onSelect, peakLane, peakVersion, previewLane, shownOption, withPreview, type OptionPreview, type PreviewTarget } from './preview';
import { hearing, type HearState } from './hearing';
import type { Lane, Region } from './model';

const T: PreviewTarget = { track: '1:1', key: 'review:3', item: 3, applied: 'keep_silence' };
const reg = (id: string, lane: string, kind = 'dub'): Region => ({ id, lane, kind, start: 0, end: 1, label: id, editable: false, detail: {} });
const P = (option: string, regions: Region[] = [reg('p1', 'res:1:1', 'silence')]): OptionPreview => ({ ...T, option, regions });

describe('option preview before confirm', () => {
  it('clicking an option previews it; nothing is applied', () => {
    expect(onOptionClick(null, T, 'fill')).toEqual({ kind: 'show', option: 'fill' });
    expect(onOptionClick(P('fill'), T, 'cut')).toEqual({ kind: 'show', option: 'cut' });
    expect(onOptionClick(P('fill'), T, 'fill')).toEqual({ kind: 'none' });
  });
  it('clicking the applied option, or Esc, reverts the preview', () => {
    expect(onOptionClick(P('fill'), T, 'keep_silence')).toEqual({ kind: 'clear' });
    expect(onOptionClick(null, T, 'keep_silence')).toEqual({ kind: 'none' });
    expect(onEscape(P('fill'))).toEqual({ kind: 'clear' });
    expect(onEscape(null)).toEqual({ kind: 'none' });
  });
  it('selecting another decision reverts a preview of this one', () => {
    expect(onSelect(P('fill'), { ...T, key: 'review:4', item: 4 })).toEqual({ kind: 'clear' });
    expect(onSelect(P('fill'), null)).toEqual({ kind: 'clear' });
    expect(onSelect(P('fill'), T)).toEqual({ kind: 'none' });
  });
  it('Confirm applies the previewed option, else the picked one', () => {
    expect(confirmOption(P('fill'), T, 'keep_silence')).toBe('fill');
    expect(confirmOption(null, T, 'keep_silence')).toBe('keep_silence');
    expect(confirmOption(P('fill'), { ...T, key: 'review:9' }, 'keep')).toBe('keep');
    expect(shownOption(P('cut'), T, 'keep_silence')).toBe('cut');
  });
  it('the Result lane is redrawn from the preview, marked to draw dashed', () => {
    const tl = [reg('a', 'res:1:1'), reg('b', 'ref:0:3'), reg('c', 'enc:1:1', 'reencoded'), reg('d', 'res:2:1')];
    const out = withPreview(tl, P('fill', [reg('p1', 'res:1:1', 'fill'), reg('p2', 'enc:1:1', 'reencoded')]));
    expect(out.map((r) => r.id).sort()).toEqual(['b', 'd', 'p1', 'p2']);
    expect(out.filter((r) => r.preview).map((r) => r.id)).toEqual(['p1', 'p2']);
    expect(withPreview(tl, null)).toBe(tl);
    expect(peakLane('res:1:1', '1:1', P('fill'))).toBe('pre:1:1');
    expect(peakLane('res:2:1', '2:1', P('fill'))).toBe('res:2:1');
    expect(peakLane('src:1:1', '1:1', P('fill'))).toBe('src:1:1');
    expect(previewLane('1:1')).toBe('pre:1:1');
  });
  it('switching from one preview to another redraws the Result lane', () => {
    expect(peakVersion('res:1:1', '1:1', P('fill'))).not.toBe(peakVersion('res:1:1', '1:1', P('cut')));
    expect(peakVersion('res:1:1', '1:1', null)).toBe('');
    expect(peakVersion('res:2:1', '2:1', P('fill'))).toBe('');
  });
});

const lane = (id: string, kind: Lane['kind'], name: string): Lane => ({ id, group: id, kind, name, role: '', caption: '', audio: 'ready', collapsed: false });
const LANES: Lane[] = [lane('ref:0:3', 'reference', 'Japanese audio (base)'), lane('src:1:1', 'source', 'Ukrainian MVO (StudioA)'), lane('res:1:1', 'result', 'Ukrainian MVO (StudioA)')];
const st = (o: Partial<HearState> = {}): HearState => ({ mute: new Set(), solo: new Set(), listen: 'normal', abB: false, abWith: 'dub', ...o });

describe('hearing an option preview', () => {
  it('Space plays the preview in place of the result', () => {
    const h = hearing(LANES, st(), '1:1', 'pre:1:1');
    expect(h.heard).toEqual(['pre:1:1']);
    expect(h.words).toBe('Hearing: Ukrainian MVO result — preview');
    const ls = h.mix.lanes as { id: string; mute: boolean; solo: boolean }[];
    expect(ls.find((l) => l.id === 'res:1:1')).toMatchObject({ mute: true, solo: false });
    expect(ls.find((l) => l.id === 'pre:1:1')).toMatchObject({ mute: false, solo: true });
  });
  it('A switches between the applied result (A) and the preview (B)', () => {
    const a = hearing(LANES, st({ listen: 'ab' }), '1:1', 'pre:1:1');
    expect(a.mix).toMatchObject({ mode: 'ab', a: 'res:1:1', b: 'pre:1:1', b_on: false });
    expect(a.words).toBe('Hearing A: Ukrainian MVO result (applied)');
    const b = hearing(LANES, st({ listen: 'ab', abB: true }), '1:1', 'pre:1:1');
    expect(b.words).toBe('Hearing B: Ukrainian MVO result — preview');
  });
  it('E plays the preview together with the original', () => {
    const h = hearing(LANES, st({ listen: 'together' }), '1:1', 'pre:1:1');
    expect(h.mix).toMatchObject({ mode: 'together', a: 'pre:1:1', b: 'ref:0:3' });
    expect(h.words).toBe('Hearing together: Ukrainian MVO result — preview + Japanese audio (reference)');
  });
  it('without a preview nothing changes', () => {
    expect(hearing(LANES, st({ listen: 'ab' }), '1:1').mix).toMatchObject({ a: 'res:1:1', b: 'src:1:1' });
  });
});
