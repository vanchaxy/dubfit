import { describe, expect, it } from 'vitest';
import type { QcLine, RenderFit, SubRender } from './model';
import { bedCalls, bedKeepCall, bedRow, cellOf, changedFits, checkColumns, encoderHead, headButtons, momentAt, muxWaits, planCaption, provenanceAll, reencodedWords, renderDialog, renderWhy, stateWords, stretchRow, syncParts, subSyncLine, subCuesLine, subAdsLine, subTitleLine, subFontsLine, checkCue } from './renderwords';

const line = (check: string, name: string, status: QcLine['status'], text = name): QcLine =>
  ({ check, name, status, text, at_secs: [], actions: [], detail: '' });

const plan = (r: number, n = 0) => ({ whole_track: false, reencoded_secs: r, percent: r / 14.4, pieces: Array.from({ length: n }, (_, i) => ({ start_secs: i, end_secs: i + 1, secs: 1, why: 'mute' })) });
const qaac = { name: 'qaac', words: 'qaac', stand_in: false };

describe('Render + QC table', () => {
  const a: RenderFit = {
    track: '4:1', name: 'Studio D', rendered: { file: 'a' }, encoder: qaac,
    qc: { overall: 'warn', lines: [line('integrity', 'Integrity', 'pass'), line('splice transients', 'Joins', 'pass'), line('transients', 'Joins', 'warn', 'Click at 0:00.0')] },
    plan: plan(9.9, 2),
  };
  const b: RenderFit = {
    track: '7:1', name: 'Studio E', rendered: { file: 'b' }, encoder: qaac,
    qc: { overall: 'fail', lines: [line('peak', 'Peak', 'fail', 'over −1 dBTP'), line('integrity', 'Integrity', 'pass'), line('pitch', 'Pitch', 'info', 'Pitch matches')] },
    plan: plan(0),
  };
  const c: RenderFit = { track: '3:1', name: 'StudioB', state: 'rendering', job: { id: 9, kind: 'render', progress: 0.72, stage: 'Dolby encode' } };

  it('has the eight check columns, then any other check, and the worst status per cell', () => {
    expect(checkColumns([a, b, c]).map((x) => x.name)).toEqual(['Integrity', 'Audio settings', 'Duration', 'Re-encoded', 'Joins', 'Loudness at joins', 'Peak', 'Final sync', 'Pitch']);
    expect(cellOf(a, 'Joins')).toMatchObject({ state: 'warn', glyph: '!' });
    expect(cellOf(a, 'Joins').lines).toHaveLength(2);
    expect(cellOf(b, 'Peak')).toMatchObject({ state: 'fail', glyph: '×', tip: 'Peak: over −1 dBTP' });
    expect(cellOf(b, 'Pitch')).toMatchObject({ state: 'info', glyph: 'i' });
    expect(cellOf(c, 'Peak')).toMatchObject({ state: 'none', glyph: '·', tip: 'not checked yet' });
    expect(cellOf(b, 'Joins').tip).toBe('not checked for this dub');
  });

  it('words the render state, "changed since", the re-encoded column and the mux wait', () => {
    expect(stateWords(c)).toEqual({ text: 'rendering 72 % · Dolby encode', pct: 72, busy: true, changed: false });
    expect(stateWords(a).text).toBe('rendered · checked');
    const ch = { ...a, changed_since: { words: 'start silenced', at: 100 } };
    expect(stateWords(ch)).toMatchObject({ text: 'rendered · changed since', changed: true });
    expect(reencodedWords(a)).toBe('9.9 s');
    expect(reencodedWords(b)).toBe('nothing');
    expect(muxWaits([a, b, c])).toBe('1 dub to render · 1 failed check (Studio E, peak)');
    expect(muxWaits([ch])).toBe('1 dub changed since the render');
    expect(muxWaits([a])).toBe('');
    expect(planCaption({ ...a, kind: 'same_fps', format: 'AAC 2.0 256 kbps' })).toBe('AAC 2.0 256 kbps, kept · same speed');
  });

  it('counts the changed dubs for the head and words the encoder', () => {
    const ch = { ...a, changed_since: { words: 'start silenced' } };
    const fresh: RenderFit = { track: '9:1', name: 'New', encoder: qaac, plan: plan(0) };
    const blocked: RenderFit = { ...fresh, track: '9:2', blocked: [{ text: 'x', kind: 'needs' }] };
    expect(changedFits([ch, b, fresh, blocked, c]).map((f) => f.name)).toEqual(['Studio D', 'New']);
    expect(headButtons([ch, b, fresh, blocked, c])).toEqual({ changed: 2, all: 3, anyRendered: true });
    expect(renderWhy(ch)).toBe('start silenced');
    expect(renderWhy(fresh)).toBe('not rendered yet');
    expect(renderWhy(b)).toBe('rendered before');
    expect(encoderHead([a, { ...b, encoder: { name: 'deew', words: 'Dolby encoder (DEE)', stand_in: false } }]).text).toBe('the real ones (qaac for AAC, Dolby for AC-3)');
    expect(encoderHead([{ ...a, encoder: { name: 'fake', words: 'Test encoder — not for release', stand_in: true } }])).toMatchObject({ text: 'Test stand-in — not for release', standIn: true });
    expect(encoderHead([{ ...a, encoder: { name: 'missing_dee', words: '', stand_in: false } }])).toMatchObject({ text: 'Dolby encoder (DEE) not set up', missing: true });
  });

  it('builds "Render 5 changed dubs?" with each dub\'s reason, cost and the total (10.1 s)', () => {
    const d = (name: string, why: string, r: number): RenderFit => ({ track: name, name, rendered: { file: name }, encoder: qaac, changed_since: { words: why }, plan: plan(r) });
    const fits = [d('ПрикладПродакшн', 'start silenced', 0), d('StudioA', 'start silenced', 0.06), d('Studio D', 'start, bed level', 9.9), d('StudioF', 'start silenced', 0.06), d('Студія Приклад', 'start silenced', 0.07)];
    const r = renderDialog(fits);
    expect(r.title).toBe('Render 5 changed dubs?');
    expect(r.rows.map((x) => [x.name, x.why, x.cost])).toEqual([
      ['ПрикладПродакшн', 'start silenced', '0 s'], ['StudioA', 'start silenced', '0.06 s'], ['Studio D', 'start, bed level', '9.9 s'], ['StudioF', 'start silenced', '0.06 s'], ['Студія Приклад', 'start silenced', '0.07 s'],
    ]);
    expect(r.rows[0].costly).toBe(false);
    expect(r.total).toBeCloseTo(10.09, 5);
    expect(r.totalWords).toBe('10.1 s re-encoded (qaac)');
    expect(r.button).toBe('Render 5');
    const less = renderDialog(fits, ['Studio D']);
    expect(less.button).toBe('Render 4');
    expect(less.totalWords).toBe('0.19 s re-encoded (qaac)');
    expect(renderDialog([{ ...fits[0], changed_since: null, rendered: undefined }]).title).toBe('Render 1 dub?');
  });

  it('links a check line to its Check moment, and joins the processing log', () => {
    const m = (n: number, track: string, start: number, end: number) => ({ n, key: `${track}|${n}`, start, end, members: [{ it: { track } }] });
    const list = [m(1, '4:1', 0, 0.1), m(8, '4:1', 1338.7, 1345.3), m(9, '7:1', 1338.7, 1345.3), m(11, '4:1', 1400, 1400)];
    expect(momentAt(list, '4:1', 0)?.n).toBe(1);
    expect(momentAt(list, '4:1', 1338.7)?.n).toBe(8);
    expect(momentAt(list, '7:1', 1340)?.n).toBe(9);
    expect(momentAt(list, '4:1', 1401.5)?.n).toBe(11);
    expect(momentAt(list, '4:1', 600)).toBeNull();
    const p = provenanceAll([{ ...a, provenance: { line: 'Studio D(усунено рекламу)', stand_in: false } }, b, { ...c, provenance: { line: 'StudioB(…)', stand_in: true } }]);
    expect(p.lines.map((l) => l.name)).toEqual(['Studio D', 'StudioB']);
    expect(p.all).toBe('Studio D(усунено рекламу)\nStudioB(…)');
  });
});

