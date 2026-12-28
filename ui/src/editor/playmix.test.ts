import { describe, expect, it } from 'vitest';
import { ed, hearingNow, setEd, setShow, showOf, toggleMS } from './state';
import type { Lane, Timeline } from './model';

const lane = (id: string, kind: Lane['kind'], name: string, fit?: string): Lane =>
  ({ id, group: id, kind, name, role: '', caption: '', audio: 'ready', collapsed: false, fit });

const TL = {
  head: 1, duration_secs: 60, frame_secs: 0.032, video: null, regions: [], open: 0, states: {}, budgets: [], markers: [], preparing: false,
  lanes: [
    lane('ref:0:3', 'reference', 'Japanese audio (base)'),
    lane('src:1:1', 'source', 'Ukrainian MVO (StudioA)', '1:1'),
    lane('res:1:1', 'result', 'Ukrainian MVO (StudioA)', '1:1'),
    lane('src:2:1', 'source', 'Ukrainian MVO (StudioB)', '2:1'),
    lane('res:2:1', 'result', 'Ukrainian MVO (StudioB)', '2:1'),
  ],
} as unknown as Timeline;

const fresh = () => setEd({ tl: TL, mute: new Set(), solo: new Set(), chosen: false, listen: 'normal', abB: false, show: null, region: null, sel: null, optPreview: null });

describe("Check's M / S and views reach the mix", () => {
  it('M on the default-soloed result silences it, not every other lane', () => {
    fresh();
    expect(hearingNow().heard).toEqual(['res:1:1']);
    toggleMS('res:1:1', 'mute');
    expect(hearingNow().heard).toEqual([]);
    expect(hearingNow().words).toMatch(/every lane is muted/);
    toggleMS('res:1:1', 'mute');
    expect(hearingNow().heard).toEqual(['res:1:1']);
  });
  it('M on another lane under the default solo changes nothing heard', () => {
    fresh();
    toggleMS('res:2:1', 'mute');
    expect(hearingNow().heard).toEqual(['res:1:1']);
  });
  it('a selection in another dub moves the default solo to it', () => {
    fresh();
    setEd({ sel: { lane: 'res:2:1', a: 1, b: 2 } as never });
    expect(hearingNow().heard).toEqual(['res:2:1']);
  });
  it('hidden source lanes stay quiet when the solo ends; a view change follows', () => {
    fresh();
    toggleMS('res:1:1', 'solo');
    // The default view (All dubs): the base and both results, no sources.
    expect(hearingNow().heard).toEqual(['ref:0:3', 'res:1:1', 'res:2:1']);
    const v = showOf();
    setShow({ ...v, res: { ...v.res, '2:1': 'off' }, src: { ...v.src, '1:1': true } });
    expect(hearingNow().heard).toEqual(['ref:0:3', 'src:1:1', 'res:1:1']);
    setShow({ ...v, res: { ...v.res, '2:1': 'thin' } });
    expect(hearingNow().heard).toEqual(['ref:0:3', 'res:1:1', 'res:2:1']);
  });
  it("S on a shown Source lane plays it, also while Together played", () => {
    fresh();
    const v = showOf();
    setShow({ ...v, src: { ...v.src, '2:1': true } });
    setEd({ listen: 'together' });
    expect(hearingNow().heard).toEqual(['res:1:1', 'ref:0:3']);
    toggleMS('src:2:1', 'solo');
    expect(ed().listen).toBe('normal');
    expect(hearingNow().heard).toEqual(['src:2:1']);
    expect(hearingNow().words).toBe('Hearing: StudioB as delivered');
    const mix = hearingNow().mix.lanes as { id: string; solo: boolean }[];
    expect(mix.filter((l) => l.solo).map((l) => l.id)).toEqual(['src:2:1']);
  });
});

describe('a region or a range off the subtitles ends the cue panel', () => {
  it('select() on an audio lane drops the cue; on a subtitle lane keeps it; a region drops it', async () => {
    const { select, selectRegion } = await import('./state');
    const tl = { ...TL, lanes: [...TL.lanes, lane('subs:5:1', 'subtitles', 'Ukrainian subtitles — Full')] } as unknown as Timeline;
    setEd({ tl, subs: { ...ed().subs, cue: { lane: 'subs:5:1', n: 3, at: null } } });
    select({ a: 1, b: 2, lane: 'subs:5:1' });
    expect(ed().subs.cue).not.toBeNull();
    select({ a: 1, b: 2, lane: 'res:1:1' });
    expect(ed().subs.cue).toBeNull();
    setEd({ subs: { ...ed().subs, cue: { lane: 'subs:5:1', n: 3, at: null } } });
    selectRegion({ id: 'r1', lane: 'res:1:1', kind: 'cut', start: 1, end: 2, label: 'cut' } as any);
    expect(ed().subs.cue).toBeNull();
  });
});
