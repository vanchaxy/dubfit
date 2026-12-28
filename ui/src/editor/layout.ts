// Lane layout: the timeline's lanes (from editor_timeline) grouped per
// track, in the user's order, with collapsed lanes thin; rows with their y
// and height; lane heights set by hand and Fit lanes to window.
// Pure, tested in editor.test.ts and view.test.ts.

import type { Lane } from './model';

export interface Row {
  kind: 'group' | 'lane';
  /** Group: the group id; lane: the lane id. */
  id: string;
  group: string;
  lane?: Lane;
  y: number;
  h: number;
  collapsed: boolean;
}

export const HEIGHTS = { group: 24, collapsed: 24, reference: 76, source: 84, result: 84, kept: 56, subtitles: 44, qc: 30, reencoded: 24 };

export interface LayoutState {
  /** Group ids in the user's order (others follow in timeline order). */
  order: string[];
  /** Collapsed lane or group ids. */
  collapsed: Set<string>;
  /** Lanes the user expanded although collapsed by default. */
  expanded: Set<string>;
}

/** Groups in the timeline's order, then reordered by `order`. */
export function groups(lanes: Lane[], order: string[]): string[] {
  const seen: string[] = [];
  for (const l of lanes) if (!seen.includes(l.group)) seen.push(l.group);
  const first = order.filter((g) => seen.includes(g));
  return [...first, ...seen.filter((g) => !first.includes(g))];
}

export const isCollapsed = (l: Lane, st: LayoutState) => st.collapsed.has(l.id) || (l.collapsed && !st.expanded.has(l.id));

export interface Sizing {
  /** Lane heights set by dragging their bottom edge. */
  heights?: Record<string, number>;
  /** Fit lanes to window: the height the rows may fill (0 = fixed heights). */
  fit?: number;
}

/** The rows to draw. A group with several lanes (a fit) gets a header row.
 * With `fit`, expanded lanes grow to share the free height in proportion
 * to their own heights; they never shrink, and collapsed lanes and group
 * rows keep their 24 px. */
export function rows(lanes: Lane[], st: LayoutState, scale = 1, size: Sizing = {}): Row[] {
  const out = natural(lanes, st, scale, size.heights ?? {});
  const total = totalHeight(out);
  const grow = out.filter((r) => r.kind === 'lane' && !r.collapsed);
  const fit = Math.floor(size.fit ?? 0);
  if (fit <= total || !grow.length) return out;
  const base = grow.reduce((a, r) => a + r.h, 0);
  let extra = fit - total;
  grow.forEach((r, i) => {
    const add = i === grow.length - 1 ? extra : Math.floor(((fit - total) * r.h) / base);
    r.h += add;
    extra -= add;
  });
  let y = 0;
  for (const r of out) {
    r.y = y;
    y += r.h;
  }
  return out;
}

function natural(lanes: Lane[], st: LayoutState, scale: number, heights: Record<string, number>): Row[] {
  const out: Row[] = [];
  let y = 0;
  for (const g of groups(lanes, st.order)) {
    const ls = lanes.filter((l) => l.group === g);
    const multi = ls.length > 1;
    const gc = st.collapsed.has(g);
    if (multi) {
      const h = HEIGHTS.group;
      out.push({ kind: 'group', id: g, group: g, y, h, collapsed: gc });
      y += h;
      if (gc) continue;
    }
    for (const l of ls) {
      const c = isCollapsed(l, st);
      const h = c ? HEIGHTS.collapsed : heights[l.id] ?? Math.round((HEIGHTS[l.kind as keyof typeof HEIGHTS] ?? 56) * scale);
      out.push({ kind: 'lane', id: l.id, group: g, lane: l, y, h, collapsed: c });
      y += h;
    }
  }
  return out;
}

/** Moves group `g` by `delta` places in the order. */
export function move(lanes: Lane[], order: string[], g: string, delta: number): string[] {
  const all = groups(lanes, order);
  const i = all.indexOf(g);
  const j = Math.min(Math.max(i + delta, 0), all.length - 1);
  if (i < 0 || i === j) return all;
  all.splice(i, 1);
  all.splice(j, 0, g);
  return all;
}

export const totalHeight = (rs: Row[]) => rs.reduce((a, r) => Math.max(a, r.y + r.h), 0);
