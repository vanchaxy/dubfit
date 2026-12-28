import { describe, expect, it } from 'vitest';
import type { MapPiece } from '../editor/model';
import { anchorsInFileTime, baseToFile, boundaryNear, fileToBase, matchCalls, matchGeom, sectionAt, selectionOnBase, selectionOnFile, syncWords, type Section, anchorCount, ignoredWords, splitAnchors } from './match';

const piece = (out_a: number, out_b: number, off: number, speed = 1): MapPiece => ({
  out_a, out_b, src_a: out_a + off - 2.79, src_b: out_a + off - 2.79 + (out_b - out_a) * speed, file_a: out_a + off, file_b: out_a + off + (out_b - out_a) * speed,
});

/** StudioA: late 2.790 s, 0.640 s removed at 10:09.195, then late 3.430 s. */
const studioA = [piece(0, 609.195, 2.79), piece(609.195, 1435.947, 3.43)];
const sections: Section[] = [
  { number: 1, base_start: 0, base_end: 609.195, file_start: 2.79, file_end: 611.985, offset: 2.79, words: 'late 2.790 s' },
  { number: 2, base_start: 609.195, base_end: 1435.947, file_start: 612.625, file_end: 1439.377, offset: 3.43, words: 'late 3.430 s' },
];

describe('Match: base time over file time', () => {
  it('maps a selection through a band with a cut, both ways', () => {
    const f = selectionOnFile(studioA, 607, 611)!;
    expect(f[0]).toBeCloseTo(609.79, 6);
    expect(f[1]).toBeCloseTo(614.43, 6);
    const b = selectionOnBase(studioA, f[0], f[1])!;
    expect(b[0]).toBeCloseTo(607, 6);
    expect(b[1]).toBeCloseTo(611, 6);
    // Removed material has no base time; a file selection starting in it
    // starts where the next piece does.
    expect(fileToBase(studioA, 612.2)).toBeNull();
    expect(selectionOnBase(studioA, 612.2, 614)![0]).toBeCloseTo(609.195, 6);
    expect(baseToFile([], 3)).toBeNull();
  });

  it('draws the bands, the removed piece, a fill and a slanted band', () => {
    const g = matchGeom(studioA, 605, 615, 894, { sections });
    expect(g.spp).toBeCloseTo(10 / 894, 9);
    expect(g.f0).toBeCloseTo(607.79, 6);
    expect(g.bands.map((x) => x.kind)).toEqual(['dub', 'dub']);
    const [b1, b2] = g.bands;
    expect(b1.section).toBe(1);
    expect(b2.section).toBe(2);
    // The cut: band 1 ends at the same x on both rulers; band 2's bottom
    // starts 0.64 s further right.
    expect(b1.top[1]).toBeCloseTo(4.195 * 89.4, 4);
    expect(b1.bot![1]).toBeCloseTo(b1.top[1], 4);
    expect(b2.bot![0] - b2.top[0]).toBeCloseTo(0.64 * 89.4, 4);
    expect(g.removed).toHaveLength(1);
    expect(g.removed[0].secs).toBeCloseTo(0.64, 6);
    expect(g.removed[0].repeat).toBe(false);
    // A fill at the end: a band with nothing below.
    const withFill = [piece(0, 1425, 2.79)];
    const h = matchGeom(withFill, 1420, 1430, 1000);
    expect(h.bands.map((x) => x.kind)).toEqual(['dub', 'fill']);
    expect(h.bands[1].bot).toBeUndefined();
    // A speed section is slanted.
    const s = matchGeom([piece(0, 100, 1, 1.0427)], 10, 20, 1000);
    expect(s.bands[0].slanted).toBe(true);
    expect(s.bands[0].bot![1] - s.bands[0].bot![0]).toBeGreaterThan(s.bands[0].top[1] - s.bands[0].top[0]);
  });

  it('places anchors and sync points on both rulers', () => {
    // [Source-lane s, output s]: the Source lane is the file less the
    // first offset (2.79 s).
    const anchors = anchorsInFileTime([[607.3, 607.3]], studioA);
    expect(anchors[0][0]).toBeCloseTo(610.09, 6);
    expect(anchors[0][1]).toBe(607.3);
    const g = matchGeom(studioA, 605, 615, 1000, { anchors: [[610.09, 607.3]], points: [{ id: 1, base_t: 612.3, file_t: 615.7, words: 'sync point 10:12.3 ↔ file 10:15.7' }] });
    expect(g.anchors).toHaveLength(1);
    expect(g.anchors[0][0]).toBeCloseTo(230, 6);
    expect(g.points[0].top).toBeCloseTo(730, 6);
    expect(g.points[0].bot).toBeCloseTo((615.7 - 607.79) * 100, 4);
  });

  it('says the sync in words and finds sections and boundaries', () => {
    const w = syncWords(sections, studioA);
    expect(w.sections).toBe('2 · late 2.790 s, then late 3.430 s');
    expect(w.removed).toBe('0.64 s from 10:09.2');
    expect(w.speed).toBe('same as the base');
    expect(sectionAt(sections, 700)?.number).toBe(2);
    expect(boundaryNear(sections, 609.3, 0.2)).toBeCloseTo(609.195, 6);
    expect(boundaryNear(sections, 500, 0.2)).toBeNull();
  });

  it('sends each tool as its sync_edit / sync_rematch / analyze_sync call', () => {
    expect(matchCalls.shift('2:1', 700, 0.021)).toEqual({ tool: 'sync_edit', args: { track: '2:1', op: 'offset', section_at: 700, delta: 0.021 } });
    expect(matchCalls.offset('2:1', 700, 3.409).args).toMatchObject({ op: 'offset', offset: 3.409 });
    expect(matchCalls.boundary('2:1', 609.195, 609.4).args).toMatchObject({ op: 'boundary', at: 609.195, to: 609.4 });
    expect(matchCalls.point('2:1', 612.3, 615.7).args).toMatchObject({ op: 'point_add', base_t: 612.3, file_t: 615.7 });
    expect(matchCalls.pointRemove('2:1', 3).args).toMatchObject({ op: 'point_remove', id: 3 });
    expect(matchCalls.split('2:1', 650).args).toMatchObject({ op: 'split', at: 650 });
    expect(matchCalls.again('2:1', 605, 615)).toEqual({ tool: 'sync_rematch', args: { track: '2:1', start: 605, end: 615 } });
    expect(matchCalls.resetPreview('2:1').args).toMatchObject({ op: 'reset', preview: true });
    expect(matchCalls.against('2:1', '1:2')).toEqual({ tool: 'analyze_sync', args: { track: '2:1', reference: '1:2', ads: false } });
    expect(matchCalls.wide('2:1').args).toMatchObject({ search: 'wide' });
  });
});

