// A menu or popover anchored to the button that opened it: it
// opens under the button (`anchorPos`), stays in the window, and closes
// with Esc or a click outside it and its button.

import type { ComponentChildren } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { anchorPos } from '../anchor';

export function Anchored({ anchor, onClose, children, cls = 'menu', role = 'menu', label, align = 'start' }: {
  anchor: HTMLElement | null; onClose: () => void; children: ComponentChildren; cls?: string; role?: 'menu' | 'dialog'; label?: string; align?: 'start' | 'end';
}) {
  const box = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null);
  useLayoutEffect(() => {
    const place = () => {
      const el = box.current;
      if (!el || !anchor) return;
      const r = anchor.getBoundingClientRect();
      setPos(anchorPos(r, { w: el.offsetWidth, h: el.scrollHeight }, { w: window.innerWidth, h: window.innerHeight }, align));
    };
    place();
    window.addEventListener('resize', place);
    return () => window.removeEventListener('resize', place);
  }, [anchor]);
  useEffect(() => {
    const down = (e: MouseEvent) => {
      const t = e.target as Node;
      if (box.current?.contains(t) || anchor?.contains(t)) return;
      onClose();
    };
    // Esc closes it first, before the screen's keys see it.
    const key = (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); onClose(); } };
    window.addEventListener('mousedown', down, true);
    window.addEventListener('keydown', key, true);
    return () => { window.removeEventListener('mousedown', down, true); window.removeEventListener('keydown', key, true); };
  }, [anchor, onClose]);
  return (
    <div ref={box} class={cls} role={role} aria-label={label} style={pos ? { left: `${pos.left}px`, top: `${pos.top}px`, maxHeight: `${pos.maxHeight}px`, overflow: 'auto', marginTop: 0 } : { visibility: 'hidden', left: 0, top: 0 }}>
      {children}
    </div>
  );
}
