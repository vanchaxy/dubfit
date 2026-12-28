import { describe, expect, it } from 'vitest';
import type { Group, PoolSource, Row, TrackRoles } from './model';
import {
  ACCEPTED_KINDS, BASE_RADIO_TITLE, baseChangeQuestion, bestMark, diagFindings, diagWords, fileRows, followers, inspectorFields, intakeTitle, streamLines,
  syncButton, syncedToArgs, syncedToOptions, syncedToValue, syncedToWord,
} from './intake';

const row = (o: Partial<Row>): Row => ({
  track: '2:0', kind: 'audio', name: 'Ukrainian DUB (StudioA)', caption: 'AAC 2.0 · 303 kbps', role: 'fit', role_label: 'Fit to reference',
  role_options: ['fit', 'drop'], in_output: true, position: 3, reference: null, reference_options: [], referenced_by: 0,
  lang: 'ukr', lang_name: 'Ukrainian', vo_type: 'DUB', source_label: null, studio: 'StudioA', sub_kind: null, translator: null,
  default: false, forced: false, commentary: false, title: null, title_preview: null, own_title: null,
  facts: { format: 'AAC', channels: '2.0', bitrate_kbps: 303 }, suggested: {}, needs: {}, hints: [], original: false, base: false,
  ...o,
});

const src = (o: Partial<PoolSource>): PoolSource => ({ id: 0, path: 'D:\\x\\base.mkv', kind: 'container', base: false, chapters: 0, fonts: 0, streams: [], ...o });

/** An episode: a Blu-ray base, an .mka dub, a dub release with
 * subtitles and an .mks with subtitles only. */
const pool: PoolSource[] = [
  src({ id: 3, path: 'D:\\media\\Example.Show.S01E01.HBO.mks', streams: [
    { track: '3:0', kind: 'subtitles', codec: 'ass', lang: 'ukr' }, { track: '3:1', kind: 'subtitles', codec: 'ass', lang: 'ukr' }] }),
  src({ id: 0, path: 'D:\\media\\base.mkv', base: true, streams: [
    { track: '0:0', kind: 'video', codec: 'h264', lang: 'und' }, { track: '0:1', kind: 'audio', codec: 'flac', lang: 'jpn' },
    { track: '0:2', kind: 'audio', codec: 'flac', lang: 'eng' }, { track: '0:3', kind: 'subtitles', codec: 'ass', lang: 'eng' }] }),
  src({ id: 1, path: '/m/Example.Show.S01E01.ПрикладПродакшн.mka', kind: 'audio', streams: [{ track: '1:0', kind: 'audio', codec: 'aac', lang: 'ukr' }] }),
  src({ id: 2, path: '/m/StudioA.mkv', streams: [{ track: '2:0', kind: 'audio', codec: 'aac', lang: 'ukr' }, { track: '2:1', kind: 'video', codec: 'h264', lang: 'und' }] }),
];

const roles = {
  groups: [
    { source: 0, file_name: 'base.mkv', base: true, kind: 'container', title: 'Example Show S01E01', caption: '', rows: [
      row({ track: '0:0', kind: 'video', name: 'Video', caption: 'H264 · 1920×1080 · 23.976 fps', role: 'keep', base: true }),
      row({ track: '0:1', name: 'Japanese audio (base)', caption: 'FLAC 2.0 · original language', role: 'reference_keep', lang: 'jpn', base: true, original: true, pool_title: 'Japanese' }),
      row({ track: '0:2', name: 'English audio (base)', caption: 'FLAC 2.0', role: 'drop', in_output: false, lang: 'eng', base: true }),
      row({ track: '0:3', kind: 'subtitles', name: 'English subtitles — Full (base)', caption: 'ASS', role: 'keep', lang: 'eng', base: true, pool_title: 'Full Subtitles [SubGroup]' }),
    ] },
    { source: 2, file_name: 'StudioA.mkv', base: false, kind: 'container', title: 'StudioA.mkv', caption: '', rows: [row({}), row({ track: '2:1', kind: 'video', caption: 'H264', role: 'drop', in_output: false })] },
    { source: 1, file_name: 'x.mka', base: false, kind: 'audio', title: '', caption: '', rows: [row({ track: '1:0', caption: 'AAC 2.0 · 256 kbps' })] },
  ] as Group[],
  bitrate_missing: ['2:0'],
} as unknown as TrackRoles;

