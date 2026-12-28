// The Check toolbar's edit tools: names,
// keys, what each does, and its state on the selection — off without one
// (Marker never), its cost from `edit_preview` or why it can't.
// Pure, tested in tools.test.ts.

export const EDIT_BUTTONS: { id: string; name: string; key: string; tip: string; range: boolean }[] = [
  { id: 'delete', name: 'Delete', key: 'delete', tip: 'Cut the dub here; what follows moves up. Only where the base has nothing to cover.', range: true },
  { id: 'silence', name: 'Silence', key: 'silence', tip: 'Codec silence frames — no re-encode on the frame grid', range: true },
  { id: 'fill', name: 'From base', key: 'fill', tip: 'The base audio here, level-matched (a fill)', range: true },
  { id: 'mute', name: 'Base bed', key: 'mute', tip: 'Mute the dub; the base’s bed plays, level-matched', range: true },
  { id: 'restore', name: 'As delivered', key: 'restore', tip: 'Remove every change here: the dub plays as it came (cuts stay)', range: true },
  { id: 'speed', name: 'Speed…', key: 'speed', tip: 'Speed or tempo for this stretch', range: true },
  { id: 'move', name: 'Move…', key: 'move', tip: 'Slide the dub inside its section by frames or samples', range: false },
  { id: 'split', name: 'Split', key: 'split', tip: 'Split the section at the playhead', range: false },
  { id: 'marker', name: 'Marker', key: 'marker', tip: 'A note at the playhead (you or Claude); chapters are added on the ruler (Ctrl+M)', range: false },
];

/** A tool's state on the selection: off without one (Marker never), its cost words or why not. */
export function toolState(id: string, hasSel: boolean, p?: { allowed: boolean; cost?: string; reason?: string }): { off: boolean; cost: string; why: string } {
  if (id === 'marker') return { off: false, cost: '', why: '' };
  if (!hasSel) return { off: true, cost: '', why: 'Select a range on a lane first' };
  if (!p) return { off: false, cost: '', why: '' };
  if (!p.allowed) return { off: false, cost: id === 'delete' ? 'not over picture' : '×', why: p.reason ?? '' };
  return { off: false, cost: p.cost === '+0 s' ? '0 s' : p.cost ?? '', why: '' };
}

/** The bottom panel's tabs. */
export type BottomTab = 'text' | 'subs' | 'match' | 'cues';

/** A tab key: C opens the Cues tab, again closes the panel. */
export function tabKey(cur: BottomTab | null, tab: BottomTab): BottomTab | null {
  return cur === tab ? null : tab;
}
