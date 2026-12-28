import { describe, expect, it } from 'vitest';
import type { Lane, MapPiece } from './model';
import { linked, outToFile, outToSrc, spanLen, srcToOut } from './linkmap';

// One dub: late 2.79 s, then a 0.64 s cut at 609.195 s (late 3.43 s after).
const map: MapPiece[] = [
  { out_a: 0, out_b: 609.195, src_a: 0, src_b: 609.195, file_a: 2.79, file_b: 611.985 },
  { out_a: 609.195, out_b: 1435.9, src_a: 609.835, src_b: 1436.54, file_a: 612.625, file_b: 1439.33 },
];
const lane = (id: string, kind: Lane['kind'], fit?: string): Lane => ({ id, group: fit ?? id, kind, name: id, role: '', caption: '', audio: 'ready', collapsed: false, fit });

describe('linked selection', () => {
  it('maps an output range across a cut to a longer source stretch', () => {
    const s = outToSrc(map, 607, 611);
    expect(s).toHaveLength(2);
    expect(s[0]).toEqual({ a: 607, b: 609.195 });
    expect(s[1].a).toBeCloseTo(609.835, 6);
    expect(s[1].b).toBeCloseTo(611.64, 6);
    // The whole stretch on the Source lane, the cut inside it: 4.64 s.
    expect(s[s.length - 1].b - s[0].a).toBeCloseTo(4.64, 6);
    expect(spanLen(s)).toBeCloseTo(4, 6);
    const f = outToFile(map, 607, 611);
    expect(f[0].a).toBeCloseTo(609.79, 6);
    expect(f[f.length - 1].b).toBeCloseTo(614.43, 6);
  });

  it('maps a speed section and leaves a fill without source', () => {
    const sp: MapPiece[] = [{ out_a: 10, out_b: 20, src_a: 10, src_b: 20.427, file_a: 10, file_b: 20.427 }];
    expect(outToSrc(sp, 10, 20)[0].b).toBeCloseTo(20.427, 6);
    // 0–10 s is a fill: no source there.
    expect(outToSrc(sp, 0, 5)).toEqual([]);
    expect(srcToOut(map, 609.3, 609.8)).toEqual([]);
  });

  it('marks every lane', () => {
    const lanes = [lane('ref:0:2', 'reference'), lane('src:6:1', 'source', '6:1'), lane('res:6:1', 'result', '6:1'), lane('res:2:0', 'result', '2:0')];
    const m = linked(lanes, 'res:6:1', 607, 611, { '6:1': map });
    expect(m['ref:0:2']).toEqual([{ a: 607, b: 611 }]);
    expect(m['res:2:0']).toEqual([{ a: 607, b: 611 }]);
    expect(m['src:6:1']).toHaveLength(2);
    expect(m['res:6:1']).toBeUndefined();
    // From the Source lane back to output time.
    const back = linked(lanes, 'src:6:1', 607, 611.64, { '6:1': map });
    expect(back['ref:0:2'][0].a).toBe(607);
    expect(back['ref:0:2'][back['ref:0:2'].length - 1].b).toBeCloseTo(611, 6);
  });
});
