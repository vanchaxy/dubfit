import { describe, expect, it } from 'vitest';
import type { ReviewItem } from '../model';
import type { Region } from '../editor/model';
import { SUBS_FILTER, isSubtitleMoment, momentAtTime, momentOfRegion, rowEnter, buildMoments, clearedCount, clearedLine, everyDecision, filterMoments, momentAt, momentCounts, momentDubs, momentTracks, momentView, nextOpen } from './moments';

let k = 0;
const item = (track: string, kind: string, template: string, a: number, b: number, state: ReviewItem['state'], extra: Partial<ReviewItem> = {}): ReviewItem => ({
  key: `review:${++k}`, track, track_name: `Ukrainian MVO (${track})`, state, start_secs: a, end_secs: b, kind, template,
  numbers: {}, counts: true, options: [{ name: 'accept', recommended: true, possible: true }], ...extra,
});

// An episode with eight dubs: a sting in 5 dubs (open), the
// bumper cut in 8 dubs (confirmed), the end-credits loudness jump in 5 dubs
// (open), the final sync of 4 dubs (open, whole track) and 7 one-dub
// decisions, all confirmed.
const DUBS = ['1:1', '2:0', '3:1', '4:1', '5:1', '6:1', '7:1', '10:1'];
function example(): ReviewItem[] {
  const v: ReviewItem[] = [];
  for (const t of ['1:1', '2:0', '4:1', '5:1', '6:1']) v.push(item(t, 'base_silence', 'base_silence', 0, 0.186, 'needs'));
  DUBS.forEach((t, i) => v.push(item(t, 'cut', 'repeat_after_ad', 604.7 + (i % 3) * 2.2, 604.7 + (i % 3) * 2.2, 'confirmed', { numbers: { dub_secs: i === 0 ? 0.352 : 0.62 } })));
  for (const t of ['4:1', '5:1', '6:1', '7:1', '10:1']) v.push(item(t, 'qc', 'qc_problem', 1338.7, 1358.6, 'needs'));
  for (const t of ['1:1', '2:0', '3:1', '4:1']) v.push(item(t, 'final', 'final_sync', 0, 1436, 'needs', { whole_track: true }));
  v.push(item('3:1', 'fill', 'start_original_longer', 0, 8.3, 'confirmed'));
  v.push(item('3:1', 'ad', 'ad', 96, 107, 'confirmed'));
  v.push(item('5:1', 'ad', 'ad', 127, 128, 'confirmed'));
  v.push(item('4:1', 'ad', 'ad', 288, 289, 'confirmed'));
  v.push(item('3:1', 'ad', 'ad', 1303, 1304, 'changed'));
  v.push(item('2:0', 'fill', 'end_no_match', 1425, 1436, 'confirmed'));
  v.push(item('3:1', 'silence', 'end_silence', 1430, 1436, 'confirmed'));
  return v;
}

