// 5 Render + QC: the check
// columns of every dub, a cell per dub and check, "changed since", the
// head's encoder words and buttons, the "Render N changed dubs?" rows, the
// Moment links of the check lines and the processing log. Pure, tested in
// renderwords.test.ts.

import type { QcBed, QcLine, QcStretch, RenderFit, SubRender } from './model';
import { at, secs } from './words';

export interface CheckCol { name: string }
export type CellState = 'pass' | 'info' | 'warn' | 'fail' | 'none';
export interface Cell { state: CellState; glyph: string; tip: string; lines: QcLine[] }

const RANK: Record<CellState, number> = { none: -1, pass: 0, info: 1, warn: 2, fail: 3 };
const GLYPH: Record<CellState, string> = { none: '·', pass: '✓', info: 'i', warn: '!', fail: '×' };

/** The eight columns, always in this order (the QC lines' names). */
export const CHECK_ORDER = ['Integrity', 'Audio settings', 'Duration', 'Re-encoded', 'Joins', 'Loudness at joins', 'Peak', 'Final sync'];

/** The eight columns, then any other check a dub's QC reports (Pitch,
 * Tempo) in the order they first appear. */
export function checkColumns(fits: RenderFit[]): CheckCol[] {
  const out: CheckCol[] = CHECK_ORDER.map((name) => ({ name }));
  for (const f of fits) for (const l of f.qc?.lines ?? []) {
    if (!out.some((c) => c.name === l.name)) out.push({ name: l.name });
  }
  return out;
}

/** One dub's cell for a check: the worst of its lines ("·" before a QC). */
export function cellOf(f: RenderFit, name: string): Cell {
  const lines = (f.qc?.lines ?? []).filter((l) => l.name === name);
  if (!lines.length) return { state: 'none', glyph: GLYPH.none, tip: f.qc ? 'not checked for this dub' : 'not checked yet', lines };
  const state = lines.reduce<CellState>((w, l) => (RANK[l.status] > RANK[w] ? l.status : w), 'pass');
  return { state, glyph: GLYPH[state], tip: `${name}: ${lines.map((l) => l.text).join(' · ')}`, lines };
}

/** The render column in words. */
export function stateWords(f: RenderFit): { text: string; pct: number; busy: boolean; changed: boolean } {
  if (f.state === 'rendering' && f.job) {
    const what = f.job.kind === 'qc' ? 'checking' : 'rendering';
    const st = f.job.stage ? ` · ${f.job.stage}` : '';
    // Each dub's own percent in its row.
    const pct = Math.round(f.job.progress * 100);
    return { text: `${what} ${pct} %${st}`, pct, busy: true, changed: false };
  }
  if (f.error) return { text: 'failed', pct: 0, busy: false, changed: false };
  if (f.rendered && f.changed_since) return { text: 'rendered · changed since', pct: 100, busy: false, changed: true };
  if (f.rendered) return { text: f.qc ? 'rendered · checked' : 'rendered', pct: 100, busy: false, changed: false };
  if (f.blocked?.length) return { text: 'blocked', pct: 0, busy: false, changed: false };
  if (f.state === 'not_analyzed') return { text: 'not synced', pct: 0, busy: false, changed: false };
  return { text: 'not rendered', pct: 0, busy: false, changed: false };
}

/** The re-encoded column. */
export function reencodedWords(f: RenderFit): string {
  const p = f.plan;
  return !p ? '—' : p.whole_track ? 'whole track' : p.reencoded_secs ? secs(p.reencoded_secs) : 'nothing';
}

const renderable = (f: RenderFit) => !f.blocked?.length && f.state !== 'rendering' && f.state !== 'not_analyzed';

/** The dubs "Render N changed dubs…" renders: not rendered yet, or edited
 * since their render. */
export function changedFits(fits: RenderFit[]): RenderFit[] {
  return fits.filter((f) => renderable(f) && (!f.rendered || !!f.changed_since));
}

/** The head's buttons: how many each renders. */
export function headButtons(fits: RenderFit[]): { changed: number; all: number; anyRendered: boolean } {
  return { changed: changedFits(fits).length, all: fits.filter(renderable).length, anyRendered: fits.some((f) => f.rendered) };
}

/** Why a dub is in the render request ("start silenced"). */
export function renderWhy(f: RenderFit): string {
  if (f.changed_since?.words) return f.changed_since.words;
  if (!f.rendered) return 'not rendered yet';
  return 'rendered before';
}

