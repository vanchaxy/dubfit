import { describe, expect, it } from 'vitest';
import { currentLine, filterCounts, filterLines, findLines, isCredit, linesIn, markCalls, pick, playRange, selectionRange, speechLines, subAdMarks, subAdReq, subLines, wordsRange, wordsText } from './textview';

describe('Text tab', () => {
  const subs = subLines([
    { n: 1, s: 10, e: 12, t: 'Привіт' },
    { n: 2, s: 12.5, e: 14, t: 'Як справи?' },
    { n: 3, s: 20, e: 22, t: '' },
  ]);
  const speech = speechLines({
    track: '2:0',
    lines: [
      { n: 1, start: 100, end: 103, at: 100, text: 'Більше серій на нашому каналі', ad: { id: 4, category: 'self_promo', action: 'mute', by: 'offline', review: false } },
      { n: 2, start: null, end: null, at: 103, text: 'вставлена реклама' },
      { n: 3, start: 104, end: 106, at: 104, text: 'Повертаємось' },
      { n: 4, start: 107, end: 108, at: 107, text: 'fertilizer', noise: true },
    ],
  });

  it('lists cues and speech with the line at the playhead', () => {
    expect(subs.map((l) => l.n)).toEqual([1, 2, 3]);
    expect(subs[2].image).toBe(true);
    expect(currentLine(subs, 12.7)).toBe('c2');
    expect(currentLine(subs, 12.2)).toBeNull();
    expect(speech[0].ad?.category).toBe('self_promo');
    expect(speech[3].noise).toBe(true);
    expect(isCredit(speech[0])).toBe(false);
    expect(isCredit({ ...speech[0], ad: { id: 1, category: 'voiceover_credit', action: 'keep', by: 'x', review: false } })).toBe(true);
    expect(speech[0].noise).toBe(false);
    // A line cut from the release is never "on screen".
    expect(currentLine(speech, 103.5)).toBeNull();
  });

  it('marks a selection only where every line is in the release', () => {
    expect(selectionRange(speech, ['s1', 's3'])).toEqual({ start: 100, end: 106 });
    expect('why' in selectionRange(speech, ['s2'])).toBe(true);
    expect('why' in selectionRange(speech, [])).toBe(true);
  });

  it('selects the lines inside a timeline range and back', () => {
    expect(linesIn(speech, 99, 107)).toEqual(['s1', 's3']);
    expect(linesIn(speech, 105.5, 200)).toEqual(['s4']);
    expect(selectionRange(speech, ['s1', 's3'])).toEqual({ start: 100, end: 106 });
  });

  it('selects one, a range or toggles, and finds lines', () => {
    expect(pick(speech, ['s1'], 's3', 'range', 's1')).toEqual(['s1', 's2', 's3']);
    expect(pick(speech, ['s1'], 's3', 'toggle', 's1')).toEqual(['s1', 's3']);
    expect(pick(speech, ['s1', 's3'], 's3', 'toggle', 's1')).toEqual(['s1']);
    expect(pick(speech, ['s1'], 's2', 'one', 's1')).toEqual(['s2']);
    expect(findLines(subs, 'СПРАВИ').map((l) => l.n)).toEqual([2]);
    expect(findLines(subs, '#3').map((l) => l.n)).toEqual([3]);
  });
});

describe('Text tab: filters and marking by hand', () => {
  const lines = speechLines({
    track: '2:0',
    lines: [
      { n: 202, start: 1328.04, end: 1329.9, at: 1328.04, text: 'fertilizer', noise: true, noise_by_rule: true, dub_start: 1331.4, dub_end: 1333.3 },
      { n: 203, start: 1331.785, end: 1334.545, at: 1331.785, text: 'Звичайна репліка серії', dub_start: 1335.2, dub_end: 1337.9 },
      { n: 204, start: 1339.811, end: 1353.211, at: 1339.811, text: 'Озвучила вигадана студія. Заходьте на наш телеграм.', dub_start: 1343.2, dub_end: 1356.6,
        ad: { id: 7, category: 'telegram_promo', action: 'mute', by: 'offline', review: true },
        words: [[1339.811, 1340.4, 'Озвучила'], [1340.4, 1341.0, 'вигадана'], [1341.0, 1342.0, 'студія.'], [1350.1, 1351.0, 'Заходьте'], [1351.0, 1351.6, 'на'], [1351.6, 1352.1, 'наш'], [1352.1, 1353.2, 'телеграм.']] },
      { n: 205, start: 1355, end: 1356, at: 1355, text: 'Дякую', cleared: 3, dub_start: 1358.4, dub_end: 1359.4 },
      { n: 206, start: 1357, end: 1358, at: 1357, text: 'шум', noise: true, dub_start: 1360.4, dub_end: 1361.4 },
    ],
  });
  it('the four filters and their counts', () => {
    expect(filterCounts(lines)).toEqual({ all: 5, ads: 1, cleared: 1, noise: 2 });
    expect(filterLines(lines, 'cleared').map((l) => l.n)).toEqual([205]);
    expect(filterLines(lines, 'noise').map((l) => l.n)).toEqual([202, 206]);
  });
  it('the marking actions send ads_mark / ads_label / ads_noise', () => {
    const one = markCalls('mute', lines, ['s203'], '2:0', 'sponsor_ad');
    expect(one).toEqual({ calls: [{ tool: 'ads_mark', args: { track: '2:0', start: 1331.785, end: 1334.545, category: 'sponsor_ad' } }] });
    expect(markCalls('not_ad', lines, ['s204'], '2:0', 'x')).toEqual({ calls: [{ tool: 'ads_label', args: { track: '2:0', item: 7, category: 'none' } }] });
    expect(markCalls('credit', lines, ['s204'], '2:0', 'x')).toEqual({ calls: [{ tool: 'ads_label', args: { track: '2:0', item: 7, category: 'voiceover_credit', action: 'keep' } }] });
    expect(markCalls('credit', lines, ['s203'], '2:0', 'x')).toMatchObject({ calls: [{ tool: 'ads_mark', args: { category: 'voiceover_credit', action: 'keep' } }] });
    expect(markCalls('noise', lines, ['s203'], '2:0', 'x')).toEqual({ calls: [{ tool: 'ads_noise', args: { track: '2:0', dub_start: 1335.2, dub_end: 1337.9, noise: true } }] });
    // Noise by rule can't be unmarked; a hand mark can.
    expect('why' in markCalls('unnoise', lines, ['s202'], '2:0', 'x')).toBe(true);
    expect(markCalls('unnoise', lines, ['s206'], '2:0', 'x')).toMatchObject({ calls: [{ tool: 'ads_noise', args: { noise: false } }] });
    expect('why' in markCalls('mute', lines, ['s202'], '2:0', 'x')).toBe(true);
    expect('why' in markCalls('not_ad', lines, ['s203'], '2:0', 'x')).toBe(true);
  });
  it('a word selection gives the words range; Space plays the lines with 2 s around', () => {
    const w = { line: 's204', from: 3, to: 6 };
    expect(wordsRange(lines, w)).toEqual({ start: 1350.1, end: 1353.2 });
    expect(wordsText(lines, w)).toBe('Заходьте на наш телеграм.');
    expect(markCalls('mute', lines, ['s204'], '2:0', 'telegram_promo', w)).toEqual({ calls: [{ tool: 'ads_mark', args: { track: '2:0', start: 1350.1, end: 1353.2, category: 'telegram_promo' } }] });
    expect('why' in wordsRange(lines, { line: 's203', from: 0, to: 1 })).toBe(true);
    expect(playRange(lines, ['s203', 's204'])).toEqual({ from: 1329.785, to: 1355.211 });
    expect(playRange(lines, [], w)).toEqual({ from: 1348.1, to: 1355.2 });
  });
});

