// A cue's text edited in place: the keys of the text
// box, the `subtitle_edit` request, the edited mark and its words. Pure:
// tested in cuetext.test.ts. The core keeps the cue's tags around the
// words; the user types only what a viewer reads.

import { oneLine } from './subwords';

/** Where a cue's text is being edited. */
export type CueTextPlace = 'table' | 'list' | 'inspector';

/** What a key does in the text box: Enter saves, Shift+Enter is a new
 * line (the box's own), Esc cancels; anything else is typing. */
export function cueTextKey(e: { key: string; shiftKey?: boolean; isComposing?: boolean }): 'save' | 'newline' | 'cancel' | null {
  if (e.isComposing) return null;
  if (e.key === 'Escape') return 'cancel';
  if (e.key === 'Enter') return e.shiftKey ? 'newline' : 'save';
  return null;
}

/** The text as the core reads it: line ends as `\n`, each line trimmed,
 * the whole trimmed. */
export function normalizeCueText(t: string): string {
  return t.replace(/\r\n?/g, '\n').split('\n').map((l) => l.trim()).join('\n').trim();
}

/** The `subtitle_edit` request that gives cue `n` the typed text: nothing
 * when it reads as it does now, a reason in words when it can't be. */
export function cueTextReq(track: string, n: number, now: string, typed: string): { req?: Record<string, unknown>; why?: string } {
  const t = normalizeCueText(typed);
  if (!t) return { why: 'A cue needs some text — to leave it out of the release, drop the cue instead' };
  if (/[{}]/.test(t)) return { why: 'Braces start style tags — type only the words; the cue’s own tags stay where they are' };
  if (t === normalizeCueText(now)) return {};
  return { req: { track, action: 'text', cue: n, text: t } };
}

/** "Back to the original" for one cue. */
export const originalReq = (track: string, n: number) => ({ track, action: 'original', cue: n });

/** The mark of an edited cue (`o`: its original text). */
export const editedMark = (c: { o?: string | null }) => (c.o != null ? '✎' : '');

/** "Was: …" for an edited cue, on one line; empty when not edited. */
export const wasWords = (c: { o?: string | null }) => (c.o != null ? `Was: ${oneLine(c.o) || '(empty)'}` : '');

/** The line under the text box about the cue's tags. */
export function tagsNote(tags?: number): string {
  if (!tags) return '';
  return tags === 1
    ? 'Tags kept: 1 — its style tag stays where it is; type only the words'
    : `Tags kept: ${tags} — its style tags stay where they are; type only the words`;
}

/** The toast after a save. */
export function savedWords(r: { label?: string; unchanged?: boolean; edited?: boolean }): string {
  if (r.unchanged) return 'Nothing changed';
  return `${r.label ?? (r.edited ? 'Cue text edited' : 'Cue text back to the original')}. Ctrl+Z undoes it.`;
}

/** Rows for the text box: the cue's lines, 2 to 6. */
export const boxRows = (t: string) => Math.max(2, Math.min(6, t.split('\n').length + 1));

/** Where F2 edits the selected cue: the open bottom tab when it shows the
 * cue (the table when its track is a column, the cue list), else the
 * inspector. */
export function f2Place(bottom: string | null | undefined, laneInTable: boolean): CueTextPlace {
  if (bottom === 'subs' && laneInTable) return 'table';
  if (bottom === 'cues') return 'list';
  return 'inspector';
}