describe('final sync in words', () => {
  const line: QcLine = {
    check: 'final sync', name: 'Final sync', status: 'fail', text: 'Out of sync by up to 34 ms at 22:20.0', limit: '20 ms', at_secs: [1340], actions: ['show'], detail: '',
    parts: ['~10 ms everywhere: rounding to whole AAC frames (expected)'],
    stretches: [{ words: '22:19.0–end: 21 ms earlier than the rest of its section (one AAC frame)', start_secs: 1339, end_secs: 1420, kind: 'jump', total_ms: 31, over: true, review: 7, accepted: null, actions: ['show', 'rematch', 'accept'] }],
  };
  it('the parts and each stretch with its three actions', () => {
    expect(syncParts(line)).toBe('~10 ms everywhere: rounding to whole AAC frames (expected)');
    const r = stretchRow(line.stretches![0]);
    expect(r.text).toBe('22:19.0–end: 21 ms earlier than the rest of its section (one AAC frame) — 31 ms from the base');
    expect(r.cls).toBe('err');
    expect(r.buttons.map((b) => [b.label, b.enabled])).toEqual([['Show in Check', true], ['Find again here', true], ['Accept…', true]]);
  });
  it('an accepted stretch says why; without a moment Accept waits for a prediction', () => {
    const a = stretchRow({ ...line.stretches![0], accepted: 'late on the disc too' });
    expect(a.text).toContain('accepted: late on the disc too');
    expect(a.buttons.map((b) => b.label)).toEqual(['Show in Check', 'Find again here']);
    const n = stretchRow({ ...line.stretches![0], review: null, over: false });
    expect(n.cls).toBe('warn');
    expect(n.buttons[2].enabled).toBe(false);
    expect(syncParts({ ...line, parts: [] })).toBeNull();
  });
});

