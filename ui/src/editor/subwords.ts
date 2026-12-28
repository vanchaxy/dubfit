// Subtitles in the editor: the pure
// parts — cue shapes, what a lane shows, the overlay, the cue list's
// search, the words of the dialogs and toasts. No imports from the app,
// so the editor state and the tests can use them.

/** One cue on a subtitle lane (timeline seconds). */
export interface Cue {
  /** 1-based, in file order (`subtitle_cues` numbers). */
  n: number;
  s: number;
  e: number;
  /** Display text; empty for image (PGS) cues. */
  t: string;
  /** Ghost: the position before an unconfirmed cut. */
  gs?: number;
  ge?: number;
  /** Check kinds: cut, jump, dropped, overlap, order. */
  f?: string[];
  /** The checks in words. */
  m?: string;
  /** Its original text when its text was edited by hand. */
  o?: string;
  /** Style tags in it, kept by a text edit. */
  tg?: number;
}

export interface SubEdit { kind: string; from?: number | null; to?: number | null; offset: number; scale: number; drop?: boolean; cues: number; label: string }

/** A subtitle lane's sync facts (`editor_timeline`). */
export interface SubsInfo {
  track: string;
  method: string | null;
  kept: boolean;
  edits: SubEdit[];
  flagged: number;
  /** Cues whose text was edited by hand. */
  texts?: number;
  /** Cues deleted by hand, and where they would be. */
  deleted?: number;
  deleted_cues?: { n: number; s?: number | null; e?: number | null; t: string }[];
  follows_name?: string | null;
}

/** A hand edit shown before it is applied (the confirm state). */
export interface SubPreview {
  track: string;
  req: Record<string, unknown>;
  label: string;
  moved: number;
  flags: Record<string, number>;
  /** The suggested positions of the cues it moves. */
  rows: { n: number; start: number | null; end: number | null }[];
}

export type SubDialogKind = 'shift' | 'two_point' | 'section' | 'link';

export interface SubsUi {
  /** The selected cue, and the bottom tab open when it was picked (`at`:
   * a cue picked on a lane with no tab, or in Cues / Subtitles / Text). */
  cue: { lane: string; n: number; at?: string | null } | null;
  query: string;
  preview: SubPreview | null;
  dialog: null | { kind: SubDialogKind; lane: string; values: Record<string, any> };
  /** The cue whose text is being edited, and where. */
  editing?: { lane: string; n: number; where: 'table' | 'list' | 'inspector' } | null;
}

/** The bottom tabs that show cues (Cues, Subtitles, Text). */
export const CUE_TABS = ['cues', 'subs', 'text'];

/** The right column shows the cue panel alone:
 * while a cue is selected and a cue context is open: a cue tab, or the tab
 * state it was picked in (a subtitle lane with no tab). Another tab, Esc,
 * a region or a moment bring the moment panel back. */
export function cuePanelOn(cue: SubsUi['cue'], bottom: string | null | undefined): boolean {
  if (!cue) return false;
  return CUE_TABS.includes(bottom ?? '') || (cue.at ?? null) === (bottom ?? null);
}

export const SUBS_UI: SubsUi = { cue: null, query: '', preview: null, dialog: null, editing: null };

/** Cue text on one line ("a / b"). */
export const oneLine = (t: string) => t.replace(/\s*\n\s*/g, ' / ');

/** A cue block shows its text when it is at least this wide (px). */
export const TEXT_MIN_PX = 36;
export const showsText = (widthPx: number) => widthPx >= TEXT_MIN_PX;

/** Cues inside the view (with a little margin), at most `max`. */
export function visibleCues(cues: Cue[], a: number, b: number, max = 600): Cue[] {
  const out: Cue[] = [];
  for (const c of cues) {
    if (c.e >= a && c.s <= b) out.push(c);
    if (out.length >= max) break;
  }
  return out;
}

/** The cues on screen at `t` of the chosen lanes, one row per lane in lane
 * order (several cues joined; empty when nothing is on screen or the cue
 * is an image); `underVideo` takes the one track's row. */
