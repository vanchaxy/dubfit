// Deleting a subtitle cue: the
// requests, the Delete key, the words of the toast and of a deleted row.
// Pure: tested in cuedelete.test.ts. The core keeps a deletion by cue, so a
// re-sync keeps it; one deletion (one or several cues) is one history node.

import { oneLine } from './subwords';

/** A deleted cue as the lane lists it: where it would be, its text. */
export interface DeletedCue { n: number; s?: number | null; e?: number | null; t: string }

/** The request that deletes cues `ns` of a track (one node). */
export function deleteReq(track: string, ns: number[]): Record<string, unknown> | null {
  const u = [...new Set(ns)].filter((n) => Number.isInteger(n) && n > 0).sort((a, b) => a - b);
  if (!u.length) return null;
  return u.length === 1 ? { track, action: 'delete', cue: u[0] } : { track, action: 'delete', cues: u };
}

/** The request that brings deleted cues back. */
export function restoreReq(track: string, ns: number[]): Record<string, unknown> | null {
  const u = [...new Set(ns)].sort((a, b) => a - b);
  if (!u.length) return null;
  return u.length === 1 ? { track, action: 'restore', cue: u[0] } : { track, action: 'restore', cues: u };
}

/** Whether a key deletes the selected cue(s): Delete, not inside a text
 * box, no modifier. */
export function isDeleteKey(e: { key: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean; target?: unknown }): boolean {
  if (e.key !== 'Delete' || e.ctrlKey || e.metaKey || e.altKey) return false;
  const t = e.target as { tagName?: string; isContentEditable?: boolean } | null | undefined;
  const tag = t?.tagName?.toLowerCase();
  return !(tag === 'input' || tag === 'textarea' || tag === 'select' || t?.isContentEditable);
}

/** The toast after a delete or restore. */
export function deletedWords(r: { label?: string; action?: string }): string {
  const what = r.label ?? (r.action === 'restore' ? 'Restored' : 'Deleted');
  return r.action === 'restore'
    ? `${what}. Ctrl+Z undoes it.`
    : `${what} — left out of the release; kept after a re-sync. Ctrl+Z or Restore brings it back.`;
}

/** A deleted cue's row in the cue list: struck text and a note. */
export function deletedRow(c: DeletedCue): { n: string; text: string; note: string } {
  return { n: String(c.n), text: oneLine(c.t) || '(image)', note: 'deleted — not in the release' };
}

/** The cue list's count words: "· 2 deleted". */
export const deletedCount = (n?: number) => (n ? ` · ${n} deleted` : '');