describe('1 Base and sources', () => {
  it('lists every file, the base first, with its kind, streams and import check', () => {
    const rows = fileRows(pool, roles, {
      'D:\\media\\base.mkv': { state: 'done', findings: [] },
      '/m/StudioA.mkv': { state: 'done', findings: [{ kind: 'leading_silence', severity: 'info', message: 'starts with 0.21 s of silence' }] },
      '/m/Example.Show.S01E01.ПрикладПродакшн.mka': { state: 'checking' },
    });
    expect(rows.map((r) => r.name)).toEqual(['base.mkv', 'Example.Show.S01E01.ПрикладПродакшн.mka', 'StudioA.mkv', 'Example.Show.S01E01.HBO.mks']);
    expect(rows.map((r) => r.kind)).toEqual(['the base', 'audio', 'release', 'subtitles only']);
    expect(rows[0].streams).toBe('video H264 · 1920×1080 · 23.976 fps · 2 audio · 1 subtitle track');
    expect(rows[1].streams).toBe('1 audio AAC 2.0 · 256 kbps');
    expect(rows[2].streams).toBe('video H264 · 1 audio AAC 2.0 · 303 kbps · no bitrate tag — measuring');
    expect(rows[3].streams).toBe('2 subtitles');
    expect(rows[0].diag).toMatchObject({ text: 'nothing to note', glyph: '✓', cls: 'ok' });
    expect(rows[1].diag.text).toBe('checking…');
    expect(rows[2].diag).toMatchObject({ text: 'starts with 0.21 s of silence', glyph: 'i' });
    expect(rows[3].diag.text).toBe('not checked yet');
  });
  it('offers the base radio only for files with video', () => {
    const rows = fileRows(pool, roles);
    expect(rows.map((r) => r.canBase)).toEqual([true, false, true, false]);
    expect(rows[0].base).toBe(true);
    expect(BASE_RADIO_TITLE).toBe("The base: its video is the output's");
  });
  it('puts the most serious finding first and counts the rest', () => {
    const d = diagWords({ state: 'done', findings: [
      { kind: 'leading_silence', severity: 'info', message: 'starts with 0.2 s of silence' },
      { kind: 'crc_errors', severity: 'warning', message: '3 frames with CRC errors' }] });
    expect(d).toMatchObject({ text: '3 frames with CRC errors · 1 more', glyph: '!', cls: 'warn' });
    expect(diagWords({ state: 'failed', error: 'ffprobe missing' }).text).toBe("couldn't check: ffprobe missing");
  });
  it('says the core\'s notes, not its raw findings', () => {
    // The Opus base, one dub's priming frame, another's resample rounding
    // (hidden by the core) and a third one's clipping.
    const base = diagFindings({
      findings: [{ kind: 'not_indexable', severity: 'info', stream: 1, message: 'Opus: no frame-level editing; decoded paths only' }],
      notes: [],
    });
    expect(diagWords({ state: 'done', findings: base })).toMatchObject({ text: 'nothing to note', glyph: '✓' });
    const studioA = diagFindings({
      findings: [{ kind: 'decode_length', severity: 'warning', stream: 1, message: 'decoded preview has 69720064 samples, the frame index implies 69721088 (+1024 = +1.00 unit(s))', value: 1024 }],
      notes: [{ kind: 'decode_length', severity: 'info', stream: 1, text: 'AAC priming frame skipped (normal).', detail: 'decoded preview has 69720064 samples, the frame index implies 69721088 (+1024 = +1.00 unit(s))', value: 1024 }],
    });
    const w = diagWords({ state: 'done', findings: studioA });
    expect(w).toMatchObject({ text: 'AAC priming frame skipped (normal).', glyph: 'i', cls: 'acc' });
    expect(w.more[0]).toContain('(decoded preview has 69720064 samples');
    const studioD = diagFindings({ notes: [
      { kind: 'first_frame_silent', severity: 'info', text: 'x' },
      { kind: 'clipping', severity: 'warning', stream: 1, text: 'Clips 7950 times (peaks at full scale, 0.66 dBFS). Listen there on Check.', detail: '7950 full-scale sample(s); peak 0.66 dBFS' }] });
    expect(diagWords({ state: 'done', findings: studioD })).toMatchObject({ text: 'Clips 7950 times (peaks at full scale, 0.66 dBFS). Listen there on Check. · 1 more', glyph: '!' });
    // An older core without notes: its findings as they are.
    expect(diagFindings({ findings: [{ kind: 'clipping', severity: 'warning', message: 'raw' }] })[0].message).toBe('raw');
  });
  it('shows a moved file as missing', () => {
    const rows = fileRows([src({ id: 4, path: '/gone.mkv', missing: true })], null);
    expect(rows[0]).toMatchObject({ missing: true, diag: { glyph: '×', text: 'missing — the file is not where it was' } });
  });
  it('asks before another base only when synced dubs would start over', () => {
    expect(baseChangeQuestion('StudioA.mkv', 0)).toBeNull();
    expect(baseChangeQuestion('StudioA.mkv', 3)).toBe(
      "Make StudioA.mkv the base? Its video becomes the output's and the dubs are matched against its audio: 3 dubs that are already synced will need Sync again. It is one undo step.");
    expect(baseChangeQuestion('a.mkv', 1)).toContain('1 dub that is already synced');
  });
  it('titles the screen with the count and names the accepted kinds', () => {
    expect(intakeTitle(10)).toBe('Base and sources — 10 files');
    expect(intakeTitle(1)).toBe('Base and sources — 1 file');
    expect(intakeTitle(0)).toBe('Base and sources');
    expect(ACCEPTED_KINDS).toContain('mks');
  });
  it('lists the base streams in the inspector', () => {
    const v = streamLines(roles.groups[0]);
    expect(v[0]).toEqual({ kind: 'VIDEO', name: 'H264 · 1920×1080 · 23.976 fps', detail: '', note: 'the output video' });
    expect(v[1]).toEqual({ kind: 'AUDIO', name: 'Japanese audio', detail: '“Japanese” · FLAC 2.0', note: 'original' });
    expect(v[2].note).toBe('not in the output');
    expect(v[3]).toMatchObject({ kind: 'SUBS', detail: '“Full Subtitles [SubGroup]” · ASS' });
  });
});

