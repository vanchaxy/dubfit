// Subtitles in the editor: actions. Every hand edit is
// previewed first (`subtitle_edit` with `preview`: the moved cues drawn
// dashed as suggestions); Enter applies it as one history node, Esc drops
// it; Ctrl+Z undoes it like any other change.

import { call, CallError } from '../bridge';
import { refresh as refreshApp, toast } from '../actions';
import { ed, load, seek, setEd, setView } from './state';
import { zoomTo } from './timemap';
import { type Cue, type SubDialogKind, type SubPreview, type SubsUi } from './subwords';
import { cueTextReq, originalReq, savedWords, type CueTextPlace } from './cuetext';
import { deleteReq, deletedWords, restoreReq } from './cuedelete';

const setSubs = (p: Partial<SubsUi>) => setEd((s) => ({ subs: { ...s.subs, ...p } }));

async function safe<T>(f: () => Promise<T>): Promise<T | undefined> {
  try {
    return await f();
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
    return undefined;
  }
}

/** The subtitle lane with this id (`subs:<track>`). */
export const subsLane = (id: string) => ed().tl?.lanes.find((l) => l.id === id && l.kind === 'subtitles');
/** The track of a subtitle lane. */
export const trackOf = (laneId: string) => laneId.replace(/^subs:/, '');

/** The selected subtitle lane: the selected cue's, the selection's, else the first. */
export function currentSubsLane(): string | undefined {
  const s = ed();
  const lanes = s.tl?.lanes.filter((l) => l.kind === 'subtitles') ?? [];
  return s.subs.cue?.lane ?? lanes.find((l) => l.id === s.sel?.lane)?.id ?? lanes[0]?.id;
}

export function selectCue(lane: string, n: number | null, jump = false) {
  setSubs({ cue: n === null ? null : { lane, n, at: ed().bottom } });
  if (n === null || !jump) return;
  const c = subsLane(lane)?.cues?.find((x) => x.n === n);
  if (!c) return;
  const v = ed().view;
  const span = v.width * v.spp;
  if (c.s < v.start || c.e > v.start + span) setView(zoomTo(v, c.s - 2, c.e + 2, ed().tl?.duration_secs ?? 1, 0.4));
  seek(c.s);
}

export const setCueQuery = (q: string) => setSubs({ query: q });

/** Shows what a hand edit would do (dashed suggestions on the lane). */
export async function previewSubEdit(lane: string, req: Record<string, unknown>) {
  const track = trackOf(lane);
  const r = await safe(() => call<any>('subtitle_edit', { ...req, track, preview: true }));
  if (!r) return false;
  const p: SubPreview = { track, req: { ...req, track }, label: r.label, moved: r.moved, flags: r.flags ?? {}, rows: r.rows ?? [] };
  setSubs({ preview: p });
  return true;
}

/** Applies the previewed edit (one history node). */
export async function applySubEdit() {
  const p = ed().subs.preview;
  if (!p) return;
  const r = await safe(() => call<any>('subtitle_edit', { ...p.req, preview: false }));
  setSubs({ preview: null });
  if (!r) return;
  const f = r.flags ?? {};
  const more = [f.cut && `${f.cut} cut`, f.overlap && `${f.overlap} overlapping`, f.order && `${f.order} out of order`].filter(Boolean);
  toast(`${r.label} — ${r.moved === 1 ? '1 cue moved' : `${r.moved} cues moved`}${more.length ? ` · to check: ${more.join(', ')}` : ''}. Ctrl+Z undoes it.`);
  await load();
  await refreshApp();
}

export const cancelSubEdit = () => setSubs({ preview: null });

/** Removes a track's hand edits (one node). */
export async function clearSubEdits(lane: string) {
  const r = await safe(() => call<any>('subtitle_edit', { track: trackOf(lane), action: 'clear' }));
  if (r?.label) toast(`${r.label}. Ctrl+Z brings them back.`);
  await load();
}

/** Links a subtitle track to a fitted audio track (`null`: back to the
 * cascade). With `speech`, aligns the cues to that audio's speech first
 * (a job: whisper). */
export async function linkSubs(lane: string, fit: string | null, speech = false) {
  const track = trackOf(lane);
  if (speech && fit) {
    const j = await safe(() => call<any>('subsync_run', { track, method: 'follow_speech', reference: fit }));
    if (j) toast('Aligning the subtitles to the linked audio’s speech (Tasks drawer) — they follow its fit when done.');
  } else {
    const r = await safe(() => call<any>('subsync_set', { track, method: fit ? 'follow' : 'auto', reference: fit ?? undefined }));
    if (!r) return;
    toast(fit ? 'Linked: the subtitles now follow every edit of that audio.' : 'Unlinked: the subtitles use the sync cascade again.');
  }
  await load();
  await refreshApp();
}

