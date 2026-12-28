import { describe, expect, it } from 'vitest';
import type { FitSummary, SyncStage } from './model';
import {
  analyzeArgs, cantMatchReason, offsetRange, shortName, cantMatchWays, wayArgs, DEFAULT_RUN, rowActions, rowState, stageCell, stageCells, subLine, syncHeading, syncNote, syncResult, versus,
  predictedWords, subAdsCell, toleranceError, toleranceNote, largestFrameMs, STAGES, STAGE_HEAD, DEFAULT_TOLERANCE_MS,
} from './syncwords';
import type { Predicted } from './model';

const st = (name: SyncStage['name'], state: SyncStage['state'], words = '', progress?: number): SyncStage => ({ name, state, words, progress });
const done4 = (a = 'done', e = 'sting'): SyncStage[] => [st('match', 'done', '2 sections'), st('edits', 'done', '1 cut'), st('ads', 'done', a), st('ends', 'done', e)];
const fit = (name: string, o: Partial<FitSummary>): FitSummary => ({ track: name, kind: 'audio', name: `Ukrainian MVO (${name})`, reference: 'Japanese audio (base)', state: 'analyzed', ...o });

/** An episode with eight dubs: 2 done, 5 running, 1 queued. */
const example: FitSummary[] = [
  fit('ПрикладПродакшн', { stages: done4(), sections: [{ offset_secs: -2.78 }, { offset_secs: -3.14 }] as any,
    edits: { cuts: [{ at_secs: 600, secs: 0.6 }], fills: [], mutes: [], silences: [], speed: [] }, reencoded: { whole_track: false, secs: 0 } }),
  fit('StudioA', { stages: done4(), sections: [{ offset_secs: -2.79 }, { offset_secs: -3.43 }] as any,
    edits: { cuts: [], fills: [{ at_secs: 1400, secs: 10.7, place: 'tail' }], mutes: [], silences: [], speed: [] } }),
  fit('StudioB', { state: 'running', stages: [st('match', 'done', '2 sections'), st('edits', 'done', 'cut, fill'), st('ads', 'running', 'whisper', 0.62), st('ends', 'waiting')] }),
  fit('StudioC', { state: 'running', stages: [st('match', 'done', '2 sections'), st('edits', 'done', '1 cut'), st('ads', 'waiting'), st('ends', 'waiting')] }),
  fit('Studio D', { state: 'running', stages: [st('match', 'done', '5 sections'), st('edits', 'running', 'deriving', 0.5), st('ads', 'waiting'), st('ends', 'waiting')] }),
  fit('StudioF', { state: 'running', stages: [st('match', 'running', 'anchors', 0.8), st('edits', 'waiting'), st('ads', 'waiting'), st('ends', 'waiting')] }),
  fit('Студія Приклад', { state: 'running', reference: 'English audio (base)', stages: [st('match', 'running', 'fingerprints', 0.35), st('edits', 'waiting'), st('ads', 'waiting'), st('ends', 'waiting')] }),
  fit('Studio E', { state: 'running', stages: [st('match', 'waiting', 'queued'), st('edits', 'waiting', 'queued'), st('ads', 'waiting'), st('ends', 'waiting', 'queued')] }),
];

