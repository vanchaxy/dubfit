// Steps 1 and 2 in words: the file list of Base and
// sources, the base choice, and Track roles' Synced to, inspector fields
// and main button. Pure, tested in intake.test.ts.

import type { Group, PoolSource, Row, TrackRoles } from './model';
import { shortName } from './syncwords';

// ------------------------------------------------------------ 1 Base and sources

/** One finding of `diagnose_source`: `message` is the plain
 * sentence, `detail` the measurement behind it (shown under Details). */
export interface DiagFinding { kind: string; severity: string; stream?: number | null; message: string; detail?: string; at_secs?: number[]; value?: number | null }
/** A `diagnose_source` note: the finding judged for this file, in words. */
export interface DiagNote { kind: string; severity: string; stream?: number | null; text: string; detail?: string; at_secs?: number[]; value?: number | null }

/** The findings to show from `diagnose_source`'s reply: its `notes` in
 * words (hidden findings are not among them); the raw `findings` only
 * from a core without notes. */
export function diagFindings(x: { findings?: DiagFinding[]; notes?: DiagNote[] }): DiagFinding[] {
  if (!x.notes) return x.findings ?? [];
  return x.notes.map((n) => ({ kind: n.kind, severity: n.severity, stream: n.stream, message: n.text, detail: n.detail, at_secs: n.at_secs, value: n.value }));
}
/** A file's import check: not run yet, running, or its findings. */
export type Diag = { state: 'checking' } | { state: 'done'; findings: DiagFinding[] } | { state: 'failed'; error: string };

export interface FileRow {
  id: number;
  name: string;
  /** "the base", "release", "audio", "subtitles only". */
  kind: string;
  /** "video AVC · 2 audio · 4 subtitles". */
  streams: string;
  /** The import check in words, its glyph and class. */
  diag: { text: string; glyph: string; cls: string; more: string[] };
  base: boolean;
  /** Has video: may be the base. */
  canBase: boolean;
  missing: boolean;
  path: string;
}

export const BASE_RADIO_TITLE = "The base: its video is the output's";
export const ACCEPTED_KINDS = 'mkv, mp4, m4a, mka, mks · ac3, eac3, aac, dts, flac, wav · srt, ass, sup';

const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p;

function count(n: number, one: string, many = one): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** The kind of a file in the list. */
export function fileKind(src: PoolSource): string {
  if (src.base) return 'the base';
  const k = new Set(src.streams.map((s) => s.kind));
  if (k.has('video')) return 'release';
  if (k.has('audio')) return 'audio';
  if (k.has('subtitles')) return 'subtitles only';
  return 'no tracks';
}

/** "video AVC · 2 audio · 4 subtitles"; one audio track with its format;
 * a missing bitrate is measured. */
export function streamsLine(src: PoolSource, rows: Row[], measuring: string[] = []): string {
  const by = (k: string) => src.streams.filter((s) => s.kind === k);
  const v = by('video'), a = by('audio'), s = by('subtitles');
  const caption = (track: string) => rows.find((r) => r.track === track)?.caption.replace(/ · original language$/, '') ?? '';
  const out: string[] = [];
  if (v.length) out.push(`video ${caption(v[0].track) || v[0].codec.toUpperCase()}`.trim());
  if (a.length === 1) out.push(`1 audio ${caption(a[0].track)}`.trim());
  else if (a.length) out.push(count(a.length, 'audio'));
  if (s.length) out.push(count(s.length, 'subtitle track', 'subtitles'));
  if (a.some((x) => measuring.includes(x.track))) out.push('no bitrate tag — measuring');
  return out.join(' · ') || 'no tracks';
}

const SEV: Record<string, number> = { error: 3, warning: 2, warn: 2, info: 1 };

/** The import check in words: "✓ nothing to note", or the most serious
 * finding ("! 3 CRC errors …") with the others under it. */