describe('subtitle ad findings on the Text tab', () => {
  const it0 = (key: string, state: string, numbers: Record<string, unknown>) => ({
    key: `subads:${key}`, track: '5:2', track_name: 'Signs', state, start_secs: 0, end_secs: 1, kind: 'sub_ad', template: 'subtitle_ad',
    numbers: { key, ...numbers }, options: [], counts: true,
  }) as any;
  const items = [
    it0('qr@10-20', 'confirmed', { kind: 'qr', cues: [11, 12, 13], action: 'delete', suggested: 'delete', options: ['delete', 'keep'] }),
    it0('payment@30-30', 'suggested', { kind: 'payment', cues: [31], action: 'trim', suggested: 'trim', options: ['trim', 'delete', 'keep'] }),
    it0('link@40-40', 'rejected', { kind: 'link', cues: [41], action: 'keep', suggested: 'delete', options: ['delete', 'keep'], not_ad: true }),
    it0('credit_block@50-52', 'needs', { kind: 'credit_block', cues: [51, 52], action: 'keep', suggested: 'keep', options: ['trim', 'delete', 'keep'] }),
    it0('banner@60-60', 'rejected', { kind: 'banner', cues: [61], action: 'keep', suggested: 'delete', options: ['delete', 'keep'] }),
    { ...it0('promo@1-1', 'suggested', { kind: 'promo', cues: [2] }), track: '9:9' },
  ];
  const m = subAdMarks(items, '5:2');
  it('marks every cue of a finding with its kind and state; another track’s are left out', () => {
    expect([...m.keys()]).toEqual([11, 12, 13, 31, 41, 51, 52, 61]);
    expect(m.get(11)).toMatchObject({ kindWords: 'QR code', state: 'confirmed', stateWords: 'confirmed · removed', first: true });
    expect(m.get(12)!.first).toBe(false);
    expect(m.get(31)).toMatchObject({ kindWords: 'payment', state: 'suggested', stateWords: 'suggested · trim', remove: 'trim' });
    expect(m.get(41)).toMatchObject({ state: 'not_ad', stateWords: 'not an ad · kept' });
    expect(m.get(51)).toMatchObject({ kindWords: 'credit block', state: 'needs', stateWords: 'needs a decision', remove: 'delete' });
    expect(m.get(61)).toMatchObject({ state: 'kept', stateWords: 'kept' });
  });
  it('Remove / Keep / Not an ad send subtitle_ad_decide', () => {
    expect(subAdReq(m.get(31)!, 'remove')).toEqual({ track: '5:2', finding: 'payment@30-30', action: 'trim' });
    expect(subAdReq(m.get(51)!, 'remove')).toEqual({ track: '5:2', finding: 'credit_block@50-52', action: 'delete' });
    expect(subAdReq(m.get(11)!, 'keep')).toEqual({ track: '5:2', finding: 'qr@10-20', action: 'keep', not_ad: false });
    expect(subAdReq(m.get(11)!, 'not_ad')).toEqual({ track: '5:2', finding: 'qr@10-20', action: 'keep', not_ad: true });
  });
  it('the Ads filter keeps the marked cues', () => {
    const lines = subLines([{ n: 30, s: 1, e: 2, t: 'Привіт' }, { n: 31, s: 3, e: 4, t: 'monobank.ua/jar/x' }], m);
    expect(filterLines(lines, 'ads').map((l) => l.n)).toEqual([31]);
    expect(filterCounts(lines).ads).toBe(1);
  });
});
