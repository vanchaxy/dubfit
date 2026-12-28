// 6 Mux: the naming form's groups, where every input
// lives, the Tracks list's origin words, the rule check's head
// and lines, the mux dialog's rows and its reason rule, and the After the
// mux read-back. Pure, tested in muxwords.test.ts.

import type { Finding, OutputPreview, OutTrack, CoverLine, TagLine } from './model';
import type { MiRow } from './naming';
import { durationWords, sizeWords } from './naming';
import { secs } from './words';

/** "Ukrainian DUB (StudioA)" → "StudioA"; a name without brackets stays. */
export const dubName = (n: string) => /\(([^)]+)\)\s*$/.exec(n)?.[1] ?? n;

// ------------------------------------------------------------ naming

export interface NamingGroup { name: string; note: string; fields: string[] }

/** The naming form's groups and fields in order. */
export const NAMING_GROUPS: NamingGroup[] = [
  { name: 'What it is', note: '', fields: ['title', 'aka', 'locale', 'year', 'episode_form', 'episode_name'] },
  { name: 'Version', note: 'all optional', fields: ['cut', 'edition', 'ratio', 'repack', 'hybrid', 'three_d'] },
  { name: 'Source and video', note: '', fields: ['kind', 'source', 'region', 'resolution', 'hdr', 'vcodec'] },
  { name: 'Audio field', note: '', fields: ['acodec', 'channels', 'object'] },
  { name: 'Tag', note: 'optional — never taken from the base (that is its releaser’s)', fields: ['tag'] },
  { name: 'Database IDs', note: 'written as global tags · from the base’s own tags, never fetched', fields: ['imdb', 'tmdb', 'tvdb'] },
];

export type MuxTab = 'naming' | 'extras' | 'after';

/** Where each input and action lives on the three tabs
 * or in the mux dialog. */
export const MUX_PLACES: Record<string, MuxTab | 'dialog'> = {
  'naming form': 'naming', 'shown / required / optional with the reason': 'naming', 'suggestions with their reason': 'naming', 'take from the base again': 'naming',
  'release name as labelled parts': 'naming', 'file name': 'naming', 'MKV Title': 'naming', 'database IDs': 'naming',
  'output tracks in mux order': 'naming', 'utp rule check': 'naming',
  cover: 'extras', chapters: 'extras', 'scene check': 'extras', 'snap all to scene starts': 'extras', tags: 'extras', 'strip junk': 'extras', attachments: 'extras', fonts: 'extras',
  'QC failure needs a reason': 'dialog', mux: 'dialog',
  'file written': 'after', 'titles updated from the final file': 'after', 'post-mux check of every track': 'after', 'MediaInfo summary': 'after', 'MediaInfo cross-check': 'after', 'MediaInfo full text': 'after', 'naming changed since this mux': 'after',
};

// ------------------------------------------------------------ tracks

export const kindTag = (k: OutTrack['kind']) => (k === 'video' ? 'VIDEO' : k === 'audio' ? 'AUDIO' : k === 'subtitles' ? 'SUBS' : '—');

/** A synced subtitle's method in words. */
export function syncWords(t: Pick<OutTrack, 'sync_method' | 'follows'>): string {
  const dub = t.follows ? dubName(t.follows) : 'a dub';
  switch (t.sync_method) {
    case 'base_subs': return 'base subtitles';
    case 'follow': return `follows ${dub}`;
    case 'follow_speech': return `speech of ${dub}`;
    case 'speech': return 'speech';
    case 'manual': return 'by hand';
    case 'pass_through': return 'kept as is';
    default: return '';
  }
}

/** The origin column: "fitted · 0.06 s re-encoded", "base ·
 * kept", "<file> · kept", "synced · base subtitles". */
export function originWords(t: OutTrack): string {
  if (t.origin === 'fitted') {
    const r = t.reencoded;
    const how = !r ? '' : r.whole_track ? 're-encoded whole' : r.secs ? `${secs(r.secs)} re-encoded` : 'copied';
    return how ? `fitted · ${how}` : 'fitted';
  }
  if (t.origin === 'synced') {
    const w = syncWords(t);
    return w ? `synced · ${w}` : 'synced';
  }
  if (t.origin === 'compatibility copy') return 'compatibility copy';
  if (t.from_base || !t.source) return 'base · kept';
  return `${t.source} · kept`;
}