describe('ignored anchors in the Match view', () => {
  // One section, the file 2.79 s later than the base.
  const pieces = [{ out_a: 0, out_b: 1000, file_a: 2.79, file_b: 1002.79, src_a: 0, src_b: 1000 }] as any;
  it('anchors off the map by more than 0.3 s are ignored, drawn apart, counted and worded', () => {
    const all: [number, number][] = [[12.79, 10], [502.8, 500], [14.1, 62.3], [902.79, 900]];
    const s = splitAnchors(all, pieces);
    expect(s.used).toEqual([[12.79, 10], [502.8, 500], [902.79, 900]]);
    expect(s.ignored).toEqual([[14.1, 62.3]]);
    expect(anchorCount(s.used.length, s.ignored.length)).toBe('3 strong · 1 ignored');
    expect(anchorCount(279, 0)).toBe('279 strong');
    const g = matchGeom(pieces, 0, 100, 1000, { anchors: s.used, ignored: s.ignored });
    expect(g.anchors).toHaveLength(1);
    expect(g.ignored).toHaveLength(1);
    expect(g.ignored[0]).toMatchObject({ t: 62.3, f: 14.1 });
    expect(g.ignored[0].x[0]).toBeCloseTo(623, 6);
    expect(ignoredWords(62.3, 14.1, (x) => x.toFixed(1))).toBe('ignored: the same sound at 62.3 in the base and 14.1 in the file');
  });
});
