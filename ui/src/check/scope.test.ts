import { describe, expect, it } from 'vitest';
import { confirmWords, doItIn, editTracks, PLAY_CONTEXT, playWindow, removedMarks, removedWords, trackArgs } from './scope';

const five = ['2:0', '6:1', '4:1', '5:1', '1:1'];

describe('Do it in', () => {
  it('ticks every dub of the moment by default; unticking one leaves four', () => {
    expect(doItIn(five)).toEqual(five);
    expect(doItIn(five, ['4:1'])).toEqual(['2:0', '6:1', '5:1', '1:1']);
  });

  it('words the button by the ticks', () => {
    expect(confirmWords('Silence', five)).toBe('Silence in 5 dubs · Enter');
    expect(confirmWords('Silence', doItIn(five, new Set(['4:1'])))).toBe('Silence in 4 dubs · Enter');
    expect(confirmWords('Silence', ['6:1'], () => 'StudioA')).toBe('Silence in StudioA · Enter');
    expect(confirmWords('Silence', [])).toBe('Tick a dub first');
  });

  it('sends `tracks` for several dubs (one undo step) and `track` for one', () => {
    expect(trackArgs(five)).toEqual({ tracks: five });
    expect(trackArgs(['6:1'])).toEqual({ track: '6:1' });
    expect(trackArgs([])).toEqual({});
  });

  it('acts on the ticked dubs of the open moment, else all dubs or the selection\'s dub', () => {
    expect(editTracks({ selFit: '6:1', moment: five, unticked: ['1:1'] })).toEqual(['2:0', '6:1', '4:1', '5:1']);
    expect(editTracks({ moment: five })).toEqual(five);
    // A selection on a dub outside the moment: that dub only.
    expect(editTracks({ selFit: '3:1', moment: five })).toEqual(['3:1']);
    expect(editTracks({ selFit: '3:1', scopeAll: true, all: ['3:1', '6:1'] })).toEqual(['3:1', '6:1']);
    expect(editTracks({ selFit: '3:1' })).toEqual(['3:1']);
    expect(editTracks({})).toEqual([]);
  });
});

describe('Space plays the selection with 2 s around it', () => {
  it('is 2 s, clamped to the episode', () => {
    expect(PLAY_CONTEXT).toBe(2);
    expect(playWindow(10, 12)).toEqual({ from: 8, to: 14 });
    expect(playWindow(0.5, 1)).toEqual({ from: 0, to: 3 });
    expect(playWindow(1430, 1435, 1436)).toEqual({ from: 1428, to: 1436 });
  });
});

describe('removed audio', () => {
  it('marks each cut at its output point with the removed stretch', () => {
    // 640 ms cut at 609.195 s: the source jumps ahead by 0.64 s.
    const map = [
      { out_a: 0, out_b: 609.195, src_a: 0, src_b: 609.195, file_a: 2.79, file_b: 611.985 },
      { out_a: 609.195, out_b: 1400, src_a: 609.835, src_b: 1400.64, file_a: 612.625, file_b: 1403.43 },
    ];
    const r = removedMarks(map);
    expect(r).toHaveLength(1);
    expect(r[0].at).toBe(609.195);
    expect(r[0].secs).toBeCloseTo(0.64, 9);
    expect(r[0].src.a).toBeCloseTo(609.195, 9);
    expect(r[0].file.a).toBeCloseTo(611.985, 9);
    expect(removedWords(r[0])).toBe('▾ 640 ms removed');
    // A fill between two Dub items with no jump: nothing removed.
    expect(removedMarks([{ out_a: 0, out_b: 10, src_a: 0, src_b: 10, file_a: 0, file_b: 10 }, { out_a: 12, out_b: 20, src_a: 12, src_b: 20, file_a: 12, file_b: 20 }])).toEqual([]);
    expect(removedWords({ at: 0, secs: 2.5, src: { a: 0, b: 0 }, file: { a: 0, b: 0 } })).toBe('▾ 2.50 s removed');
  });
});
