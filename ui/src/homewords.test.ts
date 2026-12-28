import { describe, expect, it } from 'vitest';
import { checkSummary, checkText, checkView, fileHead, glanceState, recentRows, stepLabel, trackHead, whenWords, type Glance, type ReleaseCheckReply } from './homewords';

const now = new Date(2026, 11, 2, 15, 0);
const at = (d: number, h = 10) => new Date(2026, 11, d, h).getTime() / 1000;
const g = (o: Partial<Glance>): Glance => ({ path: 'D:\\x\\a.dubfit', kind: 'film', name: 'a', folder: 'D:\\x', open: 0, muxed: false, episodes: 0, ...o });

describe('Home: recent rows', () => {
  it('kind, name, folder, state and when, newest first', () => {
    const rows = recentRows([
      g({ path: 'D:\\films\\Film.dubfit', name: 'A film', folder: 'D:\\films', muxed: true, step: 7, modified: new Date(2026, 10, 28).getTime() / 1000 }),
      g({ path: 'D:\\shows\\Example Show.dubseason', kind: 'season', name: 'Example Show', folder: 'D:\\shows', episodes: 13, episode: 'S01E01', step: 5, open: 3, modified: at(2) }),
      g({ path: 'D:\\shows\\Example Show.episodes\\S01E01.dubfit', kind: 'episode', name: 'Example Show S01E01', folder: 'D:\\shows\\Example Show.episodes', step: 5, open: 3, modified: at(2, 9) }),
    ], now);
    expect(rows.map((r) => [r.kind, r.name, r.state, r.when])).toEqual([
      ['SEASON', 'Example Show', 'S01E01 in Check · 3 open', 'today'],
      ['EPISODE', 'Example Show S01E01', 'Check · 3 open', 'today'],
      ['FILM', 'A film', '✓ muxed', '28 Nov'],
    ]);
    expect(rows[0].cls).toBe('warn');
    expect(rows[2].cls).toBe('ok');
    expect(rows[0].season).toBe(true);
  });
  it('the step names of the six steps from the workflow’s seven', () => {
    expect(glanceState(g({ step: 1 })).text).toBe('Base and sources');
    expect(glanceState(g({ step: 2 })).text).toBe('Base and sources');
    expect(glanceState(g({ step: 4 })).text).toBe('Sync');
    expect(glanceState(g({ step: 6, open: 0 }))).toEqual({ text: 'Render + QC', cls: 'acc' });
    expect(stepLabel(5)).toBe('4 Check');
    expect(stepLabel(7)).toBe('6 Mux');
  });
  it('seasons: no episodes, all muxed, next not started; gone and unreadable files', () => {
    expect(glanceState(g({ kind: 'season', episodes: 0 })).text).toBe('no episodes matched');
    expect(glanceState(g({ kind: 'season', episodes: 3, muxed: true })).text).toBe('✓ muxed');
    expect(glanceState(g({ kind: 'season', episodes: 3, episode: 'S01E04' })).text).toBe('S01E04 not started');
    expect(glanceState(g({ kind: 'missing' }))).toEqual({ text: 'not found', cls: 'err' });
    expect(glanceState(g({ kind: 'unreadable' })).text).toBe("can't be read");
    expect(recentRows([g({ kind: 'missing' })], now)[0].missing).toBe(true);
  });
  it('an older project format is shown, not migrated', () => {
    expect(glanceState(g({ old_format: true }))).toEqual({ text: 'older format — opens and updates when you open it', cls: 'df-muted' });
    expect(glanceState(g({ kind: 'season', episodes: 3, episode: 'S01E02', old_format: true })).text).toBe('S01E02: older format — opens and updates when you open it');
  });
  it('when: today, yesterday, a date, another year', () => {
    expect(whenWords(at(2, 1), now)).toBe('today');
    expect(whenWords(at(1, 23), now)).toBe('yesterday');
    expect(whenWords(new Date(2025, 2, 3).getTime() / 1000, now)).toBe('3 Mar 2025');
    expect(whenWords(null, now)).toBe('');
  });
});

