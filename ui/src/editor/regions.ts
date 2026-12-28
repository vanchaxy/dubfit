// Decision states of regions (the design system's Region): the
// look (class, glyph, words) of each state and the transitions the editor
// offers. Pure, tested in regions.test.ts.

export type DState = 'suggested' | 'needs' | 'confirmed' | 'changed' | 'rejected';
export type Action = 'confirm' | 'reject' | 'edit' | 'reset';

/** Each state has a text cue, never colour only. */
export const LOOK: Record<DState, { cls: string; glyph: string; word: string }> = {
  suggested: { cls: 'df-region--suggested', glyph: '', word: 'suggested' },
  needs: { cls: 'df-region--needs', glyph: '?', word: 'needs a decision' },
  confirmed: { cls: 'df-region--confirmed', glyph: '✓', word: 'confirmed' },
  changed: { cls: 'df-region--changed', glyph: '✎', word: 'changed' },
  rejected: { cls: 'df-region--rejected', glyph: '×', word: 'rejected' },
};

/** The state after an action (`null` = not allowed from this state). */
export function next(s: DState, a: Action): DState | null {
  switch (a) {
    case 'confirm':
      return s === 'rejected' ? null : 'confirmed';
    case 'reject':
      return s === 'rejected' ? null : 'rejected';
    case 'edit':
      return s === 'rejected' ? null : 'changed';
    case 'reset':
      return s === 'confirmed' || s === 'rejected' ? 'suggested' : null;
  }
}

/** Still to check: "Next to check" walks these. */
export const isOpen = (s?: string | null) => s === 'suggested' || s === 'needs';

/** The decision_set state for an action. */
export const wire = (a: Action): string | null => (a === 'confirm' ? 'confirmed' : a === 'reject' ? 'rejected' : a === 'reset' ? 'suggested' : null);

/** Region kind → its design-system class. */
export function kindClass(kind: string): string {
  switch (kind) {
    case 'cut': return 'df-region--cut';
    case 'fill': return 'df-region--fill';
    case 'mute': return 'df-region--mute';
    case 'speed': return 'df-region--speed';
    case 'reencoded': return 'df-region--reencode';
    case 'silence': return 'df-region--silence';
    case 'review': case 'sync': return 'df-region--review';
    case 'ad': return 'df-region--ad';
    case 'sub_ad': return 'df-region--cut';
    default: return '';
  }
}

/** The accessible name: "Cut, suggested, 0:10:01.200 to 0:10:31.200, cut 30.0 s — channel promo". */
export function ariaName(kind: string, state: string | undefined, a: string, b: string, label: string): string {
  const k = kind.charAt(0).toUpperCase() + kind.slice(1);
  const w = state ? LOOK[state as DState]?.word ?? state : '';
  return [k, w, `${a} to ${b}`, label].filter(Boolean).join(', ');
}

/** "Not this" words per kind. */
export function rejectWords(kind: string, review?: boolean): string {
  if (review) return 'Not this';
  switch (kind) {
    case 'mute': return 'Not a promo — keep the dub';
    case 'fill': return 'Keep the dub here';
    case 'silence': return 'Keep the dub here';
    case 'speed': return 'Normal speed';
    case 'cut': return 'Remove this cut';
    default: return 'Not this';
  }
}
