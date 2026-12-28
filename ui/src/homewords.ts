// Home's words: the recent rows from `app_recent`
// (kind, name, folder, state, when) and the result of "Check an existing
// MKV against the rules…" from a `release_check` reply (per file, per
// track and general, with the season checks), and that result as text.
// Pure, tested in homewords.test.ts.

import { routeOf, STEPS } from './shellwords';

// ------------------------------------------------------------ recent

/** `app_recent` → `Api::recent_glance`: one remembered project or season. */
export interface Glance {
  path: string; kind: 'season' | 'episode' | 'film' | 'missing' | 'unreadable' | string; name: string; folder: string;
  modified?: number | null; step?: number | null; step_id?: string | null; open: number; muxed: boolean;
  episode?: string | null; episodes: number; error?: string | null;
  /** An older project format: read, not migrated, until it is opened. */
  old_format?: boolean;
}

export interface RecentRow { path: string; kind: string; name: string; folder: string; state: string; cls: 'ok' | 'warn' | 'acc' | 'df-muted' | 'err'; when: string; season: boolean; missing: boolean }

/** The six steps' name of a workflow step (its `current`, 1–7). */
export function stepName(current: number): string {
  const r = routeOf(current);
  return STEPS.find((s) => s.route === r)?.name ?? '';
}

/** "4 Check" for a workflow step (1–7). */
export function stepLabel(current: number): string {
  const r = routeOf(current);
  const s = STEPS.find((x) => x.route === r);
  return s ? `${s.n} ${s.name}` : '';
}

const open = (n: number) => (n ? ` · ${n} open` : '');

/** The state of a project or season in words, with its colour. */
export function glanceState(g: Glance): { text: string; cls: RecentRow['cls'] } {
  if (g.kind === 'missing') return { text: 'not found', cls: 'err' };
  if (g.kind === 'unreadable') return { text: "can't be read", cls: 'err' };
  if (g.old_format) return { text: `${g.kind === 'season' && g.episode ? `${g.episode}: ` : ''}older format — opens and updates when you open it`, cls: 'df-muted' };
  if (g.kind === 'season') {
    if (!g.episodes) return { text: 'no episodes matched', cls: 'df-muted' };
    if (g.muxed) return { text: '✓ muxed', cls: 'ok' };
    if (!g.step) return { text: `${g.episode ?? 'next episode'} not started`, cls: 'df-muted' };
    return { text: `${g.episode} in ${stepName(g.step)}${open(g.open)}`, cls: g.open ? 'warn' : 'acc' };
  }
  if (g.muxed) return { text: '✓ muxed', cls: 'ok' };
  if (!g.step) return { text: '—', cls: 'df-muted' };
  return { text: `${stepName(g.step)}${open(g.open)}`, cls: g.open ? 'warn' : 'acc' };
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** "today", "yesterday", "28 Nov", "3 Mar 2025" (local time). */
export function whenWords(ts: number | null | undefined, now: Date = new Date()): string {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86_400_000);
  if (diff === 0) return 'today';
  if (diff === 1) return 'yesterday';
  return `${d.getDate()} ${MONTHS[d.getMonth()]}${d.getFullYear() === now.getFullYear() ? '' : ` ${d.getFullYear()}`}`;
}

const KIND: Record<string, string> = { season: 'SEASON', episode: 'EPISODE', film: 'FILM' };

/** The recent rows, newest change first (a missing file last). */
export function recentRows(gs: Glance[], now: Date = new Date()): RecentRow[] {
  return [...gs]
    .sort((a, b) => (b.modified ?? 0) - (a.modified ?? 0))
    .map((g) => {
      const st = glanceState(g);
      return {
        path: g.path, kind: KIND[g.kind] ?? '', name: g.name, folder: g.folder, state: st.text, cls: st.cls,
        when: whenWords(g.modified, now), season: g.kind === 'season', missing: g.kind === 'missing',
      };
    });
}

// ------------------------------------------------------------ the MKV check

export interface CheckFinding { severity: 'error' | 'warn' | 'info' | string; rule: string; track?: number | null; message: string; plain: string }
export interface CheckTrack { id: number; kind: string; codec: string; lang: string; name?: string | null; default: boolean; forced: boolean; commentary: boolean; findings: CheckFinding[] }
export interface CheckFile {
  file: string; path: string; file_name: string; release_name?: string | null; name_error?: string | null; passes: boolean; errors: number; warnings: number;
  findings: CheckFinding[]; tracks: CheckTrack[]; general: CheckFinding[]; mediainfo?: any | null; mediainfo_note?: string | null;
}
export interface ReleaseCheckReply { files: CheckFile[]; season: CheckFinding[]; passes: boolean }

