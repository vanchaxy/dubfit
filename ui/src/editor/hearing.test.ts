import { describe, expect, it } from 'vitest';
import { hearing, soloPress, type HearState } from './hearing';
import type { Lane } from './model';

const lane = (id: string, kind: Lane['kind'], name: string, audio: Lane['audio'] = 'ready'): Lane =>
  ({ id, group: id, kind, name, role: '', caption: '', audio, collapsed: false });

// A fitted dub with its reference, the source as delivered, the result, a
// kept English track and the re-encoded-pieces lane (no audio).
const LANES: Lane[] = [
  lane('ref:0:3', 'reference', 'Japanese audio (base)'),
  lane('src:1:1', 'source', 'Ukrainian MVO (StudioA)'),
  lane('res:1:1', 'result', 'Ukrainian MVO (StudioA)'),
  lane('enc:1:1', 'reencoded', 'Ukrainian MVO (StudioA)', 'none'),
  lane('keep:0:2', 'kept', 'English audio — kept'),
];
const st = (o: Partial<HearState> = {}): HearState => ({ mute: new Set(), solo: new Set(), listen: 'normal', abB: false, abWith: 'dub', ...o });

describe('hearing', () => {
  it('plays the result by default and says so, as its Solo', () => {
    const h = hearing(LANES, st(), '1:1');
    expect(h.heard).toEqual(['res:1:1']);
    expect(h.implicitSolo).toBe('res:1:1');
    expect(h.words).toBe('Hearing: Ukrainian MVO result');
  });
  it('every lane with audio can be soloed: reference, source as delivered, kept', () => {
    for (const [id, w] of [['ref:0:3', 'Japanese audio (reference)'], ['src:1:1', 'Ukrainian MVO as delivered'], ['keep:0:2', 'English audio — kept']]) {
      const h = hearing(LANES, st({ solo: new Set([id]) }), '1:1');
      expect(h.heard).toEqual([id]);
      expect(h.words).toBe(`Hearing: ${w}`);
      const m = (h.mix.lanes as { id: string; solo: boolean }[]).find((l) => l.id === id)!;
      expect(m.solo).toBe(true);
    }
  });
  it('the engine gets every playable lane, never the re-encoded pieces', () => {
    const ids = (hearing(LANES, st(), '1:1').mix.lanes as { id: string }[]).map((l) => l.id);
    expect(ids).toEqual(['ref:0:3', 'src:1:1', 'res:1:1', 'keep:0:2']);
  });
  it('mute leaves the others; muting all says nothing plays', () => {
    expect(hearing(LANES, st({ mute: new Set(['res:1:1']) }), '1:1').heard).toEqual(['ref:0:3', 'src:1:1', 'keep:0:2']);
    const all = hearing(LANES, st({ mute: new Set(['ref:0:3', 'src:1:1', 'res:1:1', 'keep:0:2']) }), '1:1');
    expect(all.heard).toEqual([]);
    expect(all.words).toMatch(/every lane is muted/);
  });
  it('A/B and Play together', () => {
    expect(hearing(LANES, st({ listen: 'ab' }), '1:1').words).toBe('Hearing A: Ukrainian MVO result');
    expect(hearing(LANES, st({ listen: 'ab', abB: true }), '1:1').words).toBe('Hearing B: Ukrainian MVO as delivered');
    expect(hearing(LANES, st({ listen: 'ab', abB: true, abWith: 'reference' }), '1:1').heard).toEqual(['ref:0:3']);
    const t = hearing(LANES, st({ listen: 'together' }), '1:1');
    expect(t.heard).toEqual(['res:1:1', 'ref:0:3']);
    expect(t.mix.mode).toBe('together');
  });
  it('turning the default Solo off plays every lane', () => {
    const h = hearing(LANES, st({ chosen: true }), '1:1');
    expect(h.implicitSolo).toBeNull();
    expect(h.heard).toEqual(['ref:0:3', 'src:1:1', 'res:1:1', 'keep:0:2']);
  });
  it('a muted lane is silent even when soloed', () => {
    const h = hearing(LANES, st({ chosen: true, solo: new Set(['res:1:1']), mute: new Set(['res:1:1']) }), '1:1');
    expect(h.heard).toEqual([]);
    expect(h.words).toMatch(/every lane is muted/);
    expect(h.mix.lanes).toContainEqual({ id: 'res:1:1', mute: true, solo: false });
  });
  it('the mix is exactly what is heard: every lane named, heard ones soloed, the rest muted, nothing else plays', () => {
    const states = [st(), st({ chosen: true }), st({ chosen: true, mute: new Set(['res:1:1']) }), st({ solo: new Set(['src:1:1', 'keep:0:2']) }), st({ chosen: true, mute: new Set(['ref:0:3', 'src:1:1', 'res:1:1', 'keep:0:2']) })];
    for (const x of states) {
      const h = hearing(LANES, x, '1:1');
      const ls = h.mix.lanes as { id: string; mute: boolean; solo: boolean }[];
      expect(h.mix.only).toBe(true);
      expect(ls.filter((l) => l.solo).map((l) => l.id)).toEqual(h.heard);
      expect(ls.filter((l) => !l.mute).map((l) => l.id)).toEqual(h.heard);
    }
  });
  it('lanes the timeline does not show are not heard', () => {
    // "All dubs": the base and the results; sources and kept tracks off.
    const shown = (l: Lane) => l.kind === 'reference' || l.kind === 'result';
    const h = hearing(LANES, st({ chosen: true, mute: new Set(['res:1:1']) }), '1:1', null, shown);
    expect(h.heard).toEqual(['ref:0:3']);
    expect(h.mix.lanes).toContainEqual({ id: 'src:1:1', mute: true, solo: false });
    expect(hearing(LANES, st({ chosen: true }), '1:1', null, shown).heard).toEqual(['ref:0:3', 'res:1:1']);
    // A solo left on a lane a view then hid no longer silences the rest.
    expect(hearing(LANES, st({ solo: new Set(['src:1:1']) }), '1:1', null, shown).heard).toEqual(['ref:0:3', 'res:1:1']);
    // A/B still names its lanes, shown or not.
    expect(hearing(LANES, st({ listen: 'ab', abB: true }), '1:1', null, shown).heard).toEqual(['src:1:1']);
  });
  it('the default solo is the worked-on result if shown, else the first result shown', () => {
    const two = [...LANES, lane('res:2:1', 'result', 'Ukrainian MVO (StudioB)')];
    const h = hearing(two, st(), '1:1', null, (l) => l.id !== 'res:1:1');
    expect(h.implicitSolo).toBe('res:2:1');
    expect(h.words).toBe('Hearing: Ukrainian MVO result');
    expect(hearing(two, st(), '1:1', null, (l) => l.kind === 'reference').heard).toEqual(['ref:0:3']);
    expect(hearing(two, st(), '1:1', null, () => false).words).toMatch(/no lane with audio is shown/);
  });
  it('lanes still preparing are not offered', () => {
    const h = hearing([lane('ref:0:3', 'reference', 'Japanese audio', 'preparing')], st(), '1:1');
    expect(h.words).toMatch(/being prepared/);
  });
});