export function openSubDialog(kind: SubDialogKind, lane?: string) {
  const l = lane ?? currentSubsLane();
  if (!l) return toast('No subtitle tracks in this project. Add .srt, .ass, .sup or .mks files on Sources.', true);
  const s = ed();
  const cues = subsLane(l)?.cues ?? [];
  const values: Record<string, any> =
    kind === 'shift' ? { delta: 0, scope: s.sel ? 'range' : 'all', from: s.sel?.a, to: s.sel?.b }
    : kind === 'section' ? { delta: 0, from: s.sel?.a ?? s.player.pos, to: s.sel?.b ?? s.player.pos + 60 }
    : kind === 'two_point' ? twoPointStart(cues)
    : {};
  setSubs({ dialog: { kind, lane: l, values } });
}

/** Two-point defaults: the first and last cue with text, at their times. */
function twoPointStart(cues: Cue[]): Record<string, any> {
  const withText = cues.filter((c) => c.t);
  const a = withText[0] ?? cues[0];
  const b = withText[withText.length - 1] ?? cues[cues.length - 1];
  return { a: a?.n, a_at: a?.s, b: b?.n, b_at: b?.s };
}

export const closeSubDialog = () => setSubs({ dialog: null });
export const setSubDialogValues = (v: Record<string, any>) => setEd((s) => (s.subs.dialog ? { subs: { ...s.subs, dialog: { ...s.subs.dialog, values: { ...s.subs.dialog.values, ...v } } } } : {}));

/** The request a subtitle dialog makes. */
export function dialogReq(d: NonNullable<SubsUi['dialog']>): Record<string, unknown> | null {
  const v = d.values;
  const num = (x: any) => (x === '' || x === undefined || x === null || Number.isNaN(Number(x)) ? undefined : Number(x));
  switch (d.kind) {
    case 'shift':
      return v.scope === 'range' && num(v.from) !== undefined && num(v.to) !== undefined
        ? { action: 'shift', delta: num(v.delta) ?? 0, from: num(v.from), to: num(v.to) }
        : { action: 'shift', delta: num(v.delta) ?? 0 };
    case 'section':
      return { action: 'section', delta: num(v.delta) ?? 0, from: num(v.from), to: num(v.to) };
    case 'two_point':
      return { action: 'two_point', a_cue: num(v.a), a_at: num(v.a_at), b_cue: num(v.b), b_at: num(v.b_at) };
    default:
      return null;
  }
}

/** Dialog → preview on the timeline (the confirm state). */
export async function previewDialog() {
  const d = ed().subs.dialog;
  if (!d) return;
  const req = dialogReq(d);
  if (!req) return;
  if (await previewSubEdit(d.lane, req)) closeSubDialog();
}

// ------------------------------------------------------- a cue's text

/** Opens the text box of cue `n` in the table, the cue list or
 * the inspector; the cue is selected too. */
export function openCueText(lane: string, n: number, where: CueTextPlace) {
  setSubs({ cue: { lane, n, at: ed().bottom }, editing: { lane, n, where } });
}

export const closeCueText = () => setSubs({ editing: null });

/** Saves the typed text of cue `n` (one history node). Returns false and
 * says why when it can't be sent (the box stays open). */
export async function saveCueText(lane: string, n: number, now: string, typed: string): Promise<boolean> {
  const r = cueTextReq(trackOf(lane), n, now, typed);
  if (r.why) {
    toast(r.why, true);
    return false;
  }
  closeCueText();
  if (!r.req) return true;
  const out = await safe(() => call<any>('subtitle_edit', r.req!));
  if (!out) return false;
  toast(savedWords(out));
  await load();
  await refreshApp();
  return true;
}

/** Back to the original text of cue `n` (one history node). */
export async function originalCueText(lane: string, n: number) {
  const out = await safe(() => call<any>('subtitle_edit', originalReq(trackOf(lane), n)));
  if (!out) return;
  toast(savedWords(out));
  await load();
  await refreshApp();
}

// ------------------------------------------------------- deleting cues

/** Deletes cues `ns` of a lane's track: one history node, kept
 * by cue so a re-sync keeps it. The selection moves to the next cue. */
export async function deleteCues(lane: string, ns: number[]) {
  const req = deleteReq(trackOf(lane), ns);
  if (!req) return;
  const out = await safe(() => call<any>('subtitle_edit', req));
  if (!out) return;
  toast(deletedWords(out));
  const cues = subsLane(lane)?.cues ?? [];
  const next = cues.find((c) => c.n > Math.max(...ns) && !ns.includes(c.n));
  closeCueText();
  setSubs({ cue: next ? { lane, n: next.n, at: ed().bottom } : null });
  await load();
  await refreshApp();
}

/** Brings deleted cues back (one node). */
export async function restoreCues(lane: string, ns: number[]) {
  const req = restoreReq(trackOf(lane), ns);
  if (!req) return;
  const out = await safe(() => call<any>('subtitle_edit', req));
  if (!out) return;
  toast(deletedWords(out));
  await load();
  await refreshApp();
}
