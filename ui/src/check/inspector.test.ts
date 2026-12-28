import { describe, expect, it } from 'vitest';
import type { ReviewItem } from '../model';
import { apartOf, autoCalls, bedCall, renderFindings } from './inspector';
import type { Moment } from './moments';

const item = (track: string, key: string, o: Partial<ReviewItem> = {}): ReviewItem => ({
  key, track, track_name: `Ukrainian MVO (${track})`, state: 'suggested', start_secs: 1338, end_secs: 1358, kind: 'ad', template: 'ad_mute', numbers: {}, options: [], counts: true, ...o,
});
const moment = (members: ReviewItem[]): Moment => ({ key: 'k', n: 8, kind: 'ad', template: 'ad_mute', start: 1338, end: 1358, whole: false, members: members.map((it) => ({ it, differs: false, secs: 20 })) as any, state: 'open' });

describe('the moment inspector', () => {
  it('Back to automatic sends decision_set automatic for the ticked, changed dubs', () => {
    const m = moment([item('2:1', 'mute@1338', { state: 'changed' }), item('3:1', 'mute@1338', { state: 'confirmed' }), item('4:1', 'mute@1338')]);
    expect(autoCalls(m, ['2:1', '4:1'])).toEqual([{ tool: 'decision_set', args: { track: '2:1', key: 'mute@1338', state: 'automatic' } }]);
    expect(autoCalls(m, ['2:1', '3:1', '4:1'])).toHaveLength(2);
  });
  it('bed level, fades and Measure again in every ticked dub, one call', () => {
    expect(bedCall('gain', 'mute', 1338, 1358, ['2:1', '3:1'], { gain: -3 })).toEqual({ tool: 'edit_range', args: { tracks: ['2:1', '3:1'], action: 'gain', start: 1338, end: 1358, gain_db: -3 } });
    expect(bedCall('fades', 'fill', 1, 2, ['2:1'], { fin: 10, fout: 40 })!.args).toEqual({ track: '2:1', action: 'fades', start: 1, end: 2, xfade_ms: 10, xfade_out_ms: 40 });
    expect(bedCall('measure', 'mute', 1338, 1358, ['2:1', '3:1'])!.args).toMatchObject({ action: 'mute', tracks: ['2:1', '3:1'] });
    expect(bedCall('gain', 'mute', 1, 2, [])).toBeNull();
  });
  it("the last render's finding on the decision, with its fix", () => {
    const m = moment([item('2:1', 'mute@1338')]);
    const qc = item('2:1', 'qc:7', { template: 'qc_problem', kind: 'qc', start_secs: 1338.7, end_secs: 1338.7, numbers: { text: 'a 13.2 LU jump' }, options: [{ name: 'smooth_join', recommended: true, possible: true }] });
    const far = item('2:1', 'qc:8', { template: 'qc_problem', kind: 'qc', start_secs: 200, end_secs: 200, numbers: { text: 'x' } });
    const other = item('5:1', 'qc:9', { template: 'qc_problem', kind: 'qc', start_secs: 1340, end_secs: 1340, numbers: { text: 'x' } });
    expect(renderFindings([qc, far, other], m)).toEqual([{ track: '2:1', text: 'The last render found: a 13.2 LU jump at 22:18.7', fix: 'Smooth this join' }]);
  });
  it('items kept apart: the session and the project', () => {
    expect(apartOf(['2:1|a'], ['2:1|a', '3:1|b'])).toEqual(['2:1|a', '3:1|b']);
    expect(apartOf([], undefined)).toEqual([]);
  });
});