export function belowRows(lanes: { id: string; name?: string; cues?: Cue[] }[], chosen: string[], t: number): { lane: string; name: string; text: string; image: boolean }[] {
  return lanes
    .filter((l) => chosen.includes(l.id))
    .map((l) => {
      const on = (l.cues ?? []).filter((c) => c.s <= t && t < c.e);
      return {
        lane: l.id,
        name: l.name ?? l.id,
        text: on.map((c) => c.t ?? '').filter(Boolean).join('\n'),
        image: on.length > 0 && on.every((c) => !c.t),
      };
    });
}

/** The one subtitle track under Check's video by default — the
 * first Ukrainian one (by its name), else the first. */
export function defaultUnder(lanes: { id: string; kind: string; name?: string }[]): string | null {
  const subs = lanes.filter((l) => l.kind === 'subtitles');
  return (subs.find((l) => /ukrain|україн|\bukr\b|\buk\b/i.test(l.name ?? '')) ?? subs[0])?.id ?? null;
}

/** Exactly one line under the video — the chosen track's cue at
 * `t` ("— nothing on screen", "(image subtitle)"), never several tracks.
 * `chosen`: a lane id, 'none', or null for the default. */
/** The cue under the video sits in a box of three lines:
 * a longer cue (a patrons' credit block) scrolls inside it and
 * says how long it is, so the panel below never moves. */
export const UNDER_LINES = 3;
export function underBox(text: string, width = 44): { lines: number; long: boolean; note: string } {
  const lines = text.split('\n').reduce((n, x) => n + Math.max(1, Math.ceil(x.length / width)), 0);
  const long = lines > UNDER_LINES;
  return { lines, long, note: long ? `${lines} lines — scroll inside the box` : '' };
}

export function underVideo(lanes: { id: string; kind: string; name?: string; cues?: Cue[] }[], chosen: string | null, t: number): { lane: string | null; text: string; empty: boolean } {
  const id = chosen === 'none' ? null : chosen && lanes.some((l) => l.id === chosen && l.kind === 'subtitles') ? chosen : defaultUnder(lanes);
  if (!id) return { lane: null, text: '', empty: true };
  const row = belowRows(lanes, [id], t)[0];
  if (row.text) return { lane: id, text: row.text, empty: false };
  return { lane: id, text: row.image ? '(image subtitle)' : '— nothing on screen', empty: !row.image };
}

/** The cue list's search: text (any case), `#42` or `42` for a number;
 * `!` alone lists the flagged cues. */
export function searchCues(cues: Cue[], q: string): Cue[] {
  const x = q.trim().toLowerCase();
  if (!x) return cues;
  if (x === '!') return cues.filter((c) => c.f?.length);
  const num = /^#?(\d+)$/.exec(x);
  return cues.filter((c) => (num && c.n === Number(num[1])) || c.t.toLowerCase().includes(x));
}

/** "0:09:55.120". */
export function cueTc(t: number): string {
  const s = Math.max(0, t);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return `${h}:${String(m).padStart(2, '0')}:${sec.toFixed(3).padStart(6, '0')}`;
}

/** The cue list's columns. */
export function cueRow(c: Cue): { n: string; start: string; dur: string; text: string; flag: string } {
  return { n: String(c.n), start: cueTc(c.s), dur: `${(c.e - c.s).toFixed(1)} s`, text: oneLine(c.t) || '(image)', flag: c.m ?? '' };
}

/** A dragged cue's move in seconds: the pixels times seconds per pixel,
 * snapped to the grid (video frames or audio frames) when there is one. */
export function dragDelta(dx: number, spp: number, grid: number): number {
  const d = dx * spp;
  return grid > 0 ? Math.round(d / grid) * grid : d;
}

/** "+1.840 s". */
export const signed = (d: number, places = 3) => `${d < 0 ? '−' : '+'}${Math.abs(d).toFixed(places)} s`;

