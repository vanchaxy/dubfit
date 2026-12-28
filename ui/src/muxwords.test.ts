import { describe, expect, it } from 'vitest';
import type { OutTrack } from './model';
import { canMux, delayWords, flagWords, MUX_PLACES, muxApproveArgs, muxDialog, NAMING_GROUPS, originWords, readBackNote, readBackRows, ruleHead, ruleLines, writtenWords } from './muxwords';

const T = (n: number, kind: OutTrack['kind'], o: Partial<OutTrack> = {}): OutTrack => ({
  n, out_id: n - 1, kind, name: null, title: null, lang: 'ukr', lang_name: 'Ukrainian', default: false, forced: false, commentary: false, origin: 'kept', findings: [], ...o,
});

// An episode's output: video, 8 dubs, Japanese and English kept,
// 10 subtitle tracks (6 synced, 4 kept).
const example: OutTrack[] = [
  T(1, 'video', { from_base: true, lang: 'jpn', lang_name: 'Japanese' }),
  T(2, 'audio', { origin: 'fitted', name: 'Ukrainian DUB (StudioA)', default: true, reencoded: { whole_track: false, secs: 0.06 }, source: 'StudioA.mkv' }),
  ...[8.45, 0.1, 9.9, 0, 0.06, 0.07, 5.85].map((s, i) => T(3 + i, 'audio', { origin: 'fitted', reencoded: { whole_track: false, secs: s } })),
  T(10, 'audio', { lang: 'jpn', lang_name: 'Japanese', from_base: true }),
  T(11, 'audio', { lang: 'eng', lang_name: 'English', from_base: true }),
  T(12, 'subtitles', { origin: 'synced', sync_method: 'base_subs', default: true, forced: true, source: 'HBO.mks' }),
  ...Array.from({ length: 5 }, (_, i) => T(13 + i, 'subtitles', { origin: 'synced', sync_method: 'base_subs', source: 'HBO.mks' })),
  ...Array.from({ length: 4 }, (_, i) => T(18 + i, 'subtitles', { lang: 'eng', lang_name: 'English', from_base: true })),
];

describe('Mux tabs', () => {
  it('gives every input and action a place on the three tabs or in the dialog', () => {
    const fields = NAMING_GROUPS.flatMap((g) => g.fields);
    for (const f of ['title', 'aka', 'locale', 'year', 'episode_form', 'episode_name', 'cut', 'hybrid', 'ratio', 'repack', 'edition', 'region', 'three_d', 'source', 'kind', 'resolution', 'hdr', 'vcodec', 'acodec', 'channels', 'object', 'tag', 'imdb', 'tmdb', 'tvdb']) {
      expect(fields).toContain(f);
    }
    expect(NAMING_GROUPS.map((g) => g.name)).toEqual(['What it is', 'Version', 'Source and video', 'Audio field', 'Tag', 'Database IDs']);
    const all = ['naming form', 'shown / required / optional with the reason', 'suggestions with their reason', 'take from the base again', 'release name as labelled parts', 'file name', 'MKV Title', 'database IDs',
      'output tracks in mux order', 'cover', 'chapters', 'scene check', 'snap all to scene starts', 'tags', 'strip junk', 'attachments', 'fonts', 'utp rule check', 'QC failure needs a reason', 'mux',
      'file written', 'titles updated from the final file', 'post-mux check of every track', 'MediaInfo summary', 'MediaInfo cross-check', 'MediaInfo full text', 'naming changed since this mux'];
    for (const x of all) expect(MUX_PLACES[x], x).toBeTruthy();
  });

  it('words each track\'s origin, flags and delay (the HBO subtitles are synced to the base subtitles)', () => {
    expect(originWords(example[1])).toBe('fitted · 0.06 s re-encoded');
    expect(originWords(example[5])).toBe('fitted · copied');
    expect(originWords(T(2, 'audio', { origin: 'fitted', reencoded: { whole_track: true } }))).toBe('fitted · re-encoded whole');
    expect(originWords(example[9])).toBe('base · kept');
    expect(originWords(example[11])).toBe('synced · base subtitles');
    expect(originWords(T(1, 'subtitles', { origin: 'synced', sync_method: 'follow', follows: 'Ukrainian DUB (StudioA)' }))).toBe('synced · follows StudioA');
    expect(originWords(T(1, 'subtitles', { origin: 'synced', sync_method: 'manual' }))).toBe('synced · by hand');
    expect(originWords(T(1, 'subtitles', { source: 'HBO.mks' }))).toBe('HBO.mks · kept');
    expect(flagWords(example[11])).toBe('Default · Forced');
    expect(delayWords(20)).toBe('+20 ms');
    expect(delayWords(-5)).toBe('−5 ms');
    expect(delayWords(0)).toBe('');
  });

  it('counts the rule check in the head and lists a ✓ line per clean area, then the general findings', () => {
    expect(ruleHead({ errors: 0, notes: 1 })).toEqual({ text: 'Rule check: 0 errors · 1 note', cls: 'warn' });
    expect(ruleHead({ errors: 2, notes: 0 }).cls).toBe('err');
    const note = { severity: 'warn' as const, rule: 'fonts', text: 'A font the subtitles use is a Windows core font, not attached' };
    const l = ruleLines({ tracks: example, findings: [note], chapter_list: [{ name: 'Prologue' }, { name: 'Part A' }], chapters_from_words: 'from the base' });
    expect(l.map((x) => x.glyph + ' ' + x.text)).toEqual([
      '✓ Audio: the first is Ukrainian and Default; order and flags as utp asks',
      '✓ Subtitles: order and flags',
      '✓ Titles parse and match the streams',
      '✓ Statistics tags written after the mux',
      '✓ Chapters: 2, named, from the base (Prologue, Part A)',
      '✓ Subtitles: no links, payment details or QR codes left',
      '! A font the subtitles use is a Windows core font, not attached',
    ]);
    expect(l[4].go).toBe('extras');
    expect(l[6].go).toBe('extras');
  });
});

