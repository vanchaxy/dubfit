// Track-role logic of the front end: role words and explanations, the
// languages shown by name, and the live utp title preview (the same rules
// as crates/core/src/layout_mux.rs `audio_title` / `sub_title` and
// crates/core/src/roles.rs `title_preview`, so a cell edit updates the
// title before the core answers).

import type { Kind, Row, Role } from './model';

export const ROLE_LABEL: Record<Role, string> = {
  reference_keep: 'Reference + Keep',
  reference: 'Reference only',
  keep: 'Keep as is',
  fit: 'Fit to reference',
  sync: 'Sync',
  compatibility: 'Compatibility copy',
  drop: 'Drop',
};

export const ROLE_HELP: Record<Role, string> = {
  reference_keep: 'Others sync to it, and it goes to the output. Chosen here, every fit whose reference you haven\'t picked syncs to it.',
  reference: 'Others sync to it; not in the output. Chosen here, every fit whose reference you haven\'t picked syncs to it.',
  keep: 'Copied as is: already in sync with the base video.',
  fit: 'Move, cut and fill it to match the base video. Copied without re-encoding where possible.',
  sync: 'Re-time the subtitles to the base video.',
  compatibility: 'An AC-3 copy of the fitted track for players without TrueHD/DTS.',
  drop: 'Leave it out of the release. Its analysis is kept.',
};

/** The role tag's colour class (reference = ref waveform, fit = dub). */
export function roleClass(r: Role): string {
  if (r === 'reference_keep' || r === 'reference') return 'df-role df-role--ref';
  if (r === 'fit') return 'df-role df-role--fit';
  return 'df-role';
}

export const LANGS: [string, string][] = [
  ['ukr', 'Ukrainian'], ['eng', 'English'], ['jpn', 'Japanese'], ['rus', 'Russian'], ['fre', 'French'],
  ['ger', 'German'], ['spa', 'Spanish'], ['ita', 'Italian'], ['por', 'Portuguese'], ['pol', 'Polish'],
  ['cze', 'Czech'], ['slo', 'Slovak'], ['bel', 'Belarusian'], ['kor', 'Korean'], ['chi', 'Chinese'],
  ['hin', 'Hindi'], ['ara', 'Arabic'], ['tur', 'Turkish'], ['heb', 'Hebrew'], ['hun', 'Hungarian'],
  ['gre', 'Greek'], ['dut', 'Dutch'], ['swe', 'Swedish'], ['nor', 'Norwegian'], ['dan', 'Danish'],
  ['fin', 'Finnish'], ['est', 'Estonian'], ['lav', 'Latvian'], ['lit', 'Lithuanian'], ['rum', 'Romanian'],
  ['bul', 'Bulgarian'], ['srp', 'Serbian'], ['hrv', 'Croatian'], ['tha', 'Thai'], ['vie', 'Vietnamese'],
  ['ind', 'Indonesian'], ['geo', 'Georgian'], ['crh', 'Crimean Tatar'], ['zxx', 'No linguistic content'],
];
const ALIASES: Record<string, string> = {
  uk: 'ukr', en: 'eng', ja: 'jpn', ru: 'rus', fr: 'fre', fra: 'fre', de: 'ger', deu: 'ger', es: 'spa',
  it: 'ita', ko: 'kor', zh: 'chi', zho: 'chi', pl: 'pol', ces: 'cze', slk: 'slo', ell: 'gre', nld: 'dut',
  ron: 'rum', kat: 'geo',
};

export function canonLang(code: string): string {
  const c = (code || '').toLowerCase();
  return ALIASES[c] ?? c;
}

/** `jpn` → `Japanese`; never an ISO code or `und`. */
export function langName(code: string | null | undefined): string {
  const c = canonLang(code ?? '');
  if (!c || c === 'und') return 'Unknown — choose';
  return LANGS.find(([k]) => k === c)?.[1] ?? 'Other language';
}

export const VO_TYPES = ['DUB', 'MVO', 'DVO', 'SVO'];
export const SUB_KINDS = ['Full', 'Forced', 'SDH'];

const SEP = ' | ';

/** The pages/40 audio title from the track's fields and stream facts. */
export function audioTitle(r: Pick<Row, 'lang' | 'vo_type' | 'source_label' | 'studio' | 'facts'>): string {
  const lang = LANGS.find(([k]) => k === canonLang(r.lang))?.[1] ?? r.lang;
  const v = [lang, r.facts?.format ?? '', r.facts?.channels ?? ''];
  if (r.facts?.bitrate_kbps) v.push(`${r.facts.bitrate_kbps} kbps`);
  if (r.vo_type && VO_TYPES.includes(r.vo_type)) {
    v.push(r.vo_type);
    if (r.source_label) v.push(r.source_label);
    if (r.studio) v.push(r.studio);
  }
  return v.join(SEP);
}

/** The pages/40 subtitle title. */
export function subTitle(r: Pick<Row, 'lang' | 'sub_kind' | 'forced' | 'source_label' | 'translator'>): string {
  const lang = LANGS.find(([k]) => k === canonLang(r.lang))?.[1] ?? r.lang;
  const kind = r.sub_kind && SUB_KINDS.includes(r.sub_kind) ? r.sub_kind : r.forced ? 'Forced' : 'Full';
  const v = [lang, kind];
  if (r.source_label) v.push(r.source_label);
  if (r.translator) v.push(`Переклад: ${r.translator}`);
  return v.join(SEP);
}