describe('3 Sync', () => {
  it('stage cells in words with their progress', () => {
    expect(stageCell(st('match', 'done', '2 sections'))).toEqual({ text: '✓ 2 sections', cls: 'ok', pct: 100, bar: 'ok' });
    expect(stageCell(st('ads', 'running', 'whisper', 0.62))).toMatchObject({ text: '▸ whisper 62 %', pct: 62, cls: 'acc' });
    expect(stageCell(st('match', 'running', 'anchors', 0.8)).text).toBe('▸ anchors 80 %');
    expect(stageCell(st('edits', 'waiting')).text).toBe('waiting');
    expect(stageCell(st('ads', 'skipped', 'not asked for')).text).toBe('– not asked for');
    expect(stageCell(st('ads', 'stale', 'analysed again since'))).toMatchObject({ text: '! analysed again since', cls: 'warn' });
    expect(stageCell(st('match', 'failed', 'no match'))).toMatchObject({ text: '× no match', cls: 'err' });
    expect(stageCell(undefined).text).toBe('waiting');
  });
  it('an episode mid-run: 2 done, 5 running (one queued), their words', () => {
    expect(example.map((f) => rowState(f))).toEqual(['done', 'done', 'running', 'running', 'running', 'running', 'running', 'queued']);
    expect(stageCells(example[2]).map((c) => c.text)).toEqual(['✓ 2 sections', '✓ cut, fill', '▸ whisper 62 %', 'waiting', 'waiting']);
    expect(stageCells(example[7]).map((c) => c.text)).toEqual(['queued', 'queued', 'waiting', 'queued', 'waiting']);
    expect(syncResult(example[0])).toBe('late 2.78 → 3.14 s · 1 cut · 0 s re-encoded');
    expect(syncResult(example[1])).toBe('late 2.79 → 3.43 s · end filled 10.7 s');
    expect(syncResult(example[7])).toBe('queued');
    expect(versus(example[6])).toBe('English');
    expect(syncNote(example)).toBe('Sync · 2 of 8 dubs done · 6 running');
    expect(syncHeading(example)).toBe('Sync — running');
  });
  it('short names of dubs', () => {
    expect(shortName('Ukrainian DUB (StudioA)')).toBe('StudioA');
    expect(shortName('Ukrainian DUB (Example.Show.S01E01.Studio.E.mkv)')).toBe('Studio E');
    expect(shortName('English audio (base)')).toBe('English audio (base)');
    expect(subLine({ track: 's', kind: 'subtitles', name: 'x', state: 'not_analyzed', waits_for: 'Ukrainian DUB (Example.Show.S01E01.StudioC.mkv)' }).text)
      .toBe('waits for StudioC’s edits, then follows them');
  });
  it('the offset range over the sections', () => {
    const sec = (offset_secs: number) => ({ offset_secs }) as any;
    expect(offsetRange(fit('a', { sections: [sec(-2.79), sec(-3.43)] }))).toBe('late 2.79 → 3.43 s');
    expect(offsetRange(fit('a', { sections: [sec(0.23)] }))).toBe('early 0.23 s');
    expect(offsetRange(fit('a', { sections: [sec(-19.2), sec(-19.8)] }))).toBe('late 19.2 → 19.8 s');
    expect(offsetRange(fit('a', { sections: [sec(-0.2), sec(0.1)] }))).toBe('late 0.20 s → early 0.10 s');
  });
    it('actions per row state', () => {
    expect(rowActions('running')).toEqual(['Stop']);
    expect(rowActions('queued')).toEqual(['Stop']);
    expect(rowActions('done')).toEqual(['Check', 'Again…']);
    expect(rowActions('cant_match')).toEqual(['Again…']);
    expect(rowActions('not_started')).toEqual(['Sync']);
  });
  it('ads asked for in this run wait for the match; Start / end can be turned off', () => {
    const f = fit('x', { stages: [st('match', 'done', '1 section'), st('edits', 'done', 'no changes'), st('ads', 'skipped', 'not asked for'), st('ends', 'done', 'clean')] });
    expect(stageCells(f, { adsPending: true })[2].text).toBe('waiting');
    expect(stageCells(f, { endsOff: true })[3].text).toBe('– not asked for');
  });
  it("a dub that can't be matched: red with the reason and three ways on", () => {
    const f = fit('Studio E', { state: 'failed', error: "Couldn't find matching content between this dub and the Japanese audio (base). Is it the same episode?",
      stages: [st('match', 'failed', 'no match'), st('edits', 'waiting'), st('ads', 'waiting'), st('ends', 'waiting')] });
    expect(rowState(f)).toBe('cant_match');
    expect(cantMatchReason(f)).toContain("Couldn't find matching content");
    expect(syncResult(f)).toBe(f.error);
    const w = cantMatchWays('English');
    expect(w.map((x) => x.label)).toEqual(['Against English…', 'A wider search…', 'Sync it by hand (Check → Match)']);
    expect(w.map((x) => x.enabled)).toEqual([true, true, true]);
    expect(cantMatchWays(null)[0].label).toBe('Against the other base track…');
    expect(cantMatchWays(null)[0].enabled).toBe(false);
    // The run's arguments carry the other track or the wide search.
    expect(wayArgs('other', '2:1', DEFAULT_RUN, '1:2')).toMatchObject({ track: '2:1', reference: '1:2' });
    expect(wayArgs('wide', '2:1', DEFAULT_RUN, null)).toMatchObject({ track: '2:1', search: 'wide' });
    expect(wayArgs('other', '2:1', DEFAULT_RUN, null)).toBeNull();
    expect(wayArgs('hand', '2:1', DEFAULT_RUN, '1:2')).toBeNull();
    // Another failure is not "can't be matched".
    expect(rowState(fit('y', { state: 'failed', error: 'The analysis stopped with an error.', stages: [st('match', 'failed', 'error')] }))).toBe('failed');
    expect(syncHeading([f])).toBe("Sync — 1 dub can't be matched");
  });
  it('the subtitles lines', () => {
    const sub = (o: Partial<FitSummary>): FitSummary => ({ track: 's', kind: 'subtitles', name: 'Ukrainian subtitles — Full (HBO)', state: 'analyzed', ...o });
    expect(subLine(sub({ sync_method: 'base_subs', reference: 'English subtitles — Full (base)' }))).toEqual({ text: '✓ aligned to the base’s English cues', cls: 'ok' });
    expect(subLine(sub({ state: 'not_analyzed', waits_for: 'Ukrainian MVO (StudioC)' })).text).toBe('waits for StudioC’s edits, then follows them');
    expect(subLine(sub({ follows: 'Ukrainian MVO (StudioC)', sync_method: 'follow' })).text).toBe('✓ follows StudioC');
    expect(subLine(sub({ sync_method: 'manual' })).text).toBe('kept as they are');
    expect(subLine(sub({ state: 'running', job: { id: 1, progress: 0.4, stage: '' } })).text).toBe('▸ syncing 40 %');
  });
  it('What runs: the analyse arguments carry no limit (the tolerance is the project\'s)', () => {
    expect(analyzeArgs('2:0', DEFAULT_RUN)).toEqual({ track: '2:0', speed_strategy: 'auto', drift_plan: 'auto', ads: true, llm: true });
    expect(analyzeArgs('2:0', { ...DEFAULT_RUN, speed: 'patches', drift: 'frame_copy' })).toEqual({ track: '2:0', speed_strategy: 'patches', drift_plan: 'frame_copy', ads: true, llm: true });
    // Ads off, keywords only.
    expect(analyzeArgs('2:0', { ...DEFAULT_RUN, ads: false, llm: false })).toMatchObject({ ads: false, llm: false });
  });
  it('the sync tolerance field: range and the note below half an audio frame', () => {
    expect(DEFAULT_TOLERANCE_MS).toBe(40);
    expect(toleranceError(40)).toBeNull();
    expect(toleranceError(0)).toBeNull();
    expect(toleranceError(101)).toBe('Use 0 to 100 ms');
    expect(toleranceError(-1)).toBe('Use 0 to 100 ms');
    // AAC 48 kHz: half of 21.3 + 2 = 12.7 ms; AAC 44.1 kHz 13.6 ms; AC-3 18 ms.
    expect(toleranceNote(10, 1024 / 48)).toBe('Below half an audio frame (12.7 ms): only a full re-encode can meet it');
    expect(toleranceNote(13, 1024 / 44.1)).toBe('Below half an audio frame (13.6 ms): only a full re-encode can meet it');
    expect(toleranceNote(17, 32)).toBe('Below half an audio frame (18.0 ms): only a full re-encode can meet it');
    expect(toleranceNote(20, 32)).toBeNull();
    expect(largestFrameMs([])).toBeCloseTo(21.333, 2);
    const p = (frame_ms: number): FitSummary => fit('x', { predicted: { words: 'within 9 ms', worst_ms: 9, tolerance_ms: 40, over: 0, frame_ms, stale: false, stretches: [] } });
    expect(largestFrameMs([p(1024 / 48), p(32)])).toBe(32);
  });
  it('the predicted sync: its cell and the result sentence', () => {
    expect(STAGES).toEqual(['match', 'edits', 'ads', 'ends', 'check']);
    expect(STAGE_HEAD.check).toBe('Sync check');
    const pr = (o: Partial<Predicted>): Predicted => ({ words: 'within 9 ms', worst_ms: 9, tolerance_ms: 40, over: 0, frame_ms: 21.33, stale: false, stretches: [], ...o });
    const f = fit('StudioA', { stages: [...done4(), st('check', 'done', 'within 9 ms')], sections: [{ offset_secs: -2.79 }] as any, predicted: pr({}) });
    expect(stageCells(f)[4].text).toBe('✓ within 9 ms');
    expect(syncResult(f)).toBe('late 2.79 s · predicted sync: within 9 ms');
    expect(predictedWords(f)).toEqual({ text: 'predicted sync: within 9 ms', cls: 'ok' });
    const over = fit('StudioA', { predicted: pr({ words: 'up to 31 ms in 1 stretch', over: 1, worst_ms: 31, tolerance_ms: 20 }) });
    expect(predictedWords(over)).toEqual({ text: 'predicted sync: up to 31 ms in 1 stretch', cls: 'warn' });
    expect(predictedWords(fit('x', { predicted: pr({ stale: true }) }))?.text).toBe('predicted sync: within 9 ms · out of date');
    expect(predictedWords(fit('x', { predicted: pr({ note: 'not predicted: a whole-track retime', worst_ms: 0 }) }))?.text).toBe('not predicted: a whole-track retime');
    expect(predictedWords(fit('x', {}))).toBeNull();
  });
});