describe('the mux dialog', () => {
  const plain = {
    what: 'mux', file_name: 'Example.Show.S01E01.2024.BDRemux.1080p.AVC.mkv', tracks: example, counts: { errors: 0, notes: 1 }, overwrites: false,
    qc_failed: ['StudioA (Final sync)', 'StudioB (Loudness at joins)'], needs_reason: true, qc_override: null,
    chapters: 5, chapters_edited: true, chapters_from_words: 'from the base', fonts: 3,
    cover: [{ slot: 'landscape', from: 'frame', from_words: 'a video frame', name: 'cover_land.jpg', mime: 'image/jpeg', width: 640, height: 360, bytes: 1 }],
    tags: [{ state: 'app' }, { state: 'kept' }, { state: 'edited' }, { state: 'stripped' }], folder: 'Example Show',
  };

  it('has its rows from the request', () => {
    const d = muxDialog(plain);
    expect(d.rows.map((r) => [r.label, r.text])).toEqual([
      ['Tracks', '21: video · 8 Ukrainian dubs (rendered) · Japanese, English (kept) · 10 subtitles (6 synced, 4 kept)'],
      ['Re-encoded', 'nothing more — muxing copies; the renders carry 24.5 s re-encoded in all'],
      ['Chapters', '5 from the base, edited'],
      ['Attachments', '3 fonts the subtitles use · a landscape cover from a video frame'],
      ['Tags', 'database IDs · 1 base tag kept, 1 edited · statistics tags after the mux'],
      ['utp rules', 'no errors · 1 note'],
      ['Checks', '× 2 dubs have a failing check (StudioA final sync, StudioB loudness at joins)'],
    ]);
    expect(d.folder).toBe('Example Show');
  });

  it('needs a reason while a check fails, and sends it with the approval', () => {
    const d = muxDialog(plain);
    expect(d.needsReason).toBe(true);
    expect(canMux(d, '')).toBe(false);
    expect(canMux(d, '   ')).toBe(false);
    expect(canMux(d, 'checked by ear')).toBe(true);
    expect(muxApproveArgs(d, ' checked by ear ')).toEqual({ qc_override: 'checked by ear' });
    const ok = muxDialog({ ...plain, qc_failed: [] });
    expect(ok.needsReason).toBe(false);
    expect(canMux(ok, '')).toBe(true);
    expect(muxApproveArgs(ok, 'x')).toEqual({});
    expect(ok.rows[6].text).toBe('✓ every check passes');
    // A dub's name with its file in brackets keeps them.
    expect(muxDialog({ ...plain, qc_failed: ['Ukrainian audio (StudioA.mkv) (Joins, Final sync)'] }).failed).toBe('× 1 dub has a failing check (Ukrainian audio (StudioA.mkv) joins, final sync)');
    // Claude's reason comes with its request and fills the field.
    expect(muxDialog({ ...plain, qc_override: 'Claude listened' }).reason).toBe('Claude listened');
    // A kept finding needs no reason; its stored reason is listed.
    const kept = muxDialog({ ...plain, qc_failed: [], qc_kept: ['Studio E: Original bed level 22:20.5–22:37.9 — the ending song starts'] });
    expect(kept.needsReason).toBe(false);
    expect(kept.rows.find((r) => r.label === 'Kept on purpose')).toEqual({ label: 'Kept on purpose', text: 'Studio E: Original bed level 22:20.5–22:37.9 — the ending song starts', cls: 'warn' });
    expect(ok.rows.some((r) => r.label === 'Kept on purpose')).toBe(false);
  });
});

