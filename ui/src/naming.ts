// The Mux naming form and the MediaInfo view: pure
// helpers over `output_preview` and `mediainfo`, tested in naming.test.ts.

export interface FieldRule { field: string; shown: boolean; required: boolean; reason: string; values: string[]; open: boolean }
export interface NamePart { field: string; text: string; suggested: boolean; missing: boolean }
export interface Suggested { field: string; value: unknown; reason: string }
export interface Conflict { field: string; from_name: string; from_stream: string; reason: string }
export interface NamingFinding { field?: string | null; error: boolean; text: string; detail?: string }

/** What the naming form needs from `output_preview`. */
export interface NamingView {
  naming: Record<string, any>;
  guessed: string[];
  suggested?: Suggested[];
  conflicts?: Conflict[];
  naming_form?: { type: string; rules: string; fields: FieldRule[] };
  name_parts?: NamePart[];
  naming_findings?: NamingFinding[];
  naming_missing?: string[];
  audio_field?: { needed: boolean; reason: string; value?: { codec: string; channels: string; object?: string | null } | null };
}

/** The label under each part of the release name. */
export const PART_LABEL: Record<string, string> = {
  name: 'Name', aka: 'AKA', locale: 'Locale', episode: 'Episode', year: 'Year', cut: 'Cut', ratio: 'Ratio', hybrid: 'Hybrid',
  repack: 'Re-release', edition: 'Edition', region: 'Region', three_d: '3D', source: 'Source', kind: 'Type', resolution: 'Resolution',
  hdr: 'HDR', vcodec: 'Video codec', acodec: 'Audio', channels: 'Channels', object: 'Object', tag: 'Tag',
};

/** The form field a part of the name edits. */
export function fieldOfPart(part: string): string {
  return part === 'name' ? 'title' : part === 'episode' ? 'episode_form' : part;
}

/** A form field's rule (`undefined`: the backend has none, show it). */
export function ruleOf(pv: NamingView, field: string): FieldRule | undefined {
  return pv.naming_form?.fields.find((f) => f.field === field);
}

/** Shown on the form, and if not, why. */
export function shownWords(pv: NamingView, field: string): { shown: boolean; why: string; required: boolean } {
  const r = ruleOf(pv, field);
  if (!r) return { shown: true, why: '', required: false };
  return { shown: r.shown, why: r.reason, required: r.required };
}

/** The suggestion behind a field, if any (the form marks it). */
export function suggestionOf(pv: NamingView, own: Record<string, any>, field: string): Suggested | undefined {
  if (own[field] !== undefined) return undefined;
  const keys = field === 'episode_form' ? ['season', 'episode', 'daily', 'special'] : [field];
  return pv.suggested?.find((x) => keys.includes(x.field));
}

/** "12 fields filled automatically · confirm them" (only what the user
 * hasn't set). */
export function suggestionWords(pv: NamingView, own: Record<string, any>): string | null {
  const n = (pv.suggested ?? []).filter((x) => own[x.field] === undefined).length;
  if (!n) return null;
  return `${n} ${n === 1 ? 'field' : 'fields'} filled automatically · confirm ${n === 1 ? 'it' : 'them'}`;
}

/** The values "Confirm naming" sets: every suggested field's value as the
 * preview has it (so it stops being a suggestion). */
export function confirmValues(pv: NamingView, own: Record<string, any>): Record<string, any> {
  const out: Record<string, any> = {};
  for (const x of pv.suggested ?? []) {
    if (own[x.field] !== undefined) continue;
    const v = pv.naming[x.field];
    out[x.field] = v === null || v === undefined ? (typeof x.value === 'boolean' ? false : '') : v;
  }
  if (out.season !== undefined || out.episode !== undefined || out.daily !== undefined || out.special !== undefined) {
    out.episode_form = pv.naming.episode_form;
  }
  return out;
}

/** The naming object to send: unset fields left out; an empty string
 * stays (it clears a suggestion), an empty number does not. */
export function cleanNaming(n: Record<string, any>): Record<string, any> {
  const nums = new Set(['year', 'season', 'episode']);
  return Object.fromEntries(Object.entries(n).filter(([k, v]) => v !== undefined && v !== null && !(nums.has(k) && (v === '' || Number.isNaN(v)))));
}

/** The episode forms of the picker, in words. */
export const EPISODE_FORMS: [string, string][] = [
  ['episode', 'Episode S##E##'], ['season', 'Whole season S##'], ['daily', 'Daily show (date)'], ['special', 'Special S00E## / S##E00 + name'],
  ['extras', 'Season extras S## Extras'], ['ova', 'Anime OVA S## OVA'], ['film', 'Film (no season)'],
];

