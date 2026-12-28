// Cover, chapters, tags and attachments on Mux:
// the words and the small calculations the Extras tab and the timeline's
// ruler use. The data comes from `output_preview` / `mux_extras`.

import type { ChapterSource, FontLine, JunkLine } from './model';

/** `H:MM:SS.mmm`. */
export function fmtTime(secs: number): string {
  const ms = Math.round(Math.max(0, secs) * 1000);
  const h = Math.floor(ms / 3_600_000);
  const m = Math.floor(ms / 60_000) % 60;
  const s = Math.floor(ms / 1000) % 60;
  const f = ms % 1000;
  return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(f).padStart(3, '0')}`;
}

/** `[[H:]M:]S[.fff]` → seconds, or null. */
export function parseTime(t: string): number | null {
  const p = t.trim().split(':');
  if (!t.trim() || p.length > 3) return null;
  let secs = 0;
  for (const x of p) {
    if (!/^\d+(\.\d+)?$/.test(x.trim())) return null;
    secs = secs * 60 + Number(x);
  }
  return secs;
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "used by 7 Forced cues, 2 Full cues" (the dialogue lines per track), else the track names. */
export function fontUse(f: FontLine): string {
  if (f.uses?.length) return f.uses.map((u) => `${u.cues} ${u.track} ${u.cues === 1 ? 'cue' : 'cues'}`).join(', ');
  return f.tracks.join(', ');
}

/** One row of Attachments: glyph, its class, the
 * font, where it comes from and which tracks use it. */
export function fontRow(f: FontLine): { glyph: string; cls: string; name: string; where: string; used: string } {
  const used = fontUse(f) || '—';
  switch (f.status) {
    case 'attached': return { glyph: '✓', cls: 'ok', name: f.name, where: `attached${f.from ? ` · from ${f.from}` : ''}`, used };
    case 'system': return { glyph: 'i', cls: 'acc', name: f.name, where: 'Windows core font · not attached', used };
    case 'unused': return { glyph: 'i', cls: 'acc', name: f.from ?? f.name, where: 'attached · not used by the subtitles', used: '—' };
    default: return { glyph: '!', cls: 'warn', name: f.name, where: 'missing everywhere', used };
  }
}

/** What "Strip junk" does, in words, and the lines it lists. */
export function junkWords(junk: JunkLine[]): { title: string; lines: string[]; count: number } {
  const tags = junk.filter((j) => j.kind === 'tag');
  const att = junk.filter((j) => j.kind === 'attachment' && !j.already);
  const already = junk.filter((j) => j.kind === 'attachment' && j.already);
  const count = tags.length + att.length;
  const what = [tags.length ? plural(tags.length, 'tag') : '', att.length ? plural(att.length, 'attachment') : ''].filter(Boolean).join(' and ');
  const lines = [
    ...tags.map((j) => `Tag ${j.name} (${j.target_words}): “${j.value}” — ${j.reason}`),
    ...att.map((j) => `Attachment ${j.name} — ${j.reason}`),
    ...already.map((j) => `Attachment ${j.name} — ${j.reason}; already left out`),
  ];
  return { title: count ? `Strips ${what}` : 'Nothing to strip', lines, count };
}

/** Chapter marks inside [start, end] for the ruler, labelled "1 Prologue" (the Ukrainian name when given). */
export function chapterMarks(chapters: { start: number; name: string; name_uk?: string | null }[], start: number, end: number): { n: number; t: number; label: string; title: string }[] {
  return chapters
    .map((c, i) => ({ c, n: i + 1 }))
    .filter(({ c }) => c.start >= start && c.start <= end)
    .map(({ c, n }) => {
      const name = c.name_uk?.trim() || c.name.trim();
      return { n, t: c.start, label: name ? `${n} ${name}` : `${n}`, title: `Chapter ${n} · ${fmtTime(c.start)}${c.name ? ` · ${c.name}` : ''}${c.name_uk ? ` / ${c.name_uk}` : ''}` };
    });
}

/** The chapter the time is in (the last that starts at or before it), 1-based, or null. */
export function chapterAt(chapters: { start: number }[], t: number): number | null {
  let n: number | null = null;
  chapters.forEach((c, i) => { if (c.start <= t + 1e-6) n = i + 1; });
  return n;
}

/** The time a dragged chapter mark lands on: its start moved by the drag (px × seconds per px), not before 0 or past the end. */
export function draggedTime(start: number, dx: number, spp: number, end?: number | null): number {
  const t = Math.max(0, start + dx * spp);
  return end && end > 0 ? Math.min(t, end) : t;
}

/** The toast after a drag: what changed and the snap note ("snapped to an I-frame (was 0:02:58.900)"). */
export function chapterMoveWords(done: string, note?: string | null): string {
  return note ? `${done} — ${note}` : done;
}

/** "Another source…" on Mux → Chapters: the files other than
 * the base that have chapters, as picker options ("Show.WEB.mkv · 12
 * chapters"), and the one chosen. */
export function otherChapterSources(list: ChapterSource[] = []): { options: { from: string; label: string }[]; chosen: string | null } {
  const other = list.filter((s) => !s.base);
  return {
    options: other.map((s) => ({ from: s.from, label: `${s.file_name} · ${plural(s.chapters, 'chapter')}` })),
    chosen: other.find((s) => s.chosen)?.from ?? null,
  };
}