export function diagWords(d: Diag | undefined): FileRow['diag'] {
  if (!d) return { text: 'not checked yet', glyph: '○', cls: 'df-faint', more: [] };
  if (d.state === 'checking') return { text: 'checking…', glyph: '▸', cls: 'acc', more: [] };
  if (d.state === 'failed') return { text: `couldn't check: ${d.error}`, glyph: '×', cls: 'err', more: [] };
  const f = [...d.findings].sort((a, b) => (SEV[b.severity.toLowerCase()] ?? 0) - (SEV[a.severity.toLowerCase()] ?? 0));
  if (!f.length) return { text: 'nothing to note', glyph: '✓', cls: 'ok', more: [] };
  const sev = (SEV[f[0].severity.toLowerCase()] ?? 1);
  const glyph = sev >= 3 ? '×' : sev === 2 ? '!' : 'i';
  const cls = sev >= 3 ? 'err' : sev === 2 ? 'warn' : 'acc';
  const text = f.length > 1 ? `${f[0].message} · ${f.length - 1} more` : f[0].message;
  return { text, glyph, cls, more: f.map((x) => (x.detail ? `${x.message}\n  (${x.detail})` : x.message)) };
}

/** One row per file, the base first, then in the order they were added. */
export function fileRows(pool: PoolSource[], roles: TrackRoles | null, diags: Record<string, Diag> = {}): FileRow[] {
  const rows = roles?.groups.flatMap((g) => g.rows) ?? [];
  const measuring = roles?.bitrate_missing ?? [];
  return [...pool].sort((a, b) => Number(b.base) - Number(a.base) || a.id - b.id).map((src) => ({
    id: src.id,
    name: fileName(src.path),
    kind: fileKind(src),
    streams: streamsLine(src, rows, measuring),
    diag: src.missing ? { text: 'missing — the file is not where it was', glyph: '×', cls: 'err', more: [] } : diagWords(diags[src.path]),
    base: src.base,
    canBase: src.streams.some((s) => s.kind === 'video'),
    missing: !!src.missing,
    path: src.path,
  }));
}

/** "Base and sources — 10 files". */
export function intakeTitle(n: number): string {
  return n ? `Base and sources — ${count(n, 'file', 'files')}` : 'Base and sources';
}

/** The question before another file becomes the base, or null when no
 * work would be lost (nothing matched yet). The dubs are matched against
 * the base's audio, so analysed ones are matched again. */
export function baseChangeQuestion(file: string, analysed: number): string | null {
  if (!analysed) return null;
  return `Make ${file} the base? Its video becomes the output's and the dubs are matched against its audio: ${count(analysed, 'dub that is', 'dubs that are')} already synced will need Sync again. It is one undo step.`;
}

/** The inspector's stream lines of a file: kind, name, the
 * original title in quotes with the format, and its part in the output. */
export interface StreamLine { kind: string; name: string; detail: string; note: string }

export function streamLines(g: Group | undefined): StreamLine[] {
  if (!g) return [];
  const K: Record<string, string> = { video: 'VIDEO', audio: 'AUDIO', subtitles: 'SUBS' };
  return g.rows.map((r) => ({
    kind: K[r.kind] ?? r.kind.toUpperCase(),
    name: r.kind === 'video' ? r.caption : r.name.replace(/ \(base\)$/, ''),
    detail: [r.pool_title ? `“${r.pool_title}”` : '', r.kind === 'video' ? '' : r.caption.replace(/ · original language$/, '')].filter(Boolean).join(' · '),
    note: r.kind === 'video' && g.base ? 'the output video' : r.original ? 'original' : r.in_output ? '' : 'not in the output',
  }));
}

// ------------------------------------------------------------ 2 Track roles

/** A subtitle row's Synced to in words. */
export function syncedToWord(r: Row): string {
  const m = r.sub_sync?.method;
  const dub = r.follows ? shortTrack(r.follows.name) : 'a dub';
  if (m === 'follow_speech') return `⛓ speech of ${dub}`;
  if (r.follows || m === 'follow') return `⛓ follows ${dub}`;
  switch (m) {
    case 'base_subs': return 'base subtitles';
    case 'speech': return 'speech';
    case 'manual': return r.sub_sync?.offset_ms ? `by hand (${r.sub_sync.offset_ms > 0 ? '+' : '−'}${Math.abs(r.sub_sync.offset_ms)} ms)` : 'keep as is';
    case 'pass_through': return 'keep as is';
    default: return 'automatic';
  }
}

/** "Ukrainian DUB (StudioA)" → "StudioA" (see `shortName`). */
export const shortTrack = shortName;

export interface SyncOption { value: string; label: string; disabled?: boolean; title?: string }

/** The Synced to choices of a subtitle row: base subtitles, ⛓
 * follow each fitted dub, speech (never for a Forced track), keep
 * as is; "automatic" returns it to the cascade. */
