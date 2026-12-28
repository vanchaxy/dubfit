import { describe, expect, it } from 'vitest';
import type { Lane, Region } from './model';
import { countWords, custom, hiddenWords, laneMode, layerOf, presetName, presetShow, regionShown, saveView, withDefaults, noThin } from './show';

const lane = (id: string, kind: Lane['kind'], fit?: string): Lane => ({ id, group: fit ?? id, kind, name: id, role: '', caption: '', audio: 'ready', collapsed: false, fit });
// 2 base tracks, 8 dubs × (source, result, re-encoded), 10 subtitle tracks = 36 lanes.
const dubs = ['2:0', '6:1', '3:1', '10:1', '4:1', '5:1', '1:1', '7:1'];
const lanes: Lane[] = [
  lane('ref:0:2', 'reference'), lane('ref:0:1', 'reference'),
  ...dubs.flatMap((d) => [lane(`src:${d}`, 'source', d), lane(`res:${d}`, 'result', d), lane(`enc:${d}`, 'reencoded', d)]),
  ...Array.from({ length: 10 }, (_, i) => lane(`subs:${i}`, 'subtitles')),
];
const refs = Object.fromEntries(dubs.map((d) => [d, d === '1:1' ? '0:1' : '0:2']));
const reg = (kind: string, detail: any = {}, state?: string): Region => ({ id: kind, lane: 'res:6:1', kind, start: 0, end: 1, label: '', editable: false, detail, state });

describe('Tracks tab views', () => {
  const moment = ['2:0', '6:1', '4:1', '5:1', '1:1'];
  it("This moment's dubs: the base tracks they are synced to and their results only", () => {
    const s = presetShow('moment', lanes, '6:1', refs, moment);
    expect(countWords(lanes, s)).toBe('7 of 36 shown');
    expect(laneMode(lanes[0], s)).toBe('full');
    expect(laneMode(lanes[1], s)).toBe('full');
    expect(laneMode(lane('res:3:1', 'result', '3:1'), s)).toBe('off');
    expect(laneMode(lane('src:6:1', 'source', '6:1'), s)).toBe('off');
    expect(s.layers.ghost && s.layers.removed && !s.layers.notad).toBe(true);
    expect(hiddenWords(lanes, s)).toBe('3 dubs hidden · subtitles hidden · source lanes off — Tracks tab to change');
    // No moment open: the dub worked on.
    expect(countWords(lanes, presetShow('moment', lanes, '6:1', refs))).toBe('2 of 36 shown');
  });

  it('the other presets', () => {
    expect(countWords(lanes, presetShow('dubs', lanes, '6:1', refs))).toBe('10 of 36 shown');
    const one = presetShow('one', lanes, '1:1', refs);
    expect(countWords(lanes, one)).toBe('3 of 36 shown');
    expect(laneMode(lanes[1], one)).toBe('full');
    expect(laneMode(lane('src:1:1', 'source', '1:1'), one)).toBe('full');
    expect(countWords(lanes, presetShow('subs', lanes, '6:1', refs))).toBe('12 of 36 shown');
    const all = presetShow('all', lanes, '6:1', refs);
    expect(countWords(lanes, all)).toBe('36 of 36 shown');
    expect(Object.values(all.layers).every(Boolean)).toBe(true);
    expect(hiddenWords(lanes, all)).toBe('');
    expect(presetName('one')).toBe('One dub + its source');
  });

  it('a saved view round-trips, keeps its name and takes new lanes from the preset', () => {
    const s = custom(presetShow('dubs', lanes, '6:1', refs), { res: { ...presetShow('dubs', lanes, '6:1', refs).res, '2:0': 'thin' } });
    const views = saveView({}, ' my check ', s);
    expect(Object.keys(views)).toEqual(['my check']);
    const back = JSON.parse(JSON.stringify(views))['my check'];
    expect(back.preset).toBe('saved:my check');
    expect(presetName(back.preset)).toBe('Saved: my check');
    const more = [...lanes, lane('res:11:1', 'result', '11:1')];
    const r = withDefaults(back, presetShow('dubs', more, '6:1', refs));
    // A view saved with "thin" (an older app) shows that result: folding is the timeline's own.
    expect(laneMode(lane('res:2:0', 'result', '2:0'), r)).toBe('full');
    expect(r.res['2:0']).toBe('full');
    expect(laneMode(lane('res:11:1', 'result', '11:1'), r)).toBe('full');
    expect(saveView(views, '  ', s)).toBe(views);
  });

  it('a dub is two ticks, Source and Result; old "thin" choices read as shown', () => {
    expect(noThin({ a: 'thin', b: 'off', c: 'full' })).toEqual({ a: 'full', b: 'off', c: 'full' });
    const v = presetShow('dubs', lanes, '6:1', refs);
    const old = { ...v, res: { ...v.res, '2:0': 'thin' as const } };
    expect(laneMode(lane('res:2:0', 'result', '2:0'), old)).toBe('full');
    expect(hiddenWords(lanes, old)).not.toContain('thin');
    const off = custom(v, { res: { ...v.res, '2:0': 'off' } });
    expect(hiddenWords(lanes, off)).toMatch(/^1 dub hidden/);
  });

  it('maps regions to layers and hides cleared candidates by default', () => {
    expect(layerOf(reg('ad', { ad: { category: 'not an ad', action: 'keep' } }))).toBe('notad');
    expect(layerOf(reg('ad', { ad: { category: 'voice-over credits', action: 'keep' } }))).toBe('credits');
    expect(layerOf(reg('ad', { ad: { category: 'voice-over credits', action: 'mute' } }))).toBe('ads');
    expect(layerOf(reg('ad', { ad: { category: 'Telegram promo', action: 'mute' } }))).toBe('ads');
    expect(layerOf(reg('cut'))).toBe('edits');
    expect(layerOf(reg('marker'))).toBeNull();
    const s = presetShow('moment', lanes, '6:1', refs);
    expect(regionShown(reg('ad', { ad: { category: 'not an ad' } }), s)).toBe(false);
    // An open decision shows even when its kind's layer is off.
    expect(regionShown(reg('ad', { ad: { category: 'not an ad' } }, 'needs'), s)).toBe(true);
    expect(regionShown(reg('join'), s)).toBe(false);
  });

  it('a change by hand is Custom', () => {
    const s = presetShow('one', lanes, '6:1', refs);
    const c = custom(s, { res: { ...s.res, '2:0': 'full' } });
    expect(c.preset).toBe('custom');
    expect(laneMode(lane('res:2:0', 'result', '2:0'), c)).toBe('full');
  });
});