/** The flags column ("Default · Forced"). */
export function flagWords(t: Pick<OutTrack, 'default' | 'forced' | 'commentary'>): string {
  return [t.default && 'Default', t.forced && 'Forced', t.commentary && 'Commentary'].filter(Boolean).join(' · ');
}

/** The delay column ("+20 ms", "" without one). */
export function delayWords(ms?: number | null): string {
  return ms ? `${ms > 0 ? '+' : '−'}${Math.abs(ms)} ms` : '';
}

/** The fix a finding on a track offers, by what it says. */
export function fixOf(f: Finding): { label: string; field: string | null } | null {
  if (/voice-over type|source or studio|studio/i.test(f.text)) return { label: 'Set type', field: 'vo_type' };
  if (/order|first/i.test(f.text)) return { label: 'Move', field: null };
  if (/Default|Forced/.test(f.text)) return { label: 'Fix flags', field: null };
  if (/\btitle/i.test(f.text)) return { label: 'Fix the title', field: 'title' };
  return null;
}

// ------------------------------------------------------------ rule check

/** "Rule check: 0 errors · 1 note". */
export function ruleHead(counts: { errors: number; notes: number }): { text: string; cls: 'ok' | 'warn' | 'err' } {
  const e = counts.errors, n = counts.notes;
  const text = `Rule check: ${e} ${e === 1 ? 'error' : 'errors'} · ${n} ${n === 1 ? 'note' : 'notes'}`;
  return { text, cls: e ? 'err' : n ? 'warn' : 'ok' };
}

export interface RuleLine { glyph: string; cls: 'ok' | 'warn' | 'err' | 'acc'; text: string; go?: MuxTab | 'roles'; finding?: Finding }

const sev = (f: Finding): RuleLine['cls'] => (f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'acc');
const glyphOf = (c: RuleLine['cls']) => (c === 'err' ? '×' : c === 'warn' ? '!' : c === 'acc' ? 'i' : '✓');

/** The utp rule check on the planned file: a ✓ line per area that has no
 * finding, then every general finding (those on a track sit on its row). */
export function ruleLines(pv: Pick<OutputPreview, 'findings' | 'tracks'> & { chapter_list?: { name: string }[] | null; chapters_from_words?: string | null }): RuleLine[] {
  const all = [...pv.findings, ...pv.tracks.flatMap((t) => t.findings)];
  const has = (re: RegExp) => all.some((f) => re.test(`${f.rule} ${f.text}`));
  const out: RuleLine[] = [];
  const audio = pv.tracks.filter((t) => t.kind === 'audio');
  const subs = pv.tracks.filter((t) => t.kind === 'subtitles');
  if (audio.length && !pv.tracks.some((t) => t.kind === 'audio' && t.findings.length) && !has(/audio/i)) out.push({ glyph: '✓', cls: 'ok', text: 'Audio: the first is Ukrainian and Default; order and flags as utp asks' });
  if (subs.length && !pv.tracks.some((t) => t.kind === 'subtitles' && t.findings.length) && !has(/subtitle.*(order|flag|default|forced)/i)) out.push({ glyph: '✓', cls: 'ok', text: 'Subtitles: order and flags' });
  if (!has(/\btitle/i)) out.push({ glyph: '✓', cls: 'ok', text: 'Titles parse and match the streams' });
  out.push({ glyph: '✓', cls: 'ok', text: 'Statistics tags written after the mux' });
  const ch = pv.chapter_list ?? [];
  if (ch.length && !has(/chapter/i)) {
    const names = ch.slice(0, 4).map((c) => c.name).filter(Boolean).join(', ');
    out.push({ glyph: '✓', cls: 'ok', text: `Chapters: ${ch.length}, named${pv.chapters_from_words ? `, ${pv.chapters_from_words}` : ''}${names ? ` (${names}${ch.length > 4 ? ' …' : ''})` : ''}`, go: 'extras' });
  }
  if (subs.length && !has(/link|payment|qr/i)) out.push({ glyph: '✓', cls: 'ok', text: 'Subtitles: no links, payment details or QR codes left' });
  // Chapters off a scene start are listed with Go to chapter.
  for (const f of pv.findings.filter((x) => x.rule !== 'chapter_scene')) {
    const c = sev(f);
    const extras = /chapter|cover|font|attachment|\btag\b/i.test(`${f.rule} ${f.text}`);
    out.push({ glyph: glyphOf(c), cls: c, text: f.text, go: extras ? 'extras' : undefined, finding: f });
  }
  return out;
}