/**
 * The title the track would get: an explicit title wins; kept audio keeps
 * a valid utp title of its own (`own_title`, checked by the core); else the
 * automatic title. `null` for tracks not in the output.
 */
export function titlePreview(r: Row): string | null {
  if (!r.in_output) return null;
  if (r.title) return r.title;
  if (r.kind === 'audio') {
    if ((r.role === 'keep' || r.role === 'reference_keep') && r.own_title && ownTitleStillFits(r)) return r.own_title;
    return audioTitle(r);
  }
  if (r.kind === 'subtitles') return subTitle(r);
  return null;
}

/** An own title stays only while the fields it names still agree. */
function ownTitleStillFits(r: Row): boolean {
  const t = r.own_title ?? '';
  const f = t.split(SEP);
  const lang = LANGS.find(([k]) => k === canonLang(r.lang))?.[1];
  if (lang && f[0] !== lang) return false;
  if (r.vo_type && !f.includes(r.vo_type)) return false;
  if (!r.vo_type && f.some((x) => VO_TYPES.includes(x))) return false;
  return true;
}

/** The parts of a preview that still need a value ("type?"). */
export function titleGaps(r: Row): string[] {
  const g: string[] = [];
  if (r.in_output && r.kind === 'audio' && canonLang(r.lang) === 'ukr' && !r.vo_type && !r.commentary) g.push('type?');
  if (r.in_output && r.kind !== 'video' && (!r.lang || r.lang === 'und')) g.push('language?');
  return g;
}

/** Applies an edit locally (optimistic), for the live title. */
export function withEdit(r: Row, field: string, value: string | null): Row {
  const x: Row = { ...r, suggested: { ...r.suggested }, needs: { ...r.needs } };
  delete x.suggested[field];
  delete x.needs[field];
  (x as unknown as Record<string, unknown>)[field] = value;
  x.title_preview = titlePreview(x);
  return x;
}

/** Rows in output order with a new position for one of them (drag). */
export function reorder(order: string[], track: string, to: number): string[] {
  const v = order.filter((t) => t !== track);
  v.splice(Math.max(0, Math.min(to, v.length)), 0, track);
  return v;
}

/** One section of the Track roles table. */
export interface Section { key: Kind | 'dropped'; label: string; rows: Row[] }

const KINDS: [Kind, string][] = [['video', 'Video'], ['audio', 'Audio'], ['subtitles', 'Subtitles']];

/** The table's sections: Video, Audio, Subtitles in output order, then the
 * tracks that are not in the output (kept in file order). Empty sections are
 * left out. */
export function typeSections(rows: Row[]): Section[] {
  const out = rows.filter((r) => r.in_output && r.position);
  const v: Section[] = KINDS.map(([k, label]) => ({
    key: k, label, rows: out.filter((r) => r.kind === k).sort((a, b) => (a.position ?? 0) - (b.position ?? 0)),
  }));
  v.push({ key: 'dropped', label: 'Not in the output', rows: rows.filter((r) => !(r.in_output && r.position)) });
  return v.filter((x) => x.rows.length);
}

/** The full output order (video, audio, subtitles) with `track` placed at
 * index `to` of its own section; null when nothing changes or `track` isn't
 * in the output. */
export function moveInSection(rows: Row[], track: string, to: number): string[] | null {
  const secs = typeSections(rows).filter((s) => s.key !== 'dropped');
  const sec = secs.find((s) => s.rows.some((r) => r.track === track));
  if (!sec) return null;
  const ids = sec.rows.map((r) => r.track);
  const next = reorder(ids, track, to);
  const after = secs.flatMap((s) => (s === sec ? next : s.rows.map((r) => r.track)));
  const cur = rows.filter((r) => r.in_output && r.position).sort((a, b) => (a.position ?? 0) - (b.position ?? 0)).map((r) => r.track);
  if (after.join() === cur.join()) return null;
  return after;
}

/** Moves `track` by ±n inside its section (Alt+↑/↓). */
export function stepInSection(rows: Row[], track: string, delta: number): string[] | null {
  const sec = typeSections(rows).find((s) => s.key !== 'dropped' && s.rows.some((r) => r.track === track));
  if (!sec) return null;
  const i = sec.rows.findIndex((r) => r.track === track);
  return moveInSection(rows, track, Math.max(0, Math.min(sec.rows.length - 1, i + delta)));
}

/** Drops `track` on the row `target`: it takes the target's place in their
 * common section; null across sections. */
export function dropOnRow(rows: Row[], track: string, target: string): string[] | null {
  if (track === target) return null;
  const sec = typeSections(rows).find((s) => s.key !== 'dropped' && s.rows.some((r) => r.track === track));
  const to = sec?.rows.findIndex((r) => r.track === target) ?? -1;
  return sec && to >= 0 ? moveInSection(rows, track, to) : null;
}

/** The header chip: "4 tracks have suggestions · 9 guessed values". */
export function suggestionSummary(c: { with_suggestions: number; suggested_values: number }): string {
  if (c.with_suggestions === 0) return 'Roles confirmed';
  const t = c.with_suggestions === 1 ? '1 track has suggestions' : `${c.with_suggestions} tracks have suggestions`;
  const v = c.suggested_values === 1 ? '1 guessed value' : `${c.suggested_values} guessed values`;
  return `${t} · ${v}`;
}