describe('S on a Source lane, and S while Together plays', () => {
  const short = (l: Lane) => l.name.replace(/^.*\((.*)\)$/, '$1');
  it("S on the dub's Source lane plays that source; the ♪ and the words follow", () => {
    const h = hearing(LANES, st({ solo: new Set(['src:1:1']), chosen: true, name: short }), '1:1');
    expect(h.heard).toEqual(['src:1:1']);
    expect(h.implicitSolo).toBeNull();
    expect(h.words).toBe('Hearing: StudioA as delivered');
    const lanes = h.mix.lanes as { id: string; mute: boolean; solo: boolean }[];
    expect(lanes.filter((l) => l.solo).map((l) => l.id)).toEqual(['src:1:1']);
    expect(lanes.find((l) => l.id === 'res:1:1')).toMatchObject({ mute: true, solo: false });
    expect(h.mix.mode).toBe('normal');
  });
  it('S during Together ends it and solos that lane; E goes back to Together', () => {
    const t = st({ listen: 'together' });
    expect(hearing(LANES, t, '1:1').heard).toEqual(['res:1:1', 'ref:0:3']);
    const p = soloPress(t, 'src:1:1', false);
    expect(p).toEqual({ solo: new Set(['src:1:1']), listen: 'normal', abB: false });
    const after = hearing(LANES, st({ ...p, chosen: true }), '1:1');
    expect(after.heard).toEqual(['src:1:1']);
    expect(after.words).toBe('Hearing: Ukrainian MVO as delivered');
    // E again: Together plays the dub and its base, the solo waits.
    expect(hearing(LANES, st({ ...p, listen: 'together', chosen: true }), '1:1').words).toBe('Hearing together: Ukrainian MVO result + Japanese audio (reference)');
    // In A/B too, S ends the switch.
    expect(soloPress(st({ listen: 'ab', abB: true }), 'ref:0:3', true)).toEqual({ solo: new Set(['ref:0:3']), listen: 'normal', abB: false });
    // The normal mode keeps the exclusive / Ctrl+click rules.
    expect(soloPress(st({ solo: new Set(['ref:0:3']) }), 'src:1:1', true).solo).toEqual(new Set(['ref:0:3', 'src:1:1']));
  });
});

describe('Together, split', () => {
  it('the base left, the dub right, and the words name the sides', () => {
    const h = hearing(LANES, st({ listen: 'split' }), '1:1');
    expect(h.mix.mode).toBe('split');
    expect(h.mix.base).toBe('ref:0:3');
    expect(h.mix.dub).toBe('res:1:1');
    expect(h.heard).toEqual(['ref:0:3', 'res:1:1']);
    expect(h.words).toBe('Split: base left · StudioA right');
    const named = hearing(LANES, { ...st({ listen: 'split' }), name: () => 'StudioB' }, '1:1');
    expect(named.words).toBe('Split: base left · StudioB right');
  });
  it('an option preview takes the dub side', () => {
    const lanes = [...LANES];
    const h = hearing(lanes, st({ listen: 'split' }), '1:1', 'pre:1:1');
    expect(h.mix.dub).toBe('pre:1:1');
    expect(h.words).toMatch(/StudioA preview right/);
  });
  it('a mono device plays Together and says so', () => {
    const h = hearing(LANES, st({ listen: 'split', mono: true }), '1:1');
    expect(h.mix.mode).toBe('together');
    expect(h.words).toMatch(/^Split needs two speakers — this device is mono; hearing together: /);
  });
  it('S on a lane ends Split like Together', () => {
    expect(soloPress({ solo: new Set(), listen: 'split' }, 'src:1:1', false)).toEqual({ solo: new Set(['src:1:1']), listen: 'normal', abB: false });
  });
});
