// Keyboard shortcuts: one table for the sheet, the
// tooltips and the key handlers. Single-key shortcuts can be rebound; the
// user's keys are kept in the app's storage and mapped back to the default
// key before a handler sees them, so handlers keep testing the defaults.

export interface Shortcut {
  id: string;
  group: 'Play' | 'Check' | 'Edit' | 'Subtitles' | 'View' | 'Everywhere';
  label: string;
  /** The default key (`KeyboardEvent.key`, lower case for letters). */
  key: string;
  /** Shown instead of the key (`Space`, `Ctrl+Z`). */
  show?: string;
  /** Ctrl shortcuts, arrows and Enter/Backspace/Space are fixed. */
  fixed?: boolean;
}

export const SHORTCUTS: Shortcut[] = [
  { id: 'play', group: 'Play', label: 'Play / pause — with a selection: the selection with 2 s around it', key: ' ', show: 'Space', fixed: true },
  { id: 'play_sel', group: 'Play', label: 'Play the selection with 2 s around it', key: 'Shift+Space', fixed: true },
  { id: 'loop', group: 'Play', label: 'Loop the selection', key: 'l' },
  { id: 'together', group: 'Play', label: 'Together: the dub and its base at once — one voice over the original = in sync, an echo = not', key: 'e' },
  { id: 'split_listen', group: 'Play', label: 'Together, split: the base in the left ear, the dub in the right — one centred voice = in sync, a flam between the ears = an offset', key: 'Shift+E', fixed: true },
  { id: 'ab', group: 'Play', label: 'A/B: the result ⇄ the dub as delivered (or the base) at the same moment; with an option preview: applied ⇄ preview', key: 'a' },
  { id: 'frame_step', group: 'Play', label: 'One video frame back / forward (on the frame\'s own timestamp)', key: ', .', fixed: true },
  { id: 'next', group: 'Check', label: 'Next open moment (Shift: previous)', key: 'n' },
  { id: 'open', group: 'Check', label: 'Open the selected moment: zoom to it with 2 s around, its dubs only', key: 'Enter', fixed: true },
  { id: 'confirm', group: 'Check', label: 'Confirm the decision in the dubs ticked in “Do it in”', key: 'Enter', fixed: true },
  { id: 'reject', group: 'Check', label: 'Not this (unmark or reject)', key: 'Backspace', show: '⌫', fixed: true },
  { id: 'revert', group: 'Check', label: 'Revert an option preview (picking an option only previews it; Enter confirms)', key: 'Escape', show: 'Esc', fixed: true },
  { id: 'lane_dub', group: 'Check', label: 'In the lane heads: the next / previous dub, same time and selection', key: '↑ ↓', fixed: true },
  { id: 'delete', group: 'Edit', label: 'Delete: cut the dub here; what follows moves up', key: 'x' },
  { id: 'silence', group: 'Edit', label: 'Silence: codec silence frames — no re-encode on the frame grid', key: 'g' },
  { id: 'fill', group: 'Edit', label: 'From base: the base audio here, level-matched (a fill)', key: 'f' },
  { id: 'mute', group: 'Edit', label: 'Base bed: mute the dub; the base’s bed plays, level-matched', key: 'u' },
  { id: 'restore', group: 'Edit', label: 'As delivered: remove every change here — the dub plays as it came', key: 'k' },
  { id: 'speed', group: 'Edit', label: 'Speed…: speed or tempo for this stretch', key: 't' },
  { id: 'move', group: 'Edit', label: 'Move…: slide the dub inside its section by frames or samples', key: 'm' },
  { id: 'split', group: 'Edit', label: 'Split the section at the playhead', key: 's' },
  { id: 'marker', group: 'Edit', label: 'Marker: a note at the playhead (you or Claude)', key: 'b' },
  { id: 'chapter', group: 'Edit', label: 'Chapter at the playhead (snapped to the first frame of a scene, else an I-frame; drag its mark on the ruler to move it; a selected mark shows its frames under the video)', key: 'Ctrl+M', fixed: true },
  { id: 'chapter_rename', group: 'Edit', label: 'Rename the selected chapter (or the one at the playhead)', key: 'F2', fixed: true },
  { id: 'nudge', group: 'Edit', label: 'Move the selection\'s end one audio frame, Shift: its start; no selection: the playhead (Alt: one sample)', key: '← →', fixed: true },
  { id: 'nudgeBoundary', group: 'Edit', label: 'Move the selected boundary or region start one audio frame (Shift: 10, Alt: one sample)', key: 'Ctrl+← →', fixed: true },
  { id: 'sub_shift', group: 'Subtitles', label: 'Shift all cues or the selected range…', key: 'h' },
  { id: 'sub_two_point', group: 'Subtitles', label: 'Two-point sync… (unless a decision is selected: then 1–9 pick its options)', key: '2' },
  { id: 'cue_list', group: 'Subtitles', label: 'The Cues tab under the lanes (search, click jumps)', key: 'c' },
  { id: 'cue_text', group: 'Subtitles', label: 'Edit the selected cue’s text in place (Enter saves, Shift+Enter new line, Esc cancels); with no cue selected F2 renames a chapter', key: 'F2', fixed: true },
  { id: 'cue_drag', group: 'Subtitles', label: 'Drag a cue to move it; Enter applies the suggestion, Esc reverts', key: 'drag', fixed: true },
  { id: 'zoom_in', group: 'View', label: 'Zoom in', key: '+' },
  { id: 'zoom_out', group: 'View', label: 'Zoom out', key: '-', show: '−' },
  { id: 'zoom_sel', group: 'View', label: 'Fit the selection', key: 'z' },
  { id: 'zoom_fit', group: 'View', label: 'The whole episode', key: '0' },
  { id: 'fit_lanes', group: 'View', label: "Fit lanes to window (lanes share the timeline's height)", key: 'Shift+F', fixed: true },
  { id: 'lane_zoom', group: 'View', label: "A lane's vertical zoom ×1–×32 (over its header; double-click the slider resets)", key: 'Ctrl+wheel', fixed: true },
  { id: 'lane_height', group: 'View', label: 'Resize a lane (or drag its bottom edge)', key: 'Alt+wheel', fixed: true },
  { id: 'home', group: 'View', label: 'Start / end', key: 'Home End', fixed: true },
  { id: 'goto', group: 'View', label: 'Go to time: type a time in any unit; Enter moves the playhead (snapped to the grid, Alt+Enter exact)', key: 'Ctrl+G', fixed: true },
  { id: 'undo', group: 'Everywhere', label: 'Undo / redo (an edit in several dubs is one step)', key: 'Ctrl+Z', show: 'Ctrl+Z · Ctrl+Shift+Z', fixed: true },
  { id: 'steps', group: 'Everywhere', label: 'Go to step 1–6', key: 'Ctrl+1…6', fixed: true },
  { id: 'drawer_close', group: 'Everywhere', label: 'Close the open drawer or popover', key: 'Esc', fixed: true },
  { id: 'details', group: 'Everywhere', label: 'Details panel', key: 'Ctrl+D', fixed: true },
  { id: 'sheet', group: 'Everywhere', label: 'This shortcut sheet', key: '?', fixed: true },
];