describe('bed level rows', () => {
  it('match the level and lengthen the fades by time in that dub', () => {
    const c = bedCalls('7:1', { start_secs: 1340.5, end_secs: 1357.9, dub_db: -3.44 });
    expect(c.match).toEqual({ tool: 'edit_range', args: { track: '7:1', start: 1340.5, end: 1357.9, action: 'gain', gain_db: -3.4 } });
    expect(c.fades.args).toMatchObject({ track: '7:1', action: 'fades', xfade_ms: 150, xfade_out_ms: 150 });
  });
  it('a kept bed says its reason; a moved piece is open again with the stale words', () => {
    const b = { start_secs: 1340.5, end_secs: 1357.9, bed_db: 2.9, dub_db: -3.4, delta_db: 6.3, over: true, words: '22:20.5–22:37.9: the bed is 6.3 dB louder than the dub', match_words: 'Match level (−6.3 dB)', actions: [] };
    expect(bedRow({ ...b, kept: 'the ending song starts' })).toMatchObject({ state: 'kept', text: '22:20.5–22:37.9: kept as a natural change — the ending song starts' });
    const st = bedRow({ ...b, kept_stale: 'the ending song starts', stale_words: 'kept before as a natural change (the ending song starts), but the piece has moved since — decide again' });
    expect(st.state).toBe('open');
    expect(st.stale).toContain('moved since — decide again');
    expect(bedRow({ ...b, over: false }).state).toBe('hidden');
    expect(bedRow(b)).toMatchObject({ state: 'open', stale: '' });
    expect(bedKeepCall('7:1', b, 'A natural change')).toEqual({ tool: 'qc_keep', args: { track: '7:1', check: 'bed_level', start: 1340.5, end: 1357.9, reason: 'A natural change' } });
    expect(bedKeepCall('7:1', b, null).args).toMatchObject({ remove: true });
  });
});

describe('Render’s Subtitles section', () => {
  const row = (x: Partial<SubRender> = {}): SubRender => ({
    track: '10:3', name: 'Signs', format: 'ASS', image: false, kept: false, sync: 'follows Ukrainian DUB (StudioC)', offsets_secs: [-1],
    cues: 412, retimed: 410, dropped: 2, ads_scanned: true, write: 'rewritten', write_words: 'Rewritten by the app: 1 cue deleted',
    title: 'Ukrainian | Forced | StudioC', lang: 'ukr', default: true, forced: true, ...x,
  });
  it('says the sync with its offset, sections or offsets', () => {
    expect(subSyncLine(row())).toBe('Follows Ukrainian DUB (StudioC) · −1.000 s');
    expect(subSyncLine(row({ kept: true }))).toBe('Kept as is from the base');
    expect(subSyncLine(row({ sections: [{ start: 0, end: 60, cues: 3, offset_ms: -4006, level: 'high' }, { start: 60, end: 900, cues: 40, offset_ms: -3714, level: 'high' }] }))).toBe('Follows Ukrainian DUB (StudioC) · 2 sections: −4.006 s, −3.714 s');
    expect(subSyncLine(row({ offsets_secs: [] }))).toBe('Follows Ukrainian DUB (StudioC) · in sync as it is');
  });
  it('counts the cues and names the ads', () => {
    expect(subCuesLine(row({ hand_edits: ['Shift all +0.5 s'], edited: [{ cue: 3, text: 'a', was: 'b' }], deleted: [{ cue: 4, text: 'c' }] }))).toBe('412 cues · 410 retimed · 2 dropped (inside removed audio) · 1 hand timing edit · 1 edited · 1 deleted');
    expect(subAdsLine(row({ ads: [{ kind: 'qr', state: 'removed', cues: [1], text: '' }, { kind: 'link', state: 'removed', cues: [5], text: 't.me/x' }, { kind: 'link', state: 'removed', cues: [6], text: 'x' }, { kind: 'credit block', state: 'kept', cues: [9], text: '' }] }))).toEqual({ text: 'QR code removed, 2 links removed, credit block kept', cls: 'ok' });
    expect(subAdsLine(row({ ads: [{ kind: 'payment', state: 'open', cues: [1], text: '' }] })).cls).toBe('warn');
    expect(subAdsLine(row({ ads_scanned: false })).text).toBe('Not scanned for ads');
    expect(subAdsLine(row({ ads: [] })).text).toBe('No ads found');
  });
  it('says the final title, the flags and the fonts', () => {
    expect(subTitleLine(row())).toBe('Ukrainian | Forced | StudioC · ukr · Default · Forced');
    expect(subFontsLine(row({ fonts: [{ name: 'Arial', status: 'system', cues: 3 }, { name: 'Roboto', status: 'missing', cues: 1 }] }))).toBe('Arial (system), Roboto (missing)');
    expect(checkCue({ cues: [7, 9] })).toBe(7);
    expect(checkCue({})).toBeNull();
  });
});