/** The encoder in the head's words: "the real ones (qaac for AAC, Dolby
 * for AC-3)", or the stand-in's warning. */
export function encoderHead(fits: RenderFit[]): { text: string; standIn: boolean; missing: boolean } {
  const standIn = fits.some((f) => f.encoder?.stand_in);
  if (standIn) return { text: 'Test stand-in — not for release', standIn, missing: false };
  const names = new Set(fits.map((f) => f.encoder?.name ?? '').filter(Boolean));
  const missing = [...names].some((n) => n.startsWith('missing'));
  const parts: string[] = [];
  if (names.has('qaac')) parts.push('qaac for AAC');
  if (names.has('deew')) parts.push('Dolby for AC-3');
  if (names.has('eac3to')) parts.push('eac3to for DTS');
  if (names.has('missing_qaac')) parts.push('qaac not set up');
  if (names.has('missing_dee')) parts.push('Dolby encoder (DEE) not set up');
  if (!parts.length) return { text: 'the real ones', standIn, missing };
  return { text: missing ? parts.join(', ') : `the real ones (${parts.join(', ')})`, standIn, missing };
}

/** The encoders the request uses, short ("qaac", "qaac and Dolby"). */
export function encoderShort(fits: RenderFit[]): string {
  const w = [...new Set(fits.map((f) => (f.encoder?.stand_in ? 'the test stand-in' : f.encoder?.name === 'deew' ? 'Dolby' : f.encoder?.name ?? '')).filter((x) => x && !x.startsWith('missing')))];
  return w.length > 1 ? `${w.slice(0, -1).join(', ')} and ${w[w.length - 1]}` : w[0] ?? '';
}

export interface DialogRow { track: string; name: string; why: string; reencoded: number; cost: string; costly: boolean; overwrites: boolean }

/** The render dialog ("Render 5 changed dubs?"): per dub
 * the reason and its re-encoded seconds; the total of the ticked ones and
 * the title. */
export function renderDialog(fits: RenderFit[], left: string[] = []): { title: string; rows: DialogRow[]; n: number; total: number; totalWords: string; button: string } {
  const rows = fits.map((f) => {
    const r = f.plan?.whole_track ? (f.runtime_secs ?? f.plan.reencoded_secs) : f.plan?.reencoded_secs ?? 0;
    return { track: f.track, name: f.name, why: renderWhy(f), reencoded: r, cost: f.plan?.whole_track ? 'whole track' : `${r ? secs(r) : '0 s'}`, costly: r > 0, overwrites: !!f.overwrites };
  });
  const on = rows.filter((r) => !left.includes(r.track));
  const total = on.reduce((a, r) => a + r.reencoded, 0);
  const changed = fits.length > 0 && fits.every((f) => f.changed_since || !f.rendered) && fits.some((f) => f.changed_since);
  const dubs = (n: number) => `${n} ${n === 1 ? 'dub' : 'dubs'}`;
  const title = `Render ${changed ? `${fits.length} changed ${fits.length === 1 ? 'dub' : 'dubs'}` : dubs(fits.length)}?`;
  const enc = encoderShort(fits.filter((f) => !left.includes(f.track)));
  const totalWords = total ? `${secs(total)} re-encoded${enc ? ` (${enc})` : ''}` : 'nothing re-encoded';
  return { title, rows, n: on.length, total, totalWords, button: `Render ${on.length}` };
}

/** What the mux waits for, in words ('' when nothing). */
export function muxWaits(fits: RenderFit[]): string {
  const todo = fits.filter((f) => !f.rendered || f.state === 'rendering').length;
  const changed = fits.filter((f) => f.rendered && f.changed_since && f.state !== 'rendering').length;
  const fails = fits.flatMap((f) => (f.qc?.lines ?? []).filter((l) => l.status === 'fail').map((l) => `${f.name}, ${l.name.toLowerCase()}`));
  const parts: string[] = [];
  if (todo) parts.push(`${todo} ${todo === 1 ? 'dub' : 'dubs'} to render`);
  if (changed) parts.push(`${changed} ${changed === 1 ? 'dub' : 'dubs'} changed since the render`);
  if (fails.length) parts.push(`${fails.length} failed ${fails.length === 1 ? 'check' : 'checks'} (${fails.join('; ')})`);
  return parts.join(' · ');
}

/** The Check moment a check line at `t` belongs to: one of this dub that
 * contains the time (±0.5 s), else the nearest within 2 s. */