/** One row of the result: Mux's rule-check row (glyph, the plain sentence, the rule). */
export interface CheckLine { glyph: string; cls: 'ok' | 'warn' | 'err' | 'acc'; text: string; rule: string; detail: string }

export function checkLine(f: CheckFinding): CheckLine {
  const cls = f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'acc';
  return { glyph: cls === 'err' ? '×' : cls === 'warn' ? '!' : 'i', cls, text: f.plain, rule: f.rule, detail: f.message };
}

const KIND_WORD: Record<string, string> = { video: 'Video', audio: 'Audio', subtitles: 'Subtitles', buttons: 'Buttons' };

/** "#2 Audio · ukr · E-AC-3 · “Українська …” · Default". */
export function trackHead(t: CheckTrack): string {
  const flags = [t.default && 'Default', t.forced && 'Forced', t.commentary && 'Commentary'].filter(Boolean).join(', ');
  return [`#${t.id} ${KIND_WORD[t.kind] ?? t.kind}`, t.kind === 'video' ? null : t.lang, t.codec, t.name ? `“${t.name}”` : null, flags || null].filter(Boolean).join(' · ');
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "PASS", "2 errors · 1 note". */
export function fileHead(f: CheckFile): { text: string; cls: 'ok' | 'warn' | 'err' } {
  const notes = f.findings.length - f.errors;
  if (f.passes) return { text: notes ? `PASS · ${plural(notes, 'note')}` : 'PASS', cls: notes ? 'warn' : 'ok' };
  return { text: `${plural(f.errors, 'error')} · ${plural(notes, 'note')}`, cls: 'err' };
}

export interface CheckView {
  name: string; path: string; head: { text: string; cls: 'ok' | 'warn' | 'err' }; release: string;
  general: CheckLine[]; tracks: { head: string; lines: CheckLine[] }[]; mediainfo: any | null; mediainfoNote: string | null;
}

/** The result view of one file. */
export function checkView(f: CheckFile): CheckView {
  return {
    name: f.file_name, path: f.path, head: fileHead(f),
    release: f.release_name ? `Release name read from the file name: ${f.release_name}` : `The file name isn't a release name${f.name_error ? ` (${f.name_error})` : ''}`,
    general: f.general.map(checkLine),
    tracks: f.tracks.map((t) => ({ head: trackHead(t), lines: t.findings.map(checkLine) })),
    mediainfo: f.mediainfo ?? null, mediainfoNote: f.mediainfo_note ?? null,
  };
}

/** The whole reply's line under the title. */
export function checkSummary(r: ReleaseCheckReply): { text: string; cls: 'ok' | 'err' } {
  const bad = r.files.filter((f) => !f.passes).length;
  const season = r.season.filter((f) => f.severity === 'error').length;
  if (r.passes) return { text: r.files.length === 1 ? 'The file follows the utp rules' : `All ${r.files.length} files follow the utp rules`, cls: 'ok' };
  const parts = [bad ? `${plural(bad, 'file')} of ${r.files.length} with errors` : null, season ? `${plural(season, 'season error')}` : null].filter(Boolean);
  return { text: parts.join(' · '), cls: 'err' };
}

/** The report as plain text (Save as text…). */
export function checkText(r: ReleaseCheckReply, when: Date = new Date()): string {
  const out: string[] = [`utp rule check — ${when.toISOString().slice(0, 10)}`, checkSummary(r).text, ''];
  const line = (l: CheckLine) => `  ${l.glyph} ${l.text} [${l.rule}]`;
  for (const f of r.files) {
    const v = checkView(f);
    out.push(`${v.name}: ${v.head.text}`, `  ${f.path}`, `  ${v.release}`);
    if (v.general.length) out.push(' General', ...v.general.map(line));
    for (const t of v.tracks) {
      out.push(` ${t.head}`);
      out.push(...(t.lines.length ? t.lines.map(line) : ['  ✓ no findings']));
    }
    if (f.mediainfo?.text) out.push('', ' MediaInfo', ...String(f.mediainfo.text).split(/\r?\n/).map((x) => `  ${x}`));
    out.push('');
  }
  if (r.season.length) out.push('Across the files (season)', ...r.season.map((f) => line(checkLine(f))), '');
  return out.join('\n');
}