// ------------------------------------------------------------ the mux dialog

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "StudioA (Final sync, Loudness at joins)" → "StudioA final sync, loudness at joins". */
function failedWords(x: string): string {
  const m = /^(.*) \(([^()]*)\)$/.exec(x);
  return m ? `${m[1]} ${m[2].toLowerCase()}` : x;
}

export interface MuxDialog { rows: { label: string; text: string; cls: '' | 'ok' | 'warn' | 'err' }[]; failed: string | null; needsReason: boolean; reason: string; folder: string; overwrites: boolean }

/** The mux dialog from the request's `plain`. */
export function muxDialog(p: any): MuxDialog {
  const tracks: OutTrack[] = p?.tracks ?? [];
  const video = tracks.filter((t) => t.kind === 'video').length;
  const fitted = tracks.filter((t) => t.kind === 'audio' && t.origin === 'fitted');
  const keptAudio = tracks.filter((t) => t.kind === 'audio' && t.origin !== 'fitted');
  const subs = tracks.filter((t) => t.kind === 'subtitles');
  const synced = subs.filter((t) => t.origin === 'synced').length;
  const langs = (ts: OutTrack[]) => [...new Set(ts.map((t) => t.lang_name))];
  const fittedLang = langs(fitted);
  const parts = [
    video ? (video === 1 ? 'video' : `${video} videos`) : '',
    fitted.length ? `${fitted.length} ${fittedLang.length === 1 ? `${fittedLang[0]} ` : ''}${fitted.length === 1 ? 'dub' : 'dubs'} (rendered)` : '',
    keptAudio.length ? `${langs(keptAudio).join(', ')} (kept)` : '',
    subs.length ? `${plural(subs.length, 'subtitle')}${synced ? ` (${synced} synced, ${subs.length - synced} kept)` : ' (kept)'}` : '',
  ].filter(Boolean);
  const rows: MuxDialog['rows'] = [{ label: 'Tracks', text: `${tracks.length}: ${parts.join(' · ')}`, cls: '' }];
  const enc = fitted.reduce((a, t) => a + (t.reencoded && !t.reencoded.whole_track ? t.reencoded.secs ?? 0 : 0), 0);
  const whole = fitted.filter((t) => t.reencoded?.whole_track).length;
  const carry = [enc ? `${secs(enc)} re-encoded in all` : '', whole ? `${plural(whole, 'dub')} re-encoded whole` : ''].filter(Boolean).join(' and ');
  rows.push({ label: 'Re-encoded', text: `nothing more — muxing copies${carry ? `; the renders carry ${carry}` : ''}`, cls: 'ok' });
  const ch = p?.chapters ?? 0;
  rows.push({ label: 'Chapters', text: ch ? `${ch}${p?.chapters_from_words ? ` ${p.chapters_from_words}` : ''}${p?.chapters_edited ? ', edited' : ''}` : 'none', cls: ch ? '' : 'warn' });
  const covers: CoverLine[] = p?.cover ?? [];
  const fonts = p?.fonts ?? 0;
  const att = [fonts ? `${plural(fonts, 'font')} the subtitles use` : '', ...covers.map((c) => `a ${c.slot} cover from ${c.from_words}`)].filter(Boolean);
  rows.push({ label: 'Attachments', text: att.join(' · ') || 'none', cls: '' });
  const tags: TagLine[] = p?.tags ?? [];
  const n = (st: TagLine['state']) => tags.filter((t) => t.state === st).length;
  const tagParts = [
    tags.some((t) => t.state === 'app') ? 'database IDs' : '',
    [n('kept') ? `${plural(n('kept'), 'base tag')} kept` : '', n('edited') ? `${n('edited')} edited` : '', n('added') ? `${n('added')} added` : ''].filter(Boolean).join(', '),
    'statistics tags after the mux',
  ].filter(Boolean);
  rows.push({ label: 'Tags', text: tagParts.join(' · '), cls: '' });
  const e = p?.counts?.errors ?? 0, notes = p?.counts?.notes ?? 0;
  rows.push({ label: 'utp rules', text: e ? `${plural(e, 'error')}${notes ? ` · ${plural(notes, 'note')}` : ''}` : notes ? `no errors · ${plural(notes, 'note')}` : 'no errors', cls: e ? 'err' : 'ok' });
  const failedList: string[] = p?.qc_failed ?? [];
  const failed = failedList.length ? `× ${failedList.length} ${failedList.length === 1 ? 'dub has' : 'dubs have'} a failing check (${failedList.map(failedWords).join(', ')})` : null;
  rows.push({ label: 'Checks', text: failed ?? '✓ every check passes', cls: failed ? 'err' : 'ok' });
  // Findings kept on purpose, with the reasons stored with them.
  const kept: string[] = p?.qc_kept ?? [];
  if (kept.length) rows.push({ label: 'Kept on purpose', text: kept.join(' · '), cls: 'warn' });
  return { rows, failed, needsReason: !!failed, reason: p?.qc_override ?? '', folder: p?.folder ?? '', overwrites: !!p?.overwrites };
}