export function momentAt<M extends { n: number; key: string; start: number; end: number; members: { it: { track?: string | null } }[] }>(list: M[], track: string, t: number): M | null {
  const mine = list.filter((m) => m.members.some((x) => (x.it.track ?? '') === track));
  const inside = mine.find((m) => t >= m.start - 0.5 && t <= m.end + 0.5);
  if (inside) return inside;
  let best: M | null = null;
  let d = 2;
  for (const m of mine) {
    const x = Math.min(Math.abs(t - m.start), Math.abs(t - m.end));
    if (x <= d) { d = x; best = m; }
  }
  return best;
}

/** The processing log for the release description: one line per dub,
 * the lines in output order ("Copy all N"). */
export function provenanceAll(fits: RenderFit[]): { lines: { name: string; line: string; standIn: boolean }[]; all: string } {
  const lines = fits.filter((f) => f.provenance?.line).map((f) => ({ name: f.name, line: f.provenance!.line, standIn: f.provenance!.stand_in }));
  return { lines, all: lines.map((l) => l.line).join('\n') };
}

/** The plan's caption: "AAC 2.0 256 kbps, kept · same speed". */
export function planCaption(f: RenderFit): string {
  const speed = f.kind === 'same_fps' ? 'same speed' : f.kind === 'variable' ? 'speed changes inside' : f.kind ? 'speed change' : '';
  return [f.format ? `${f.format}${f.kind === 'same_fps' ? ', kept' : ''}` : '', speed].filter(Boolean).join(' · ');
}

/** A final-sync stretch row: its words with the error and, once
 * kept in Check, the reason; the buttons it offers. */
export function stretchRow(s: QcStretch): { text: string; cls: string; buttons: { key: 'show' | 'rematch' | 'accept'; label: string; enabled: boolean; title: string }[] } {
  const text = `${s.words} — ${Math.round(s.total_ms)} ms from the base${s.accepted ? ` · accepted: ${s.accepted}` : ''}`;
  const cls = s.accepted ? 'df-muted' : s.over ? 'err' : 'warn';
  const buttons: { key: 'show' | 'rematch' | 'accept'; label: string; enabled: boolean; title: string }[] = [];
  if (s.actions.includes('show')) buttons.push({ key: 'show', label: 'Show in Check', enabled: true, title: s.review != null ? 'Open its moment in Check' : 'Open Check at this time' });
  if (s.actions.includes('rematch')) buttons.push({ key: 'rematch', label: 'Find again here', enabled: true, title: 'Run the match again on this stretch only (one undo step)' });
  if (s.actions.includes('accept') && !s.accepted) buttons.push({ key: 'accept', label: 'Accept…', enabled: s.review != null, title: s.review != null ? 'Keep it as it is, with a reason (its moment in Check)' : 'Predict the sync at Sync first: the moment to accept comes from it' });
  return { text, cls, buttons };
}

/** The parts of a final-sync line in words, joined for one row. */
export function syncParts(l: QcLine): string | null {
  return l.parts?.length ? l.parts.join(' · ') : null;
}


// ------------------------------------------------------------ bed levels

/** The `edit_range` calls of a bed row's buttons (addressed by
 * time in that dub): Match level sets the bed's gain to the dub's own
 * level; Longer fades makes both fades 150 ms. */
export function bedCalls(track: string, b: { start_secs: number; end_secs: number; dub_db: number }): { match: { tool: string; args: Record<string, unknown> }; fades: { tool: string; args: Record<string, unknown> } } {
  const at = { track, start: b.start_secs, end: b.end_secs };
  return {
    match: { tool: 'edit_range', args: { ...at, action: 'gain', gain_db: Math.round(b.dub_db * 10) / 10 } },
    fades: { tool: 'edit_range', args: { ...at, action: 'fades', xfade_ms: 150, xfade_out_ms: 150 } },
  };
}


/** A bed row's state: `kept` with its reason (stored with the
 * piece: Undo), `open` (its actions; `stale` words when a keep no longer
 * applies because the piece moved), or `hidden` (within 2 dB, not kept). */
export function bedRow(b: QcBed): { state: 'kept' | 'open' | 'hidden'; text: string; stale: string } {
  if (b.kept) return { state: 'kept', text: `${at(b.start_secs)}–${at(b.end_secs)}: kept as a natural change — ${b.kept}`, stale: '' };
  const stale = b.kept_stale ? (b.stale_words ?? `kept before as a natural change (${b.kept_stale}), but the piece has moved since — decide again`) : '';
  if (!b.over && !stale) return { state: 'hidden', text: b.words, stale: '' };
  return { state: 'open', text: b.words, stale };
}

