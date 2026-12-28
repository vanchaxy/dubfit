import { describe, expect, it } from 'vitest';
import { otherChapterSources, chapterAt, chapterMarks, chapterMoveWords, draggedTime, fmtTime, fontRow, fontUse, junkWords, parseTime } from './muxextras';
import type { JunkLine } from './model';

describe('chapter times', () => {
  it('formats and parses', () => {
    expect(fmtTime(0)).toBe('0:00:00.000');
    expect(fmtTime(179.012)).toBe('0:02:59.012');
    expect(fmtTime(3723.5)).toBe('1:02:03.500');
    expect(parseTime('0:02:59.012')).toBeCloseTo(179.012, 6);
    expect(parseTime('2:59')).toBe(179);
    expect(parseTime('90.5')).toBe(90.5);
    for (const bad of ['', 'abc', '1:2:3:4', '-1', '1:x']) expect(parseTime(bad)).toBeNull();
  });
});

describe('attachments rows', () => {
  it('says attached with where from, missing, Windows core and unused, with the tracks that use it', () => {
    expect(fontRow({ name: 'PT Sans', status: 'attached', from: 'StudioC.mkv', tracks: [] })).toEqual({ glyph: '✓', cls: 'ok', name: 'PT Sans', where: 'attached · from StudioC.mkv', used: '—' });
    expect(fontRow({ name: 'Comic Neue UA', status: 'missing', tracks: ['Forced · HBO'] })).toMatchObject({ glyph: '!', where: 'missing everywhere', used: 'Forced · HBO' });
    expect(fontRow({ name: 'Arial', status: 'system', tracks: ['Full · HBO'] })).toMatchObject({ glyph: 'i', where: 'Windows core font · not attached' });
    expect(fontRow({ name: 'X', status: 'unused', from: 'X.ttf', tracks: [] })).toMatchObject({ name: 'X.ttf', where: 'attached · not used by the subtitles' });
  });
  it('counts the cues per track that use a font', () => {
    const f = { name: 'Comic Neue UA', status: 'attached' as const, from: 'the base', tracks: ['Forced', 'Full'], uses: [{ track: 'Forced', cues: 7 }, { track: 'Full', cues: 1 }] };
    expect(fontUse(f)).toBe('7 Forced cues, 1 Full cue');
    expect(fontRow(f).used).toBe('7 Forced cues, 1 Full cue');
  });
});

describe('chapter marks on the ruler', () => {
  it('drags a mark by pixels, clamped to the film', () => {
    expect(draggedTime(10, 50, 0.1)).toBeCloseTo(15);
    expect(draggedTime(2, -100, 0.1)).toBe(0);
    expect(draggedTime(100, 300, 0.1, 120)).toBe(120);
  });
  it('finds the chapter at the playhead for F2', () => {
    const ch = [{ start: 0 }, { start: 60 }, { start: 120 }];
    expect(chapterAt(ch, 59.9)).toBe(1);
    expect(chapterAt(ch, 60)).toBe(2);
    expect(chapterAt([{ start: 5 }], 1)).toBeNull();
  });
  it('says where a dragged chapter snapped', () => {
    expect(chapterMoveWords("Change chapter 2's time", 'snapped to an I-frame (was 0:01:00.400)')).toBe("Change chapter 2's time — snapped to an I-frame (was 0:01:00.400)");
    expect(chapterMoveWords('Moved', null)).toBe('Moved');
  });
});

describe('the junk preview', () => {
  it('lists what goes and what is already left out', () => {
    const j: JunkLine[] = [
      { kind: 'tag', target: 'global', target_words: 'Global', name: 'COMMENT', value: 'Ripped by X', reason: "promo words ('ripped by')", already: false },
      { kind: 'attachment', target: 'global', target_words: 'Attachment', name: 'info.txt', value: 'text/plain', reason: 'not a font or a cover', id: 3, already: true },
    ];
    const w = junkWords(j);
    expect(w.title).toBe('Strips 1 tag');
    expect(w.count).toBe(1);
    expect(w.lines).toEqual([
      "Tag COMMENT (Global): “Ripped by X” — promo words ('ripped by')",
      'Attachment info.txt — not a font or a cover; already left out',
    ]);
    expect(junkWords([]).title).toBe('Nothing to strip');
  });
});

describe('ruler marks', () => {
  it('keeps the marks in view with the Ukrainian name first', () => {
    const ch = [{ start: 0, name: 'Prologue', name_uk: 'Пролог' }, { start: 89.464, name: 'Opening' }, { start: 600, name: '' }];
    const m = chapterMarks(ch, 10, 700);
    expect(m.map((x) => x.label)).toEqual(['2 Opening', '3']);
    expect(chapterMarks(ch, 0, 5)[0]).toMatchObject({ n: 1, label: '1 Пролог', title: 'Chapter 1 · 0:00:00.000 · Prologue / Пролог' });
  });
});

describe('chapters from another source', () => {
  it('lists the other files with chapters and the chosen one', () => {
    const list = [
      { id: 1, from: 'base', file_name: 'Base.mkv', chapters: 5, base: true, chosen: false },
      { id: 3, from: '3', file_name: 'Show.WEB.mkv', chapters: 12, base: false, chosen: true },
      { id: 4, from: '4', file_name: 'Other.mka', chapters: 1, base: false, chosen: false },
    ];
    const o = otherChapterSources(list);
    expect(o.options).toEqual([{ from: '3', label: 'Show.WEB.mkv · 12 chapters' }, { from: '4', label: 'Other.mka · 1 chapter' }]);
    expect(o.chosen).toBe('3');
    expect(otherChapterSources(list.slice(0, 1)).options).toEqual([]);
    expect(otherChapterSources(undefined).chosen).toBeNull();
  });
});