describe('Sync’s Ads column of a subtitle row', () => {
  it('says scanned with what was found, clean, not scanned, running or image', () => {
    expect(subAdsCell(undefined)).toMatchObject({ text: '—', scan: null });
    expect(subAdsCell({ scanned: false, image: false, running: false, found: 0 })).toMatchObject({ text: 'not scanned', scan: 'Scan' });
    expect(subAdsCell({ scanned: true, image: false, running: false, found: 0, cues: 412 })).toMatchObject({ text: '✓ clean', cls: 'ok', scan: 'Scan again', title: 'Scanned 412 cues: no ads found' });
    expect(subAdsCell({ scanned: true, image: false, running: false, found: 4, open: 2, removed: 1, kept: 3 })).toMatchObject({ text: '4 found · 2 open · 1 removed · 3 kept', cls: 'warn' });
    expect(subAdsCell({ scanned: true, image: false, running: false, found: 2, open: 0, removed: 2, kept: 0 })).toMatchObject({ text: '2 found · 2 removed', cls: 'ok' });
    expect(subAdsCell({ scanned: false, image: false, running: true, found: 0 })).toMatchObject({ text: '▸ scanning…', scan: null });
    expect(subAdsCell({ scanned: false, image: true, running: false, found: 0 })).toMatchObject({ text: 'image — check by eye', scan: null });
  });
});