const reply: ReleaseCheckReply = {
  passes: false,
  season: [{ severity: 'error', rule: 'pages/4 §1.4–1.5', message: 'a season is one flat folder: the files are in different folders', plain: 'A season is one flat folder: the files are in different folders.' }],
  files: [{
    file: 'D:\\in\\raw.mkv', path: 'D:\\in\\raw.mkv', file_name: 'raw.mkv', release_name: null, name_error: 'no year', passes: false, errors: 1, warnings: 1,
    findings: [
      { severity: 'warn', rule: 'pages/4 §5.4.11', track: 1, message: 'the first audio track is \'jpn\', not Ukrainian', plain: 'The first audio track is jpn, not Ukrainian: put a Ukrainian track first.' },
      { severity: 'error', rule: 'pages/33', track: null, message: 'the file name does not parse as a release name', plain: 'The file name does not parse as a release name.' },
    ],
    tracks: [
      { id: 0, kind: 'video', codec: 'AVC/H.264/MPEG-4p10', lang: 'und', name: null, default: true, forced: false, commentary: false, findings: [] },
      { id: 1, kind: 'audio', codec: 'AAC', lang: 'jpn', name: 'Japanese', default: true, forced: false, commentary: false, findings: [
        { severity: 'warn', rule: 'pages/4 §5.4.11', track: 1, message: 'the first audio track is \'jpn\', not Ukrainian', plain: 'The first audio track is jpn, not Ukrainian: put a Ukrainian track first.' }] },
    ],
    general: [{ severity: 'error', rule: 'pages/33', track: null, message: 'the file name does not parse as a release name', plain: 'The file name does not parse as a release name.' }],
    mediainfo: null, mediainfo_note: 'MediaInfo is not available until MediaInfo is set up in Settings → Tools',
  }],
};

describe('Home: the MKV check result', () => {
  it('per file: the head, why the name is not a release name, general and per track rows', () => {
    const v = checkView(reply.files[0]);
    expect(v.head).toEqual({ text: '1 error · 1 note', cls: 'err' });
    expect(v.release).toBe("The file name isn't a release name (no year)");
    expect(v.general).toEqual([{ glyph: '×', cls: 'err', text: 'The file name does not parse as a release name.', rule: 'pages/33', detail: 'the file name does not parse as a release name' }]);
    expect(v.tracks.map((t) => t.head)).toEqual(['#0 Video · AVC/H.264/MPEG-4p10 · Default', '#1 Audio · jpn · AAC · “Japanese” · Default']);
    expect(v.tracks[1].lines[0]).toMatchObject({ glyph: '!', cls: 'warn' });
    expect(v.mediainfoNote).toContain('MediaInfo');
  });
  it('a passing file and the summary line', () => {
    expect(fileHead({ ...reply.files[0], passes: true, errors: 0, findings: [] })).toEqual({ text: 'PASS', cls: 'ok' });
    expect(checkSummary(reply)).toEqual({ text: '1 file of 1 with errors · 1 season error', cls: 'err' });
    expect(checkSummary({ files: [reply.files[0], reply.files[0]], season: [], passes: true }).text).toBe('All 2 files follow the utp rules');
    expect(trackHead({ id: 3, kind: 'subtitles', codec: 'SubRip/SRT', lang: 'ukr', name: null, default: false, forced: true, commentary: false, findings: [] })).toBe('#3 Subtitles · ukr · SubRip/SRT · Forced');
  });
  it('saved as text: every file, its rows and the season checks', () => {
    const t = checkText(reply, now);
    expect(t.split('\n').slice(0, 2)).toEqual(['utp rule check — 2026-12-02', '1 file of 1 with errors · 1 season error']);
    expect(t).toContain('raw.mkv: 1 error · 1 note');
    expect(t).toContain('  × The file name does not parse as a release name. [pages/33]');
    expect(t).toContain(' #0 Video · AVC/H.264/MPEG-4p10 · Default\n  ✓ no findings');
    expect(t).toContain('Across the files (season)\n  × A season is one flat folder: the files are in different folders. [pages/4 §1.4–1.5]');
  });
});