describe('Moments', () => {
  const list = buildMoments(example());

  it('groups the episode\'s decisions into 11 moments, 4 shared and 7 of one dub, 3 open', () => {
    expect(list).toHaveLength(11);
    const shared = list.filter((m) => m.members.length > 1);
    expect(shared.map((m) => m.members.length)).toEqual([5, 8, 5, 4]);
    expect(list.filter((m) => m.members.length === 1)).toHaveLength(7);
    expect(list.filter((m) => m.state === 'open')).toHaveLength(3);
    // Numbered in time order, the whole-track moment last.
    expect(list.map((m) => m.n)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    expect(list[0].members).toHaveLength(5);
    expect(list[10].whole).toBe(true);
    expect(momentAt(list[10])).toBe('whole');
    expect(momentDubs(list[0])).toBe('5 dubs');
    // The dub's short name: its studio (here the track id in the fixture's brackets).
    expect(momentDubs(list[1])).toBe('3:1');
    expect(momentDubs(list[1], () => 'StudioB')).toBe('StudioB');
  });

  it('marks the dub whose length differs by more than 30 %', () => {
    const cut = list.find((m) => m.kind === 'cut')!;
    expect(cut.members.filter((x) => x.differs).map((x) => x.it.track)).toEqual(['1:1']);
    expect(cut.state).toBe('done');
  });

  it('never shares a promo removal or a fill, nor very different lengths', () => {
    const v = [
      item('7:1', 'mute', 'promo_replaced', 1340.5, 1357.9, 'suggested'),
      item('4:1', 'mute', 'promo_replaced', 1339.3, 1346.0, 'suggested'),
      item('3:1', 'fill', 'fill', 0, 61.2, 'suggested'),
      item('4:1', 'fill', 'fill', 0, 0.36, 'suggested'),
      item('3:1', 'cut', 'cut', 300, 300, 'suggested', { numbers: { dub_secs: 30 } }),
      item('4:1', 'cut', 'cut', 301, 301, 'suggested', { numbers: { dub_secs: 0.5 } }),
      item('1:1', 'sting', 'sting', 0, 0.19, 'needs'),
      item('2:0', 'sting', 'sting', 0, 0.21, 'needs'),
    ];
    const m = buildMoments(v);
    expect(m.filter((x) => x.members.length > 1).map((x) => x.template)).toEqual(['sting']);
    expect(m).toHaveLength(7);
  });

  it('marks a moment changed by the user', () => {
    expect(list.find((m) => m.start === 1303)!.state).toBe('changed');
  });

  it('filters Open / All, by dub, and counts', () => {
    expect(filterMoments(list, { filter: 'open', dub: null, order: 'time' })).toHaveLength(3);
    expect(filterMoments(list, { filter: 'all', dub: null, order: 'time' })).toHaveLength(11);
    expect(momentCounts(list, null)).toEqual({ open: 3, all: 11 });
    // Dub 4:1: the sting, the cut, the QC jump, the final sync, its promo.
    const d = filterMoments(list, { filter: 'all', dub: '4:1', order: 'time' });
    expect(d.map((m) => m.n)).toEqual([1, 5, 6, 8, 11]);
    expect(momentCounts(list, '4:1')).toEqual({ open: 3, all: 5 });
  });

  it('orders By dub: the shared moments first, then each dub in the given order', () => {
    const v = filterMoments(list, { filter: 'all', dub: null, order: 'dub' }, ['3:1', '2:0', '4:1', '5:1']);
    const tracks = v.map((m) => (m.members.length > 1 ? '*' : m.members[0].it.track));
    expect(tracks).toEqual(['*', '*', '*', '*', '3:1', '3:1', '3:1', '3:1', '2:0', '4:1', '5:1']);
  });

  it('walks the open moments in time order with N, back with Shift+N, wrapping', () => {
    const open = list.filter((m) => m.state === 'open').map((m) => m.key);
    expect(nextOpen(list, null)!.key).toBe(open[0]);
    expect(nextOpen(list, open[0])!.key).toBe(open[1]);
    expect(nextOpen(list, open[2])!.key).toBe(open[0]);
    expect(nextOpen(list, open[0], true)!.key).toBe(open[2]);
    expect(nextOpen(list, list[1].key)!.key).toBe(open[1]);
    expect(nextOpen(buildMoments([]), null)).toBeNull();
  });

  it('keeps a dub decided apart as its own moment', () => {
    const v = buildMoments([item('1:1', 'cut', 'x', 10, 10, 'needs'), item('2:0', 'cut', 'x', 10.2, 10.2, 'confirmed'), item('3:1', 'cut', 'x', 10.4, 10.4, 'needs')]);
    expect(v.map((m) => m.members.length)).toEqual([2, 1]);
    // "Keep it in one dub…": that dub's item leaves the moment.
    const its = [item('1:1', 'cut', 'x', 10, 10, 'needs'), item('2:0', 'cut', 'x', 10.2, 10.2, 'needs'), item('3:1', 'cut', 'x', 10.4, 10.4, 'needs')];
    const w = buildMoments(its, [], [`2:0|${its[1].key}`]);
    expect(w.map((m) => m.members.map((x) => x.it.track))).toEqual([['1:1', '3:1'], ['2:0']]);
  });

  it('never groups subtitle findings; leaves out dismissed notes', () => {
    const a = item('s:1', 'sub_ad', 'subtitle_ad', 5, 6, 'needs');
    const b = item('s:2', 'sub_ad', 'subtitle_ad', 5, 6, 'needs');
    const note = item('1:1', 'qc', 'qc_problem', 9, 9, 'check', { counts: false });
    expect(buildMoments([a, b, note])).toHaveLength(3);
    expect(buildMoments([a, b, note], [note.key])).toHaveLength(2);
    expect(buildMoments([note])[0].state).toBe('note');
  });

  it('counts the cleared ad candidates once each', () => {
    const r = (fit: string, key: string, cat: string): Region => ({ id: `${fit}${key}`, lane: `res:${fit}`, kind: 'ad', start: 1, end: 2, label: '', key, fit, editable: false, detail: { ad: { category: cat } } });
    const regions = [r('1:1', 'a', 'not an ad'), r('1:1', 'a', 'not an ad'), r('2:0', 'a', 'not an ad'), r('2:0', 'b', 'Telegram promo')];
    expect(clearedCount(regions)).toBe(2);
    expect(clearedLine(113)).toBe('Not listed: 113 ad candidates cleared as “not an ad” — Text tab, or the “cleared” layer in Tracks.');
    expect(clearedLine(0)).toBe('');
  });
});

describe('Opening a moment', () => {
  it('views the moment with 2 s around, clamped to the start', () => {
    expect(momentView({ start: 0, end: 0.186 }, 1436)).toEqual({ a: 0, b: 2.186 });
    const v = momentView({ start: 608.6, end: 609.8 }, 1436);
    expect(v.a).toBeCloseTo(606.6, 6);
    expect(v.b).toBeCloseTo(611.8, 6);
    expect(momentView({ start: 1435, end: 1436 }, 1436).b).toBe(1436);
    expect(momentView({ start: 0, end: 1436, whole: true }, 1436)).toEqual({ a: 0, b: 1436 });
  });

  it('gives the moment\'s dubs', () => {
    const m = buildMoments(example())[0];
    expect(momentTracks(m)).toEqual(['1:1', '2:0', '4:1', '5:1', '6:1']);
  });
});

describe('Every decision of one dub', () => {
  it('lists its sections and edits from the timeline, its items and the re-encoded total', () => {
    const reg = (kind: string, a: number, b: number, state?: string, review?: number): Region => ({ id: `${kind}${a}`, lane: 'res:4:1', kind, start: a, end: b, label: kind, state, fit: '4:1', review, editable: false, detail: {} });
    const regions = [reg('matched', 0, 607.5), reg('cut', 607.5, 607.5, 'confirmed'), reg('matched', 608.1, 1339), reg('mute', 1341, 1345, 'changed'), reg('cut', 900, 900, 'needs', 3), { ...reg('fill', 1, 2), fit: '5:1' }];
    const items = [item('4:1', 'ad', 'ad', 288, 289, 'confirmed'), item('5:1', 'ad', 'ad', 127, 128, 'confirmed')];
    const e = everyDecision(items, regions, '4:1', { track: '4:1', name: 'x', reencoded_secs: 9.9, percent: 0.7, whole_track: false, text: '' });
    expect(e.rows.map((r) => r.glyph)).toEqual(['≡', '▣', '✂', '≡', '▣', '◇']);
    expect(e.rows.find((r) => r.changed)!.state).toBe('✎ changed');
    expect(e.rows[e.rows.length - 1].what).toBe('Re-encoded 9.9 s');
    expect(e.words).toBe('6 · 1 changed by you');
  });
});

describe('keys act on the decision just selected', () => {
  const mk = (track: string, key: string, a: number, b: number, region?: string): ReviewItem =>
    ({ key, track, track_name: `Ukrainian MVO (${track})`, state: 'suggested', start_secs: a, end_secs: b, kind: 'cut', template: 'cut', counts: true, options: [], region } as unknown as ReviewItem);
  const list = buildMoments([mk('1:1', 'review:1', 10, 12, 'r-a'), mk('2:1', 'review:2', 100, 160), mk('2:1', 'review:3', 120, 121)]);
  it('a region on the lanes finds its moment by region or by dub and key', () => {
    expect(momentOfRegion(list, { id: 'r-a' })?.key).toBe('1:1|review:1');
    expect(momentOfRegion(list, { id: 'x', fit: '2:1', key: 'review:2' })?.key).toBe('2:1|review:2');
    expect(momentOfRegion(list, { id: 'x', fit: '2:1', key: 'nope' })).toBeUndefined();
  });
  it('a Text row finds the shortest moment of its dub around it', () => {
    expect(momentAtTime(list, '2:1', 120.5)?.key).toBe('2:1|review:3');
    expect(momentAtTime(list, '2:1', 130)?.key).toBe('2:1|review:2');
    expect(momentAtTime(list, '1:1', 130)).toBeUndefined();
  });
  it('Enter on the open moment row confirms it, on another row opens that one', () => {
    expect(rowEnter('1:1|review:1', '1:1|review:1')).toBe('confirm');
    expect(rowEnter(null, '1:1|review:1')).toBe('open');
  });
});

describe('the Subtitles choice', () => {
  const items = [
    item('1:1', 'review', 'sting', 10, 11, 'suggested'),
    item('5:2', 'sub_ad', 'subtitle_ad', 20, 21, 'suggested'),
    item('5:2', 'sub_ad', 'subtitle_ad', 30, 31, 'confirmed'),
    item('6:2', 'subs_image', 'subtitle_image', 0, 0, 'check', { counts: false }),
  ];
  const list = buildMoments(items);
  it('shows only the subtitle tracks’ moments, counted', () => {
    expect(list.filter(isSubtitleMoment)).toHaveLength(3);
    const v = filterMoments(list, { filter: 'all', dub: SUBS_FILTER, order: 'time' });
    expect(v.map((m) => m.start)).toEqual([0, 20, 30]);
    expect(filterMoments(list, { filter: 'open', dub: SUBS_FILTER, order: 'time' }).map((m) => m.start)).toEqual([20]);
    expect(momentCounts(list, SUBS_FILTER)).toEqual({ open: 1, all: 3 });
  });
});
