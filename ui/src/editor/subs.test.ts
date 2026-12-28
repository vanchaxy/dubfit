import { describe, expect, it } from 'vitest';
import {
  belowRows, defaultUnder, underVideo, cascade, cueAt, cueRow, cueTc, dragDelta, followedWords, linkWords, searchCues, showsText,
  twoPointWords, visibleCues, type Cue,
  underBox, UNDER_LINES,
  cuePanelOn,
} from './subwords';

const cues: Cue[] = [
  { n: 1, s: 595.12, e: 597.02, t: 'Перша репліка тут.' },
  { n: 2, s: 598.4, e: 600.1, t: 'Друга репліка тут,\nна два рядки?' },
  { n: 3, s: 600.6, e: 602.9, t: 'Третя репліка', f: ['cut'], m: 'cut by a removed part of the audio (an ad cut): it ends or starts at the cut' },
  { n: 4, s: 603.3, e: 605.0, t: '' },
];

describe('subtitle lanes', () => {
  it('shows cue text only when the block is wide enough, and only cues in view', () => {
    expect(showsText(35)).toBe(false);
    expect(showsText(36)).toBe(true);
    expect(visibleCues(cues, 597.5, 601).map((c) => c.n)).toEqual([2, 3]);
    expect(visibleCues(cues, 0, 1000, 2).length).toBe(2);
  });

  it('snaps a dragged cue to the grid', () => {
    // 25 px at 0.01 s/px = 0.25 s; video frames of 23.976 fps.
    const f = 1001 / 24000;
    expect(dragDelta(25, 0.01, f)).toBeCloseTo(6 * f, 9);
    expect(dragDelta(25, 0.01, 0)).toBeCloseTo(0.25, 9);
  });

  it('words the link on both lanes', () => {
    expect(linkWords({ kind: 'result', followers: 2 })).toBe('⛓ 2 subtitle tracks follow');
    expect(linkWords({ kind: 'result', followers: 0 })).toBeNull();
    expect(linkWords({ kind: 'subtitles', subs: { track: '2:3', method: 'follow', kept: false, edits: [], flagged: 0, follows_name: 'Ukrainian MVO (StudioA)' } })).toBe('⛓ follows Ukrainian MVO');
  });
});

describe('cue list', () => {
  it('searches text, numbers and flagged cues', () => {
    expect(searchCues(cues, 'ТРЕТЯ').map((c) => c.n)).toEqual([3]);
    expect(searchCues(cues, '#2').map((c) => c.n)).toEqual([2]);
    expect(searchCues(cues, '4').map((c) => c.n)).toEqual([4]);
    expect(searchCues(cues, '!').map((c) => c.n)).toEqual([3]);
    expect(searchCues(cues, '  ').length).toBe(4);
  });

  it('shows time, duration, one-line text and the check', () => {
    expect(cueTc(595.12)).toBe('0:09:55.120');
    expect(cueRow(cues[1])).toEqual({ n: '2', start: '0:09:58.400', dur: '1.7 s', text: 'Друга репліка тут, / на два рядки?', flag: '' });
    expect(cueRow(cues[3]).text).toBe('(image)');
    expect(cueRow(cues[2]).flag).toMatch(/removed part of the audio/);
    expect(cueAt(cues, 601)?.n).toBe(3);
  });
});

describe('video overlay', () => {
  it('gives the cues on screen per chosen track (for the line under the video)', () => {
    const lanes = [
      { id: 'subs:2:4', name: 'Signs', cues: [{ n: 7, s: 590, e: 610, t: 'НАПИС, 1900' }] },
      { id: 'subs:2:3', name: 'Full', cues },
      { id: 'subs:9:1', name: 'Other', cues: [] },
    ];
    const r = belowRows(lanes, ['subs:2:3', 'subs:9:1'], 601);
    expect(r.map((x) => [x.name, x.text])).toEqual([['Full', 'Третя репліка'], ['Other', '']]);
    expect(belowRows(lanes, ['subs:2:3'], 604)[0].image).toBe(true);
  });
});