/** Which inputs the episode picker shows for a form. */
export function episodeInputs(form: string): { season: boolean; episode: boolean; daily: boolean; special: boolean } {
  return {
    season: !['film', 'daily'].includes(form),
    episode: form === 'episode' || form === 'special',
    daily: form === 'daily',
    special: form === 'special',
  };
}

/** The findings that concern a form field. */
export function findingsOf(pv: NamingView, field: string): NamingFinding[] {
  const alias: Record<string, string[]> = { title: ['title', 'name'], episode_form: ['episode', 'season', 'year'] };
  const keys = alias[field] ?? [field];
  return (pv.naming_findings ?? []).filter((f) => f.field && keys.includes(f.field));
}

// ------------------------------------------------------------ MediaInfo

/** The text split at the matches of `q` (case-insensitive), and how many. */
export function searchParts(text: string, q: string): { parts: { text: string; hit: boolean }[]; count: number } {
  const needle = q.trim().toLowerCase();
  if (!needle) return { parts: [{ text, hit: false }], count: 0 };
  const low = text.toLowerCase();
  const parts: { text: string; hit: boolean }[] = [];
  let i = 0;
  let count = 0;
  for (;;) {
    const j = low.indexOf(needle, i);
    if (j < 0) break;
    if (j > i) parts.push({ text: text.slice(i, j), hit: false });
    parts.push({ text: text.slice(j, j + needle.length), hit: true });
    count++;
    i = j + needle.length;
  }
  if (i < text.length) parts.push({ text: text.slice(i), hit: false });
  return { parts, count };
}

/** `1.42 GiB` as MediaInfo writes sizes. */
export function sizeWords(bytes?: number | null): string {
  if (!bytes) return '—';
  const u = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let v = bytes;
  let k = 0;
  while (v >= 1024 && k < u.length - 1) { v /= 1024; k++; }
  return `${k === 0 ? v : v.toFixed(v >= 100 ? 0 : v >= 10 ? 1 : 2)} ${u[k]}`;
}

/** `0:23:40.019`. */
export function durationWords(s?: number | null): string {
  if (s == null) return '—';
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = s - h * 3600 - m * 60;
  return `${h}:${String(m).padStart(2, '0')}:${x.toFixed(3).padStart(6, '0')}`;
}

/** `8 584 kb/s` (MediaInfo's thousands space). */
export function kbpsWords(k?: number | null): string {
  if (k == null) return '—';
  return `${String(k).replace(/\B(?=(\d{3})+(?!\d))/g, ' ')} kb/s`;
}

export interface MiRow { n: number; kind: string; title?: string | null; language?: string | null; format: string; channels?: string | null; bitrate_kbps?: number | null; default: boolean; forced: boolean; detail?: string | null; ok: boolean }
export interface MiSummary { file_size?: number | null; duration_s?: number | null; overall_kbps?: number | null; chapters: boolean; version?: string | null; rows: MiRow[] }
export interface MiCheck { severity: 'error' | 'warn' | 'info'; rule: string; text: string; track?: number | null }

/** The chip over the MediaInfo card. */
export function crossCheckWords(checks: MiCheck[]): { cls: 'ok' | 'warn' | 'err'; text: string } {
  const e = checks.filter((c) => c.severity === 'error').length;
  const w = checks.filter((c) => c.severity === 'warn').length;
  if (e) return { cls: 'err', text: `${e} ${e === 1 ? 'mismatch' : 'mismatches'} found` };
  if (w) return { cls: 'warn', text: `${w} ${w === 1 ? 'note' : 'notes'} from MediaInfo` };
  return { cls: 'ok', text: 'MediaInfo matches every title' };
}

/** The parts of the release name to show: a field with no text leaves no
 * slot; a required field still to fill in stays as its
 * placeholder. */
export function visibleParts(parts: NamePart[]): NamePart[] {
  return parts.filter((p) => p.missing || (p.text ?? '').trim() !== '');
}

/** After a mux: the note when the naming changed since, i.e.
 * the file the last mux wrote has another name than the preview's. */
export function namingChangedWords(lastMuxed?: string | null, preview?: string | null): string | null {
  if (!lastMuxed || !preview || lastMuxed === preview) return null;
  return `Naming changed since this mux — mux again to use the new name (${preview}).`;
}