describe('after the mux', () => {
  const after = {
    file_name: 'Example.Show.S01E01.2024.BDRemux.1080p.AVC.mkv', errors: 0, notes: 0,
    tracks: [{ name: 'Ukrainian DUB (StudioA)', kind: 'audio', pass: true, median_ms: 1.2 }, { name: 'HBO Forced', kind: 'subtitles', pass: true, confidence: 0.98 }],
    mediainfo: {
      file_size: 1_524_000_000, duration_s: 1435.947, overall_kbps: 8500, chapters: true, rows: [
        { n: 1, kind: 'Video', format: 'AVC', default: true, forced: false, detail: '1920×1080', ok: true },
        { n: 2, kind: 'Audio', title: 'Українська | AAC | 2.0 | 303 kbps | DUB | StudioA', format: 'AAC', channels: '2.0', bitrate_kbps: 303, default: true, forced: false, ok: true },
        { n: 3, kind: 'Audio', title: 'Японська', format: 'AAC', channels: '2.0', bitrate_kbps: 192, default: false, forced: false, ok: true },
        { n: 4, kind: 'Text', title: 'Українська | Forced | HBO', format: 'ASS', default: true, forced: true, ok: true },
      ],
    },
  };
  const planned = [{ n: 1, name: null, origin: 'kept' as const }, { n: 2, name: 'Ukrainian DUB (StudioA)', origin: 'fitted' as const }, { n: 3, name: 'Japanese', origin: 'kept' as const }, { n: 4, name: 'HBO Forced', origin: 'synced' as const }];

  it('reads every track back with its post-mux check', () => {
    const rows = readBackRows(after as any, planned);
    expect(rows.map((r) => [r.n, r.title, r.format, r.ch, r.kbps, r.flags, r.check])).toEqual([
      [1, 'Video · 1920×1080', 'AVC', '', '', 'Default', '✓ kept as planned'],
      [2, 'Українська | AAC | 2.0 | 303 kbps | DUB | StudioA', 'AAC', '2.0', '303', 'Default', '✓ in sync (+1.2 ms)'],
      [3, 'Японська', 'AAC', '2.0', '192', '', '✓ kept as planned'],
      [4, 'Українська | Forced | HBO', 'ASS', '', '', 'Default · Forced', '✓ confidence 0.98'],
    ]);
    expect(readBackNote(rows)).toBe('Mux finished · checks of the written file: 4 of 4 read back');
    const bad = readBackRows({ ...after, tracks: [{ name: 'Ukrainian DUB (StudioA)', kind: 'audio', pass: false, median_ms: 152 }] } as any, planned);
    expect(bad[1]).toMatchObject({ check: '× out of sync (152 ms)', ok: false });
    expect(writtenWords(after as any)).toEqual({ name: 'Example.Show.S01E01.2024.BDRemux.1080p.AVC.mkv', facts: '1.42 GiB · 0:23:55.947' });
  });
});
