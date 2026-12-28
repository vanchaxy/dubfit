// The one time field: format and parse a time in four units —
// h:mm:ss.mmm, samples (at a rate), video frames (at an exact frame rate)
// and audio frames (the codec's frame length in samples) — step it, read
// the place value of the digit under the wheel, snap it to a frame grid
// (a typed time on Enter, Alt+Enter keeps it exact: `snapTyped`).
// Seconds are the stored value; the unit only changes the view. Pure,
// tested in timefield.test.ts.

export type Unit = 'hms' | 'samples' | 'vframes' | 'aframes' | 'ms';
/** The app-wide units; `ms` is only offered by fields that ask for it
 * (the sync tolerance). */
export const UNITS: Unit[] = ['hms', 'samples', 'vframes', 'aframes'];
const ALL_UNITS: Unit[] = [...UNITS, 'ms'];

/** Short names on the unit switch, and the words for one step. */
export const UNIT_SHORT: Record<Unit, string> = { hms: 'h:m:s', samples: 'smp', vframes: 'v.fr', aframes: 'a.fr', ms: 'ms' };
export const UNIT_WORD: Record<Unit, string> = { hms: 'millisecond', samples: 'sample', vframes: 'video frame', aframes: 'audio frame', ms: 'millisecond' };
export const UNIT_LONG: Record<Unit, string> = { hms: 'h:mm:ss.mmm', samples: 'samples', vframes: 'video frames', aframes: 'audio frames', ms: 'milliseconds' };

/** Audio frame lengths in samples per codec (at any rate). */
export const FRAME_SAMPLES: Record<string, number> = { ac3: 1536, eac3: 1536, aac: 1024, dts: 512, opus: 960 };
const CODEC_WORD: Record<number, string> = { 1536: 'AC-3', 1024: 'AAC', 512: 'DTS', 960: 'Opus' };
/** Codec names (ffprobe) in words. */
const CODEC_NAME: Record<string, string> = { aac: 'AAC', ac3: 'AC-3', eac3: 'E-AC-3', dts: 'DTS', opus: 'Opus', mp3: 'MP3', mp2: 'MP2', vorbis: 'Vorbis', flac: 'FLAC', truehd: 'TrueHD' };

/** An exact frame rate. */
export interface Fps { num: number; den: number }

/** What a field needs to show its value in each unit: the track's sample
 * rate, the base video's frame rate (null when there is no video), the
 * dub's codec frame in samples. */
export interface Ctx { rate: number; fps: Fps | null; frameSamples: number; codec?: string }

/** A frame rate as a rational: the NTSC rates are 24000/1001, 30000/1001,
 * 60000/1001; others are exact (25, 24, 50) or kept to 1/1000. */
export function fpsRational(fps: number | Fps | null | undefined): Fps | null {
  if (fps == null) return null;
  if (typeof fps === 'object') return fps.num > 0 && fps.den > 0 ? fps : null;
  if (!(fps > 0)) return null;
  for (const n of [24000, 30000, 48000, 60000, 120000]) {
    if (Math.abs(fps - n / 1001) < 0.002) return { num: n, den: 1001 };
  }
  if (Math.abs(fps - Math.round(fps)) < 1e-6) return { num: Math.round(fps), den: 1 };
  return { num: Math.round(fps * 1000), den: 1000 };
}

/** The context for a dub or a lane: rate, fps (number or rational) and
 * either the codec name or the frame length in samples or seconds. */
export function ctxOf(o: { rate?: number | null; fps?: number | Fps | null; codec?: string | null; frameSamples?: number | null; frameSecs?: number | null }): Ctx {
  const rate = o.rate && o.rate > 0 ? o.rate : 48000;
  let frameSamples = o.frameSamples ?? (o.codec ? FRAME_SAMPLES[o.codec.toLowerCase().replace(/[^a-z0-9]/g, '')] : undefined);
  if (!frameSamples && o.frameSecs && o.frameSecs > 0) frameSamples = Math.round(o.frameSecs * rate);
  const c: Ctx = { rate, fps: fpsRational(o.fps ?? null), frameSamples: frameSamples && frameSamples > 0 ? frameSamples : 1024 };
  if (o.codec) c.codec = o.codec;
  return c;
}

/** The codec of a track ("E-AC-3"), else the one a frame length stands
 * for ("AAC"), for the words. */
export const codecWord = (frameSamples: number, codec?: string | null) =>
  (codec && CODEC_NAME[codec.toLowerCase()]) || (codec ? codec.toUpperCase() : CODEC_WORD[frameSamples] ?? `${frameSamples}-sample`);

/** Whether a unit can be shown with this context (video frames need a video). */
export const available = (u: Unit, c: Ctx) => u !== 'vframes' || !!c.fps;

/** One unit in seconds. */
export function unitSecs(u: Unit, c: Ctx): number {
  switch (u) {
    case 'hms': case 'ms': return 0.001;
    case 'samples': return 1 / c.rate;
    case 'vframes': return c.fps ? c.fps.den / c.fps.num : 0.001;
    case 'aframes': return c.frameSamples / c.rate;
  }
}