describe('subtitle tools', () => {
  it('sums up a two-point sync and refuses bad picks', () => {
    const w = twoPointWords(70.56, 72.4, 1361.9, 1363.62, 25);
    expect(w.ok).toBe(true);
    expect(w.text).toMatch(/^Shift \+1\.84 s, stretch ×0\.99991 \(≈ 25\.000 → 25\.002 fps\)\.$/);
    expect(twoPointWords(10, 11, 10.5, 12).ok).toBe(false);
    expect(twoPointWords(10, 11, 100, 200).text).toMatch(/more than 10 %/);
  });

  it('says what an audio edit did to the linked subtitles', () => {
    expect(followedWords([{ track: '2:3', moved: 140, cut: [42] }, { track: '2:4', moved: 1, cut: [] }], 'Ukrainian MVO')).toBe(
      '⛓ Subtitles updated to follow Ukrainian MVO: 2 tracks · 141 cues moved · 1 cue now cut by the edit. Ctrl+Z undoes both.',
    );
    expect(followedWords([{ track: '2:3', moved: 0, cut: [] }], 'x')).toBeNull();
    expect(followedWords(undefined, 'x')).toBeNull();
  });

  it('marks the method in use in the cascade', () => {
    expect(cascade('follow_speech').map((c) => c.used)).toEqual([true, false, false, false]);
    expect(cascade('speech').find((c) => c.used)?.label).toBe('Speech');
    expect(cascade(null).some((c) => c.used)).toBe(false);
  });
});

describe('one subtitle under the video', () => {
  const lanes = [
    { id: 'subs:2:3', kind: 'subtitles', name: 'English Full (HBO)', cues: [{ n: 1, s: 600, e: 603, t: 'Hello' }, { n: 2, s: 603.5, e: 605, t: '' }] },
    { id: 'subs:9:1', kind: 'subtitles', name: 'Ukrainian Full (StudioC)', cues: [{ n: 1, s: 600.5, e: 602, t: 'Привіт' }] },
    { id: 'res:1:1', kind: 'result', name: 'Ukrainian MVO' },
  ] as any[];
  it('defaults to the first Ukrainian track', () => {
    expect(defaultUnder(lanes)).toBe('subs:9:1');
    expect(defaultUnder(lanes.slice(0, 1))).toBe('subs:2:3');
    expect(defaultUnder([])).toBeNull();
  });
  it('shows one line of the chosen track: the cue, nothing, an image', () => {
    expect(underVideo(lanes, null, 601)).toEqual({ lane: 'subs:9:1', text: 'Привіт', empty: false });
    expect(underVideo(lanes, 'subs:2:3', 601).text).toBe('Hello');
    expect(underVideo(lanes, 'subs:2:3', 604)).toEqual({ lane: 'subs:2:3', text: '(image subtitle)', empty: false });
    expect(underVideo(lanes, 'subs:2:3', 610)).toEqual({ lane: 'subs:2:3', text: '— nothing on screen', empty: true });
    expect(underVideo(lanes, 'none', 601)).toEqual({ lane: null, text: '', empty: true });
    // A chosen track that is gone falls back to the default.
    expect(underVideo(lanes, 'subs:7:7', 601).lane).toBe('subs:9:1');
    // Never more than one line, even with two tracks on screen.
    expect(underVideo(lanes, null, 601).text.split('\n')).toHaveLength(1);
  });
});

describe('the cue under the video is a three-line box', () => {
  it('a short cue fits; a patrons block scrolls inside the box and says so', () => {
    expect(underBox('Привіт')).toEqual({ lines: 1, long: false, note: '' });
    expect(underBox('Рядок один\nРядок два').long).toBe(false);
    const credits = Array.from({ length: 100 }, (_, i) => `Патрон ${i + 1}`).join('\n');
    expect(underBox(credits)).toEqual({ lines: 100, long: true, note: '100 lines — scroll inside the box' });
    expect(UNDER_LINES).toBe(3);
  });
});

describe('the cue panel replaces the moment panel only in a cue context', () => {
  it('a cue picked in Cues, Subtitles or Text shows while one of those tabs is open', () => {
    const c = { lane: 'subs:5:1', n: 12, at: 'cues' };
    expect(cuePanelOn(c, 'cues')).toBe(true);
    expect(cuePanelOn(c, 'text')).toBe(true);
    expect(cuePanelOn(c, 'subs')).toBe(true);
    // Another tab (Match), or the panel closed: the moment panel comes back.
    expect(cuePanelOn(c, 'match')).toBe(false);
    expect(cuePanelOn(c, null)).toBe(false);
  });
  it('a cue picked on a subtitle lane shows until the tabs change; no cue, no panel', () => {
    expect(cuePanelOn({ lane: 'subs:5:1', n: 3, at: null }, null)).toBe(true);
    expect(cuePanelOn({ lane: 'subs:5:1', n: 3, at: 'match' }, 'match')).toBe(true);
    expect(cuePanelOn({ lane: 'subs:5:1', n: 3, at: null }, 'match')).toBe(false);
    expect(cuePanelOn(null, 'cues')).toBe(false);
  });
});