describe('2 Track roles', () => {
  const fits = [{ track: '2:0', name: 'Ukrainian DUB (StudioA)' }, { track: '6:0', name: 'Ukrainian MVO (StudioC)' }];
  const sub = (o: Partial<Row> = {}) => row({ track: '3:0', kind: 'subtitles', role: 'sync', name: 'Ukrainian subtitles — Forced (HBO)', facts: null, follow_options: fits, ...o });

  it('never offers speech for a Forced track', () => {
    const forced = sub({ sub_sync: { method: 'base_subs', auto: true, offset_ms: 0, forced: true, base_subs: true } });
    const full = sub({ sub_sync: { method: 'base_subs', auto: true, offset_ms: 0, forced: false, base_subs: true } });
    expect(syncedToOptions(forced).map((o) => o.value)).toEqual(['auto', 'base_subs', 'follow:2:0', 'follow:6:0', 'manual']);
    expect(syncedToOptions(full).map((o) => o.value)).toContain('speech');
    expect(syncedToOptions(sub({ sub_sync: { method: 'manual', auto: true, offset_ms: 0, forced: true, base_subs: false } }))
      .find((o) => o.value === 'base_subs')).toMatchObject({ disabled: true });
  });
  it('words and values of Synced to', () => {
    expect(syncedToWord(sub({ sub_sync: { method: 'base_subs', auto: true, offset_ms: 0, forced: true, base_subs: true } }))).toBe('base subtitles');
    expect(syncedToWord(sub({ follows: fits[1], sub_sync: { method: 'follow', auto: true, offset_ms: 0, forced: false, base_subs: true } }))).toBe('⛓ follows StudioC');
    expect(syncedToWord(sub({ sub_sync: { method: 'manual', auto: false, offset_ms: 0, forced: true, base_subs: false } }))).toBe('keep as is');
    expect(syncedToWord(sub({ sub_sync: { method: 'manual', auto: false, offset_ms: -120, forced: true, base_subs: false } }))).toBe('by hand (−120 ms)');
    expect(syncedToValue(sub({ sub_sync: { method: 'base_subs', auto: true, offset_ms: 0, forced: true, base_subs: true } }))).toBe('auto');
    expect(syncedToValue(sub({ follows: fits[0], sub_sync: { method: 'follow', auto: false, offset_ms: 0, forced: false, base_subs: true } }))).toBe('follow:2:0');
    expect(syncedToArgs('3:0', 'follow:2:0')).toEqual({ track: '3:0', method: 'follow', reference: '2:0' });
    expect(syncedToArgs('3:0', 'manual')).toEqual({ track: '3:0', method: 'manual', offset_ms: 0 });
    expect(syncedToArgs('3:0', 'base_subs')).toEqual({ track: '3:0', method: 'base_subs' });
  });
  it('names the main button from the counts', () => {
    const dubs = Array.from({ length: 8 }, (_, i) => row({ track: `${i + 1}:0` }));
    const subs = Array.from({ length: 10 }, (_, i) => sub({ track: `9:${i}` }));
    expect(syncButton([...dubs, ...subs], false)).toBe('Sync 8 dubs and 10 subtitle tracks');
    expect(syncButton([...dubs, ...subs], true)).toBe('Sync 8 dubs and 10 subtitle tracks…');
    expect(syncButton([dubs[0]], false)).toBe('Sync 1 dub');
    expect(syncButton([subs[0]], false)).toBe('Sync 1 subtitle track');
    expect(syncButton([row({ role: 'keep' })], false)).toBe('Continue to Sync');
  });
  it('lists the inspector fields in order, with what applies', () => {
    const f = inspectorFields(row({}));
    expect(f.map((x) => x.label)).toEqual(['Role', 'Synced to', 'Language', 'Type', 'Studio', 'Source', 'Commentary', 'Title', 'Compatibility copy', 'Subtitles that follow it']);
    expect(f.filter((x) => !x.applies).map((x) => x.key)).toEqual(['compat']);
    const s = inspectorFields(sub());
    expect(s.filter((x) => !x.applies).map((x) => x.key)).toEqual(['commentary', 'compat', 'followers']);
    expect(inspectorFields(row({ facts: { format: 'TrueHD', channels: '7.1' } })).find((x) => x.key === 'compat')?.applies).toBe(true);
  });
  it('finds the subtitles that follow a dub and the best match mark', () => {
    const rows = [row({}), sub({ follows: fits[0] }), sub({ track: '3:1', follows: fits[1] })];
    expect(followers(rows, '2:0').map((r) => r.track)).toEqual(['3:0']);
    const scores = [{ track: '0:1', name: 'Japanese audio (base)', psr: 72 }, { track: '0:2', name: 'English audio (base)', psr: 54 }];
    expect(bestMark(row({ reference: { track: '0:1', name: 'Japanese' }, best_base: { track: '0:1', name: 'Japanese audio (base)', clear: true, scores, chunks: 30 } })))
      .toEqual({ text: 'best match', use: null });
    expect(bestMark(row({ reference: { track: '0:2', name: 'English' }, best_base: { track: '0:1', name: 'Japanese audio (base)', clear: true, scores, chunks: 30 } })))
      .toEqual({ text: 'best: Japanese', use: '0:1' });
    expect(bestMark(row({ best_base: { track: '0:1', name: 'Japanese audio (base)', clear: false, scores, chunks: 30 } }))?.text).toBe('no clear best');
  });
});