/** Mux is allowed: no failing check, or a reason. */
export function canMux(d: Pick<MuxDialog, 'needsReason'>, reason: string): boolean {
  return !d.needsReason || reason.trim() !== '';
}

/** The approval's arguments: the reason as `qc_override`. */
export function muxApproveArgs(d: Pick<MuxDialog, 'needsReason'>, reason: string): Record<string, unknown> {
  return d.needsReason && reason.trim() ? { qc_override: reason.trim() } : {};
}

// ------------------------------------------------------------ after the mux

type After = NonNullable<OutputPreview['after_mux']>;

/** "✓ Written" line: name · size · duration. */
export function writtenWords(after: After): { name: string; facts: string } {
  const sum = after.mediainfo;
  const facts = sum ? [sizeWords(sum.file_size), durationWords(sum.duration_s)].filter((x) => x !== '—').join(' · ') : '';
  return { name: after.file_name, facts };
}

export interface ReadBackRow { n: number; title: string; format: string; ch: string; kbps: string; flags: string; check: string; ok: boolean }

/** Every track read back from the file: MediaInfo's
 * row with the post-mux check of that track. */
export function readBackRows(after: After, tracks: Pick<OutTrack, 'n' | 'name' | 'origin'>[]): ReadBackRow[] {
  return (after.mediainfo?.rows ?? []).map((r: MiRow) => {
    const planned = tracks.find((t) => t.n === r.n);
    const chk = planned?.name ? after.tracks.find((x) => x.name === planned.name) : undefined;
    let check: string;
    let ok = r.ok;
    if (chk) {
      ok = ok && chk.pass;
      check = chk.pass
        ? chk.median_ms != null ? `✓ in sync (${chk.median_ms >= 0 ? '+' : '−'}${Math.abs(chk.median_ms).toFixed(1)} ms)` : chk.confidence != null ? `✓ confidence ${chk.confidence.toFixed(2)}` : '✓ in sync'
        : `× out of sync${chk.median_ms != null ? ` (${Math.abs(chk.median_ms).toFixed(0)} ms)` : ''}`;
    } else check = r.ok ? (planned?.origin === 'kept' ? '✓ kept as planned' : '✓ as planned') : `× ${r.detail ?? 'differs from the plan'}`;
    return {
      n: r.n,
      title: r.kind === 'Video' ? `Video${r.detail ? ` · ${r.detail}` : ''}` : r.title ?? `${r.kind} · ${r.language ?? '—'}`,
      format: r.format,
      ch: r.channels ?? '',
      kbps: r.kind === 'Text' || r.bitrate_kbps == null ? '' : String(r.bitrate_kbps),
      flags: flagWords({ default: r.default, forced: r.forced, commentary: false }),
      check, ok,
    };
  });
}

/** The status bar's note after a mux: "checks of the written file: 21 of 21 read back". */
export function readBackNote(rows: ReadBackRow[]): string {
  const ok = rows.filter((r) => r.ok).length;
  return `Mux finished · checks of the written file: ${ok} of ${rows.length} read back`;
}

/** The status bar's note per Mux tab: Extras' undo note,
 * After the mux's read-back count; null keeps the step's own note. */
export function muxNote(tab: MuxTab, pv: Pick<OutputPreview, 'after_mux' | 'tracks'> | null): string | null {
  if (tab === 'extras') return 'Every change here is one undo step and shows in the rule check on Naming and tracks';
  if (tab === 'after' && pv?.after_mux?.mediainfo) return readBackNote(readBackRows(pv.after_mux, pv.tracks));
  return null;
}