export function syncedToOptions(r: Row): SyncOption[] {
  const v = r.sub_sync;
  const opts: SyncOption[] = [{ value: 'auto', label: 'automatic (the app chooses)' }];
  opts.push(v?.base_subs === false
    ? { value: 'base_subs', label: 'base subtitles', disabled: true, title: 'The base has no subtitles' }
    : { value: 'base_subs', label: 'base subtitles' });
  for (const f of r.follow_options ?? []) opts.push({ value: `follow:${f.track}`, label: `⛓ follows ${f.name}` });
  if (!v?.forced) opts.push({ value: 'speech', label: 'speech (whisper)' });
  opts.push({ value: 'manual', label: 'keep as is (times as delivered)' });
  return opts;
}

/** The select's value for a row's current method. */
export function syncedToValue(r: Row): string {
  const v = r.sub_sync;
  if (!v || v.auto) return 'auto';
  if (v.method === 'follow' || v.method === 'follow_speech') return r.follows ? `follow:${r.follows.track}` : 'auto';
  if (v.method === 'manual') return 'manual';
  return v.method;
}

/** `subsync_set` arguments for a choice. */
export function syncedToArgs(track: string, value: string): Record<string, unknown> {
  if (value.startsWith('follow:')) return { track, method: 'follow', reference: value.slice(7) };
  if (value === 'manual') return { track, method: 'manual', offset_ms: 0 };
  return { track, method: value };
}

/** "Sync 8 dubs and 10 subtitle tracks"; "…" when it asks first
 * (open guesses to confirm). */
export function syncButton(rows: Row[], openGuesses: boolean): string {
  const dubs = rows.filter((r) => r.role === 'fit').length;
  const subs = rows.filter((r) => r.kind === 'subtitles' && r.role === 'sync').length;
  const d = count(dubs, 'dub', 'dubs'), s = count(subs, 'subtitle track', 'subtitle tracks');
  const what = dubs && subs ? `${d} and ${s}` : dubs ? d : subs ? s : '';
  if (!what) return 'Continue to Sync';
  return `Sync ${what}${openGuesses ? '…' : ''}`;
}

/** The inspector's fields for a row, in order. Each
 * field: what it is, whether it applies to this row, and why not. */
export interface Field { key: string; label: string; applies: boolean; why?: string }

export function inspectorFields(r: Row): Field[] {
  const out = r.in_output && r.kind !== 'video';
  const ukrAudio = r.kind === 'audio' && r.lang === 'ukr';
  const syncs = r.role === 'fit' || (r.kind === 'subtitles' && r.role === 'sync');
  const lossless = /truehd|dts/i.test(r.facts?.format ?? r.caption);
  return [
    { key: 'role', label: 'Role', applies: r.role_options.length > 1, why: 'the only role this track can have' },
    { key: 'synced', label: 'Synced to', applies: syncs, why: r.kind === 'video' ? 'the base video is the timeline' : 'kept as it is' },
    { key: 'lang', label: 'Language', applies: out },
    { key: 'type', label: 'Type', applies: out && (r.kind === 'subtitles' || (ukrAudio && !r.commentary)), why: 'Ukrainian audio and subtitles only' },
    { key: 'studio', label: 'Studio', applies: out },
    { key: 'source_label', label: 'Source', applies: out },
    { key: 'commentary', label: 'Commentary', applies: out && r.kind === 'audio', why: 'audio only' },
    { key: 'title', label: 'Title', applies: out },
    { key: 'compat', label: 'Compatibility copy', applies: r.kind === 'audio' && lossless, why: 'only for TrueHD / DTS' },
    { key: 'followers', label: 'Subtitles that follow it', applies: r.role === 'fit', why: 'only a fitted dub can be followed' },
  ];
}

/** Subtitle rows that follow `track` (the inspector's "Subtitles that follow it"). */
export function followers(rows: Row[], track: string): Row[] {
  return rows.filter((x) => x.kind === 'subtitles' && x.follows?.track === track);
}

/** The best-match mark under a fit's Synced to: "best match"
 * when the reference is the clear best, else the best by name. */
export function bestMark(r: Row): { text: string; use: string | null } | null {
  const b = r.best_base;
  if (!b || b.scores.length < 2) return null;
  const name = b.name.replace(/ \(base\)$/, '').replace(/ audio$/, '');
  if (!b.clear) return { text: 'no clear best', use: null };
  if (r.reference?.track === b.track) return { text: 'best match', use: null };
  return { text: `best: ${name}`, use: b.track };
}
