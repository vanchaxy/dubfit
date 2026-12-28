// The video under the page: the native video window sits below
// the webview, whose default background is transparent. The page paints
// everywhere except over the video: every ancestor of the video box that
// paints a background colour gets that colour as four bands around the
// video rectangle instead, so the video shows through the hole while
// menus, dialogs and the timecode (drawn by later elements) stay above it.

export interface Box { x: number; y: number; w: number; h: number }

/** The background of an element of box `el` painted in `color` around the
 * hole `hole` (both in page pixels), as CSS properties; null when the hole
 * misses the element (it keeps its own background). */
export function holeBackground(color: string, el: Box, hole: Box): Record<string, string> | null {
  const x0 = Math.max(hole.x, el.x) - el.x;
  const y0 = Math.max(hole.y, el.y) - el.y;
  const x1 = Math.min(hole.x + hole.w, el.x + el.w) - el.x;
  const y1 = Math.min(hole.y + hole.h, el.y + el.h) - el.y;
  if (x1 <= x0 || y1 <= y0) return null;
  const px = (v: number) => `${Math.round(v * 100) / 100}px`;
  const band = `linear-gradient(${color}, ${color})`;
  // Top, bottom (full width); left, right (the hole's height).
  const bands: [number, number, number, number][] = [
    [0, 0, el.w, y0],
    [0, y1, el.w, el.h - y1],
    [0, y0, x0, y1 - y0],
    [x1, y0, el.w - x1, y1 - y0],
  ];
  return {
    'background-color': 'transparent',
    'background-image': bands.map(() => band).join(', '),
    'background-size': bands.map((b) => `${px(b[2])} ${px(b[3])}`).join(', '),
    'background-position': bands.map((b) => `${px(b[0])} ${px(b[1])}`).join(', '),
    'background-repeat': 'no-repeat',
  };
}

const PROPS = ['background-color', 'background-image', 'background-size', 'background-position', 'background-repeat'];
const saved = new Map<HTMLElement, Record<string, string>>();

const isClear = (c: string) => !c || c === 'transparent' || /rgba\([^)]*,\s*0\)$/.test(c);

/** Opens (or closes, with null) the hole for the video box `el` at `r`. */
export function setHole(el: HTMLElement | null, r: DOMRect | null) {
  for (const [e, v] of saved) for (const p of PROPS) e.style.setProperty(p, v[p] ?? '');
  saved.clear();
  if (!el || !r || r.width <= 0 || r.height <= 0) {
    document.documentElement.classList.remove('video-under');
    return;
  }
  document.documentElement.classList.add('video-under');
  const hole: Box = { x: r.x, y: r.y, w: r.width, h: r.height };
  for (let e: HTMLElement | null = el; e; e = e.parentElement) {
    const cs = getComputedStyle(e);
    if (e !== el && isClear(cs.backgroundColor)) continue;
    const b = e.getBoundingClientRect();
    const box = e === document.documentElement || e === document.body ? { x: 0, y: 0, w: Math.max(b.width, innerWidth), h: Math.max(b.height, innerHeight) } : { x: b.x, y: b.y, w: b.width, h: b.height };
    const bg = e === el ? null : holeBackground(cs.backgroundColor, box, hole);
    saved.set(e, Object.fromEntries(PROPS.map((p) => [p, e.style.getPropertyValue(p)])));
    if (e === el) {
      e.style.setProperty('background-color', 'transparent');
      e.style.setProperty('background-image', 'none');
    } else if (bg) for (const [p, v] of Object.entries(bg)) e.style.setProperty(p, v);
  }
}