/** The two-point dialog's summary: one offset and one stretch. */
export function twoPointWords(aNow: number, aAt: number, bNow: number, bAt: number, fps?: number | null): { ok: boolean; text: string; shift: number; scale: number } {
  if (Math.abs(bNow - aNow) < 1) return { ok: false, text: 'Pick two cues at least 1 s apart.', shift: 0, scale: 1 };
  const scale = (bAt - aAt) / (bNow - aNow);
  const shift = aAt - aNow;
  if (!(scale >= 0.9 && scale <= 1.1)) return { ok: false, text: `A stretch of ×${scale.toFixed(5)} — more than 10 %: check the picks.`, shift, scale };
  const rate = fps && Math.abs(scale - 1) > 1e-6 ? ` (≈ ${fps.toFixed(3)} → ${(fps / scale).toFixed(3)} fps)` : '';
  return { ok: true, text: `Shift ${signed(shift, 2)}, stretch ×${scale.toFixed(5)}${rate}.`, shift, scale };
}

/** The toast after an audio edit that moved linked subtitles. */
export function followedWords(subs: { track: string; moved: number; cut: number[] }[] | undefined, audio: string): string | null {
  const moved = (subs ?? []).filter((s) => s.moved > 0 || s.cut.length);
  if (!moved.length) return null;
  const cues = moved.reduce((a, s) => a + s.moved, 0);
  const cut = moved.reduce((a, s) => a + s.cut.length, 0);
  const tracks = moved.length === 1 ? '1 track' : `${moved.length} tracks`;
  const cutW = cut ? ` · ${cut === 1 ? '1 cue' : `${cut} cues`} now cut by the edit` : '';
  return `⛓ Subtitles updated to follow ${audio}: ${tracks} · ${cues === 1 ? '1 cue' : `${cues} cues`} moved${cutW}. Ctrl+Z undoes both.`;
}

/** The lane head's link words. */
export function linkWords(lane: { kind: string; followers?: number; subs?: SubsInfo | null }): string | null {
  if (lane.kind === 'result' && lane.followers) return `⛓ ${lane.followers === 1 ? '1 subtitle track follows' : `${lane.followers} subtitle tracks follow`}`;
  if (lane.kind === 'subtitles' && lane.subs?.follows_name) return `⛓ follows ${shortAudio(lane.subs.follows_name)}`;
  return null;
}

/** "Ukrainian MVO (StudioA)" → "Ukrainian MVO". */
export const shortAudio = (n: string) => n.replace(/\s*\(.*\)\s*$/, '');

/** The sync cascade in the inspector: each step, the one in use ✓. */
export function cascade(method: string | null | undefined): { name: string; label: string; used: boolean }[] {
  const m = method ?? 'auto';
  const steps: [string[], string, string][] = [
    [['follow', 'follow_speech'], 'follow', 'Follow the fitted audio'],
    [['base_subs'], 'base_subs', 'Base subtitles'],
    [['speech'], 'speech', 'Speech'],
    [['manual'], 'manual', 'Manual'],
  ];
  return steps.map(([ms, name, label]) => ({ name, label, used: ms.includes(m) }));
}

/** Method names in words. */
export function methodWords(m: string | null | undefined): string {
  switch (m) {
    case 'follow': return 'follows the fitted audio';
    case 'follow_speech': return 'aligned to the linked audio’s speech, then follows its fit';
    case 'base_subs': return 'aligned to the base subtitles';
    case 'speech': return 'aligned to speech';
    case 'manual': return 'manual offset';
    case 'pass_through': return 'kept as is';
    default: return 'not synced yet';
  }
}

/** The request for a dragged cue (a suggestion until Enter). */
export const moveCueReq = (track: string, n: number, delta: number) => ({ track, action: 'move_cue', cue: n, delta });

/** The cue at time `t` on a lane (the one starting last before `t`). */
export function cueAt(cues: Cue[], t: number): Cue | undefined {
  let best: Cue | undefined;
  for (const c of cues) if (c.s <= t && (!best || c.s >= best.s)) best = c;
  return best;
}