const STORE = 'df.keys';

function load(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(STORE) ?? '{}') ?? {};
  } catch {
    return {};
  }
}

let user: Record<string, string> = typeof localStorage === 'undefined' ? {} : load();
const subs = new Set<() => void>();

/** Replaces the user's map (tests, reset). */
export function setUserKeys(m: Record<string, string>) {
  user = { ...m };
  try {
    localStorage.setItem(STORE, JSON.stringify(user));
  } catch {
    /* storage unavailable: kept for this session */
  }
  subs.forEach((f) => f());
}

export function onKeysChange(f: () => void): () => void {
  subs.add(f);
  return () => subs.delete(f);
}

export function byId(id: string): Shortcut | undefined {
  return SHORTCUTS.find((s) => s.id === id);
}

/** The key in force for a shortcut. */
export function keyOf(id: string): string {
  const s = byId(id);
  if (!s) return '';
  return (!s.fixed && user[id]) || s.key;
}

/** How a key reads on the sheet and in tooltips. */
export function showKey(id: string): string {
  const s = byId(id);
  if (!s) return '';
  const k = keyOf(id);
  if (k === s.key && s.show) return s.show;
  if (k === ' ') return 'Space';
  return k.length === 1 ? k.toUpperCase() : k;
}

/** Why a key can't be used for `id`, or null. */
export function conflict(id: string, key: string): string | null {
  const k = key.length === 1 ? key.toLowerCase() : key;
  if (k.length !== 1 || /\s/.test(k) || k === '?') return 'Use a single letter, digit or symbol key.';
  const other = SHORTCUTS.find((s) => s.id !== id && keyOf(s.id) === k && s.key.length === 1);
  return other ? `${k.toUpperCase()} is already “${other.label}”.` : null;
}

/** Rebinds `id` to `key` (null = back to the default). */
export function rebind(id: string, key: string | null) {
  const m = { ...user };
  const s = byId(id);
  if (!s || s.fixed) return;
  if (key === null || key.toLowerCase() === s.key) delete m[id];
  else m[id] = key.toLowerCase();
  setUserKeys(m);
}

/** The pressed key as the handlers know it: a rebound key → its default;
 * a default key whose shortcut moved elsewhere → '' (ignored). Letters come
 * back in lower case unless Shift is part of the shortcut (N / Shift+N). */
export function canonical(key: string): string {
  if (key.length !== 1) return key;
  const k = key.toLowerCase();
  const mine = SHORTCUTS.find((s) => !s.fixed && user[s.id] === k);
  if (mine) return key === k ? mine.key : mine.key.toUpperCase();
  const moved = SHORTCUTS.find((s) => !s.fixed && s.key === k && user[s.id] && user[s.id] !== k);
  if (moved) return '';
  return key;
}

/** A field with its own text undo; a checkbox, radio, range or list has
 * none, so Ctrl+Z there is the app's Undo (else a cut could not be undone
 * with focus on the inspector's ticks). */
export function ownsUndo(t: EventTarget | { tagName: string; type?: string; isContentEditable?: boolean } | null): boolean {
  const e = t as (HTMLElement & { type?: string }) | null;
  if (!e) return false;
  if (e.tagName === 'TEXTAREA' || e.isContentEditable) return true;
  if (e.tagName !== 'INPUT') return false;
  return !['checkbox', 'radio', 'range', 'button', 'submit', 'reset', 'color', 'file'].includes((e as HTMLInputElement).type);
}