/** The `qc_keep` call of "Keep: natural change" (with its reason) or of its
 * Undo. */
export function bedKeepCall(track: string, b: { start_secs: number; end_secs: number }, reason: string | null): { tool: string; args: Record<string, unknown> } {
  const r = { track, check: 'bed_level', start: b.start_secs, end: b.end_secs };
  return { tool: 'qc_keep', args: reason == null ? { ...r, remove: true } : { ...r, reason } };
}

// ------------------------------------------------------- subtitles

/** "+1.000 s", "−0.040 s". */
const off = (x: number) => `${x < 0 ? '−' : '+'}${Math.abs(x).toFixed(3)} s`;
const n = (k: number, one: string, many: string) => (k === 1 ? `1 ${one}` : `${k} ${many}`);

/** The sync line of a subtitle track: the method, then its one
 * offset, its sections or its offsets. */
export function subSyncLine(r: SubRender): string {
  if (r.kept) return 'Kept as is from the base';
  const secs = r.sections ?? [];
  if (secs.length > 1) return `${cap(r.sync)} · ${secs.length} sections: ${secs.slice(0, 4).map((x) => `${off(x.offset_ms / 1000)}`).join(', ')}${secs.length > 4 ? ', …' : ''}`;
  if (r.offsets_secs.length === 1) return `${cap(r.sync)} · ${off(r.offsets_secs[0])}`;
  if (r.offsets_secs.length > 1) return `${cap(r.sync)} · offsets ${r.offsets_secs.slice(0, 4).map(off).join(', ')}${r.offsets_secs.length > 4 ? ', …' : ''}`;
  return `${cap(r.sync)} · in sync as it is`;
}
const cap = (t: string) => (t ? t[0].toUpperCase() + t.slice(1) : t);

/** The cues line: how many, retimed, dropped, hand edits, edited, deleted. */
export function subCuesLine(r: SubRender): string {
  if (r.image) return 'Image subtitles — the cues are pictures';
  const parts = [n(r.cues, 'cue', 'cues')];
  if (r.retimed) parts.push(`${r.retimed} retimed`);
  if (r.dropped) parts.push(`${r.dropped} dropped (inside removed audio)`);
  if (r.hand_edits?.length) parts.push(n(r.hand_edits.length, 'hand timing edit', 'hand timing edits'));
  if (r.edited?.length) parts.push(`${r.edited.length} edited`);
  if (r.deleted?.length) parts.push(`${r.deleted.length} deleted`);
  return parts.join(' · ');
}

/** The ads line: removed and kept findings by kind ("QR code removed, 2
 * links removed, credit block kept"), or not scanned / none. */
export function subAdsLine(r: SubRender): { text: string; cls: string } {
  if (r.image) return { text: 'Not checked for ads (image subtitles) — look through them in Check', cls: 'df-muted' };
  if (!r.ads_scanned) return { text: 'Not scanned for ads', cls: 'warn' };
  const ads = r.ads ?? [];
  if (!ads.length) return { text: 'No ads found', cls: 'ok' };
  const groups = new Map<string, number>();
  for (const a of ads) groups.set(`${a.kind}|${a.state}`, (groups.get(`${a.kind}|${a.state}`) ?? 0) + 1);
  const words = [...groups].map(([k, c]) => {
    const [kind, state] = k.split('|');
    const what = kind === 'qr' ? 'QR code' : kind;
    return `${c > 1 ? `${c} ${what === 'QR code' ? 'QR codes' : `${what}s`}` : what} ${state}`;
  });
  return { text: cap(words.join(', ')), cls: ads.some((a) => a.state === 'open') ? 'warn' : 'ok' };
}

/** The final title with its flags: "Ukrainian | Forced · ukr · Default · Forced". */
export function subTitleLine(r: SubRender): string {
  return [r.title || '(no title)', r.lang, r.default && 'Default', r.forced && 'Forced'].filter(Boolean).join(' · ');
}

/** Fonts in words: "Arial (system), Roboto (attached), X (missing)". */
export function subFontsLine(r: SubRender): string {
  const f = r.fonts ?? [];
  if (!f.length) return '';
  return f.map((x) => `${x.name} (${x.status})`).join(', ');
}

/** The first cue a check is about (Show in Check), if any. */
export const checkCue = (c: { cues?: number[] }) => c.cues?.[0] ?? null;