const EPS = 1e-6;
const trim = (x: number, digits: number) => {
  const s = x.toFixed(digits);
  return s.includes('.') ? s.replace(/0+$/, '').replace(/\.$/, '') : s;
};

/** h:mm:ss.mmm; a negative value starts with "−". */
export function hms(t: number): string {
  const neg = t < 0;
  const total = Math.round(Math.abs(t) * 1000);
  const h = Math.floor(total / 3600000);
  const m = Math.floor(total / 60000) % 60;
  const s = Math.floor(total / 1000) % 60;
  const f = total % 1000;
  return `${neg && total ? '−' : ''}${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(f).padStart(3, '0')}`;
}

/** A value in units: whole when it is on the grid, else one decimal. */
function count(t: number, size: number): string {
  const n = t / size;
  const r = Math.round(n);
  const neg = n < 0 && Math.abs(n) >= 0.05;
  if (Math.abs(n - r) < 1e-3) return `${r < 0 ? '−' : ''}${Math.abs(r)}`;
  return `${neg ? '−' : ''}${trim(Math.abs(n), 1)}`;
}

/** The value as the field shows it in `u`. */
export function format(t: number, u: Unit, c: Ctx): string {
  if (!Number.isFinite(t)) return '—';
  if (u === 'hms' || !available(u, c)) return hms(t);
  if (u === 'samples') return `${t < 0 && Math.round(-t * c.rate) ? '−' : ''}${Math.abs(Math.round(t * c.rate))}`;
  return count(t, unitSecs(u, c));
}

export type Parsed = { secs: number } | { error: string };

export const PARSE_HELP = 'Type a time like 0:00:00.192, 0.192, 9216smp, 9af or 4vf';

/** Reads typed text in any unit: `0.192` (in the field's unit), `0:00.192`,
 * `0:00:00.192`, `192ms`, `9216smp`, `9af`, `4vf`; a leading - or − is a
 * negative value (offsets only, `negative`). */
export function parse(text: string, u: Unit, c: Ctx, negative = false): Parsed {
  let s = text.trim().replace(/−/g, '-').replace(/\s+/g, '').replace(/,/g, '.').toLowerCase();
  if (!s) return { error: PARSE_HELP };
  let sign = 1;
  if (s.startsWith('-')) { sign = -1; s = s.slice(1); }
  else if (s.startsWith('+')) s = s.slice(1);
  if (sign < 0 && !negative) return { error: 'A time here cannot be negative' };
  const num = (x: string) => (/^\d+(\.\d*)?$|^\.\d+$/.test(x) ? Number(x) : NaN);
  let secs = NaN;
  const suffix = /^(.*?)(smp|samples?|af|vf|ms|s)$/.exec(s);
  if (s.includes(':')) {
    const parts = s.split(':');
    if (parts.length > 3 || parts.some((p) => p === '')) return { error: PARSE_HELP };
    const v = parts.map(num);
    if (v.some((x) => Number.isNaN(x))) return { error: PARSE_HELP };
    // Only the last part may have a fraction; minutes and seconds < 60.
    if (parts.slice(0, -1).some((p) => p.includes('.'))) return { error: PARSE_HELP };
    if (v.slice(1).some((x) => x >= 60)) return { error: 'Minutes and seconds go up to 59' };
    secs = v.reduce((a, x) => a * 60 + x, 0);
  } else if (suffix) {
    const v = num(suffix[1]);
    if (Number.isNaN(v)) return { error: PARSE_HELP };
    const k = suffix[2];
    if (k === 'ms') secs = v / 1000;
    else if (k === 's') secs = v;
    else if (k === 'af') secs = v * unitSecs('aframes', c);
    else if (k === 'vf') {
      if (!c.fps) return { error: 'No video here: video frames have no length' };
      secs = v * unitSecs('vframes', c);
    } else secs = v / c.rate;
  } else {
    const v = num(s);
    if (Number.isNaN(v)) return { error: PARSE_HELP };
    secs = u === 'hms' || !available(u, c) ? v : v * unitSecs(u, c);
  }
  if (!Number.isFinite(secs)) return { error: PARSE_HELP };
  return { secs: Math.round(sign * secs * 1e9) / 1e9 };
}

/** ◂ / ▸: `n` units on (Shift: n = ±10). Off the grid, the first step
 * lands on the grid in that direction. */
export function step(t: number, u: Unit, c: Ctx, n: number): number {
  const size = unitSecs(available(u, c) ? u : 'hms', c);
  const i = t / size;
  const at = n > 0 ? Math.floor(i + EPS) + n : n < 0 ? Math.ceil(i - EPS) + n : Math.round(i);
  return Math.round(at * size * 1e9) / 1e9;
}

/** The seconds one digit at `index` of the shown text stands for (the
 * wheel over that digit changes it by one); null off the digits. */
