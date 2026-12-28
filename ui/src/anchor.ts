// Where a menu or popover opens (next to what opened
// it): under its button, its left edge on the button's (or its right edge on
// the button's for `end`), kept inside the window, above the button when
// there is no room below. Pure, tested in anchor.test.ts.

export interface Rect { left: number; top: number; right: number; bottom: number }

export function anchorPos(btn: Rect, size: { w: number; h: number }, win: { w: number; h: number }, align: 'start' | 'end' = 'start', gap = 4, margin = 8): { left: number; top: number; maxHeight: number } {
  const want = align === 'end' ? btn.right - size.w : btn.left;
  const left = Math.max(margin, Math.min(want, win.w - size.w - margin));
  const below = win.h - btn.bottom - gap - margin;
  const above = btn.top - gap - margin;
  if (size.h <= below || below >= above) return { left, top: btn.bottom + gap, maxHeight: Math.max(80, below) };
  const h = Math.min(size.h, above);
  return { left, top: btn.top - gap - h, maxHeight: Math.max(80, above) };
}