export function placeValue(text: string, index: number, u: Unit, c: Ctx): number | null {
  if (index < 0 || index >= text.length || !/\d/.test(text[index])) return null;
  if (u === 'hms' || !available(u, c) || text.includes(':')) {
    // Fields from the right: fraction, seconds, minutes, hours.
    const dot = text.indexOf('.');
    if (dot >= 0 && index > dot) return Math.pow(10, -(index - dot));
    const head = dot >= 0 ? text.slice(0, dot) : text;
    const colons = [...head].map((ch, i) => (ch === ':' ? i : -1)).filter((i) => i >= 0);
    const scales = [1, 60, 3600];
    // Which segment holds the index, counted from the right.
    let seg = 0;
    for (let k = colons.length - 1; k >= 0; k--) {
      if (index < colons[k]) seg++;
    }
    const segEnd = seg === 0 ? head.length : colons[colons.length - seg];
    const place = Math.pow(10, segEnd - 1 - index);
    return place * scales[Math.min(seg, 2)];
  }
  const dot = text.indexOf('.');
  const intEnd = dot >= 0 ? dot : text.length;
  const place = index < intEnd ? Math.pow(10, intEnd - 1 - index) : Math.pow(10, -(index - intEnd));
  return place * unitSecs(u, c);
}

/** Snaps to a grid (seconds) with the words the field shows:
 * "0.190 → 0.192 (snapped to audio frame 9)". */
export function snapTo(t: number, grid: number, what: string): { secs: number; words: string | null } {
  if (!(grid > 0)) return { secs: t, words: null };
  const n = Math.round(t / grid);
  const secs = Math.round(n * grid * 1e9) / 1e9;
  if (Math.abs(secs - t) < 1e-6) return { secs, words: null };
  return { secs, words: `${trim(t, 3)} → ${trim(secs, 3)} (snapped to ${what} ${n})` };
}

/** The grid a typed time snaps to (seconds) and what one step of it is
 * called ("audio frame", "video frame"); null: snapping is off. */
export interface Snap { grid: number; what: string }

/** A typed time after Enter: with snapping on it lands on the
 * grid and the caption says so ("→ 0:00:07.744 (snapped to audio frame
 * 363)"); `exact` (Alt+Enter) keeps it as typed and says how far off the
 * grid it is and what that costs (the audio frame holding an
 * off-grid edge is re-encoded). No caption when it is already on the grid. */
export function snapTyped(t: number, snap: Snap | null | undefined, exact: boolean, u: Unit, c: Ctx): { secs: number; caption: string | null } {
  if (!snap || !(snap.grid > 0)) return { secs: t, caption: null };
  const n = Math.round(t / snap.grid);
  const on = Math.round(n * snap.grid * 1e9) / 1e9;
  const off = Math.abs(on - t);
  if (off < 1e-6) return { secs: on, caption: null };
  if (exact) {
    const cost = snap.what === 'audio frame' ? ` — the audio frame holding it is re-encoded (${trim(snap.grid * 1000, 3)} ms)` : '';
    return { secs: t, caption: `kept exact · ${trim(off * 1000, 3)} ms off the ${snap.what} grid${cost}` };
  }
  return { secs: on, caption: `→ ${format(on, u, c)} (snapped to ${snap.what} ${n})` };
}

/** An offset in words: negative = the dub is late, positive = early. */
export function offsetWords(t: number): string {
  const v = Math.abs(t).toFixed(3);
  if (Math.abs(t) < 0.0005) return 'in sync';
  return t < 0 ? `late ${v}` : `early ${v}`;
}

/** Why a start/end pair can't be (null when it can). */
export function rangeError(a: number, b: number, duration?: number | null): string | null {
  if (a < 0 || b < 0) return 'A time here cannot be before 0';
  if (b <= a) return 'The end is before the start';
  if (duration != null && duration > 0 && b > duration + 1e-6) return `Past the end of the episode (${hms(duration)})`;
  return null;
}

/** The length of a start/end pair in the field's unit. */
export const lengthText = (a: number, b: number, u: Unit, c: Ctx) => format(b - a, u, c);

// -------------------------------------------------- the remembered unit

const KEY = 'df.timeunit';
let unit: Unit | null = null;
const subs = new Set<(u: Unit) => void>();

/** The app's time unit (one choice for every field, kept in the web
 * view's storage; h:mm:ss.mmm when nothing is kept). `kind` keeps a
 * separate choice for one kind of field when a later screen needs it. */
export function loadUnit(kind = ''): Unit {
  if (!kind && unit) return unit;
  let u: Unit = 'hms';
  try {
    const v = localStorage.getItem(KEY + (kind ? '.' + kind : ''));
    if (v && (ALL_UNITS as string[]).includes(v)) u = v as Unit;
  } catch {
    /* storage unavailable */
  }
  if (!kind) unit = u;
  return u;
}

export function saveUnit(u: Unit, kind = '') {
  try {
    localStorage.setItem(KEY + (kind ? '.' + kind : ''), u);
  } catch {
    /* storage unavailable */
  }
  if (!kind) {
    unit = u;
    subs.forEach((f) => f(u));
  }
}

/** Called when the app-wide unit changes. */
export function onUnit(f: (u: Unit) => void): () => void {
  subs.add(f);
  return () => {
    subs.delete(f);
  };
}

/** Forgets the cached unit (tests). */
export function _resetUnit() {
  unit = null;
}
