// The one time field and the selection bar built from it. The logic is in
// timefield.ts; this is the field: ◂ / ▸ (Shift ×10), the wheel over a
// digit, the unit switch, Enter applies (snapped to the field's grid when
// it has one, with the words under the field; Alt+Enter keeps it exact),
// Esc reverts, leaving applies, a refused value shows its reason under the
// field.

import type { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { redo, undo } from '../actions';
import { available, format, loadUnit, offsetWords, onUnit, parse, placeValue, saveUnit, snapTyped, step, UNIT_LONG, UNIT_SHORT, UNIT_WORD, UNITS, type Ctx, type Snap, type Unit } from '../timefield';

/** The app's time unit, re-rendered when any field changes it. */
export function useUnit(kind = ''): [Unit, (u: Unit) => void] {
  const [u, setU] = useState<Unit>(() => loadUnit(kind));
  useEffect(() => (kind ? undefined : onUnit(setU)), [kind]);
  return [u, (x: Unit) => { saveUnit(x, kind); setU(x); }];
}

export interface TimeInputProps {
  label?: string;
  /** Seconds; null shows "—". */
  value: number | null;
  ctx: Ctx;
  /** Applies a value; a returned string is the reason it was refused.
   * `exact`: typed with Alt+Enter on a snapping field (kept off the grid);
   * `caption`: the snap words shown under the field. */
  onSet?: (secs: number, exact?: boolean, caption?: string) => string | void | boolean | Promise<unknown>;
  /** The grid a typed value snaps to on Enter; null or absent:
   * no snapping. */
  snap?: Snap | null;
  /** Why a value can't be (end before start, past the end), checked first. */
  check?: (secs: number) => string | null;
  /** Show the unit switch (the selection bar shows it once, on Length). */
  showUnit?: boolean;
  /** An offset: negative values allowed, "late" / "early" beside it. */
  offset?: boolean;
  active?: boolean;
  disabled?: boolean;
  /** A separate remembered unit for this kind of field (default: the app's). */
  kind?: string;
  /** Overrides the unit (a pair's fields follow one switch). */
  unit?: Unit;
  class?: string;
  /** The accessible name's first words ("Selection start"). */
  name?: string;
  /** The units its switch offers (default: the app's four). */
  units?: Unit[];
}

/** How long the snap words stay under the field. */
const NOTE_MS = 6000;

let measure: CanvasRenderingContext2D | null = null;
/** The character under the pointer in a monospace input. */
function charAt(input: HTMLInputElement, clientX: number): number {
  const cs = getComputedStyle(input);
  measure ??= document.createElement('canvas').getContext('2d');
  if (!measure) return -1;
  measure.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
  const w = measure.measureText('0').width || 7;
  const x = clientX - input.getBoundingClientRect().left - parseFloat(cs.paddingLeft || '0') - parseFloat(cs.borderLeftWidth || '0') + input.scrollLeft;
  return Math.floor(x / w);
}

export function TimeInput(p: TimeInputProps) {
  const [own, setOwn] = useUnit(p.kind);
  const allowed = (u: Unit) => available(u, p.ctx) && (!p.units || p.units.includes(u));
  const unit = p.unit && allowed(p.unit) ? p.unit : allowed(own) ? own : (p.units?.[0] ?? 'hms');
  const shown = p.value == null ? '—' : format(p.value, unit, p.ctx);
  const [txt, setTxt] = useState(shown);
  const [err, setErr] = useState<string | null>(null);
  // The snap words of the last typed value ("→ 0:00:07.744 (snapped to audio frame 363)").
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(null), NOTE_MS);
    return () => clearTimeout(t);
  }, [note]);
  const [menu, setMenu] = useState(false);
  const editing = useRef(false);
  useEffect(() => { if (!editing.current) setTxt(shown); }, [shown]);
  const label = p.label ?? '';
  const name = p.name ?? label;
  const commit = (secs: number, exact = false, caption: string | null = null): boolean => {
    const why = p.check?.(secs) ?? null;
    if (why) { setErr(why); return false; }
    const r = caption != null ? p.onSet?.(secs, exact, caption) : p.onSet?.(secs);
    if (typeof r === 'string') { setErr(r); return false; }
    setErr(null);
    return true;
  };
  const apply = (exact = false) => {
    editing.current = false;
    if (txt.trim() === shown || txt.trim() === '—') { setErr(null); return; }
    const v = parse(txt, unit, p.ctx, !!p.offset);
    if ('error' in v) { setErr(v.error); setNote(null); return; }
    const s = snapTyped(v.secs, p.snap, exact, unit, p.ctx);
    if (!commit(s.secs, exact && s.caption != null, s.caption)) { setNote(null); return; }
    setNote(s.caption);
    setTxt(format(s.secs, unit, p.ctx));
  };
  const revert = () => { editing.current = false; setTxt(shown); setErr(null); setNote(null); };
  const nudge = (n: number) => { if (p.value != null && !p.disabled) { setNote(null); commit(step(p.value, unit, p.ctx, n)); } };
  const onWheel = (e: WheelEvent) => {
    if (p.value == null || p.disabled || !e.deltaY) return;
    const el = e.currentTarget as HTMLInputElement;
    const pv = placeValue(shown, charAt(el, e.clientX), unit, p.ctx);
    if (pv == null) return;
    e.preventDefault();
    e.stopPropagation();
    const next = Math.round((p.value + (e.deltaY < 0 ? 1 : -1) * pv) * 1e9) / 1e9;
    if (!p.offset && next < 0) return;
    commit(next);
  };
  const cls = ['ti', p.active ? 'ti--active' : '', err ? 'ti--err' : '', p.class ?? ''].filter(Boolean).join(' ');
  return (
    <span class={cls}>
      {label && <span class="ti__label">{label}</span>}
      <button class="ti__step ti__step--l" type="button" disabled={p.disabled || p.value == null} aria-label={`${name} one ${UNIT_WORD[unit]} earlier (Shift: ten)`} title={`One ${UNIT_WORD[unit]} earlier · Shift: ten`}
        onClick={(e) => nudge(e.shiftKey ? -10 : -1)}>◂</button>
      <input class="ti__input" value={txt} disabled={p.disabled} aria-label={`${name} (${UNIT_WORD[unit]})`} aria-invalid={!!err} spellcheck={false}
        title={`${UNIT_LONG[unit]} · type any unit: 0.192, 0:00.192, 9216smp, 9af, 4vf · the wheel over a digit changes it${p.snap ? ` · Enter snaps to the ${p.snap.what} grid, Alt+Enter keeps it exact` : ''}`}
        onInput={(e) => { editing.current = true; setNote(null); setTxt((e.target as HTMLInputElement).value); }}
        onKeyDown={(e) => {
          e.stopPropagation();
          // Nothing typed: Ctrl+Z / Ctrl+Y are the app's Undo / Redo (a
          // hand cut is undone with focus here too); while typing, the
          // field's own text undo.
          const ctrl = e.ctrlKey || e.metaKey;
          if (ctrl && !editing.current && (e.key.toLowerCase() === 'z' || e.key.toLowerCase() === 'y')) {
            e.preventDefault();
            if (e.key.toLowerCase() === 'y' || e.shiftKey) redo(); else undo();
            return;
          }
          if (e.key === 'Enter') { e.preventDefault(); apply(e.altKey); }
          else if (e.key === 'Escape') { e.preventDefault(); revert(); }
          else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') { e.preventDefault(); nudge((e.key === 'ArrowUp' ? 1 : -1) * (e.shiftKey ? 10 : 1)); }
        }}
        onBlur={() => apply()} onWheel={onWheel} />
      <button class={p.showUnit === false ? 'ti__step ti__step--r ti__step--end' : 'ti__step ti__step--r'} type="button" disabled={p.disabled || p.value == null} aria-label={`${name} one ${UNIT_WORD[unit]} later (Shift: ten)`} title={`One ${UNIT_WORD[unit]} later · Shift: ten`}
        onClick={(e) => nudge(e.shiftKey ? 10 : 1)}>▸</button>
      {p.showUnit !== false && (
        <span class="ti__unitwrap">
          <button class="ti__unit" type="button" aria-haspopup="listbox" aria-expanded={menu} title="Unit: h:mm:ss.mmm · samples · video frames · audio frames"
            onClick={() => setMenu(!menu)} onKeyDown={(e) => { if (e.key === 'Escape' && menu) { e.stopPropagation(); setMenu(false); } }}>{UNIT_SHORT[unit]} ▾</button>
          {menu && (
            <span class="ti__menu" role="listbox" aria-label="Time unit">
              {(p.units ?? UNITS).map((u) => (
                <button type="button" role="option" aria-selected={u === unit} disabled={!available(u, p.ctx)} class={u === unit ? 'on' : ''}
                  title={available(u, p.ctx) ? '' : 'No video here'}
                  onClick={() => { setOwn(u); setMenu(false); }}>{UNIT_LONG[u]}</button>
              ))}
            </span>
          )}
        </span>
      )}
      {p.offset && p.value != null && <span class="ti__side df-caption">{offsetWords(p.value).replace(/ [\d.]+$/, '')}</span>}
      {err && <span class="ti__err" role="alert">{err}</span>}
      {!err && note && <span class="ti__note" role="status">{note}</span>}
    </span>
  );
}

export interface SelBarProps {
  sel: { a: number; b: number } | null;
  ctx: Ctx;
  duration: number;
  /** Sets the selection (start and end, seconds); `exact`: an edge was
   * typed with Alt+Enter and stays off the grid. */
  onSet: (a: number, b: number, exact?: boolean) => void;
  /** The grid typed edges snap to (Check's Snap). */
  snap?: Snap | null;
  /** What the selection covers ("on StudioA · in its file …"). */
  on: string;
  /** After the words: the dubs' snapped edges with their table (Check). */
  extra?: ComponentChildren;
}

/** Start, End and Length as time fields, plus "on …". Typing a
 * start or an end selects that range; typing the length moves the end. */
export function SelBar({ sel, ctx, duration, onSet, on, extra, snap }: SelBarProps) {
  const [unit] = useUnit();
  // Without a selection a typed start or end waits for the other one.
  const [pa, setPa] = useState<number | null>(null);
  const [pb, setPb] = useState<number | null>(null);
  // A waiting edge typed with Alt+Enter keeps the pair exact.
  const pex = useRef(false);
  useEffect(() => { if (sel) { setPa(null); setPb(null); } }, [sel?.a, sel?.b]);
  const a = sel?.a ?? pa, b = sel?.b ?? pb;
  const why = (x: number, y: number) => (y <= x ? 'The end is before the start' : x < 0 ? 'A time here cannot be before 0' : duration > 0 && y > duration + 1e-6 ? `Past the end of the episode (${format(duration, 'hms', ctx)})` : null);
  const beyond = (x: number) => (duration > 0 && x > duration + 1e-6 ? `Past the end of the episode (${format(duration, 'hms', ctx)})` : null);
  return (
    <div class="selbar" role="group" aria-label="Selection">
      <b class="selbar__title">Selection</b>
      <TimeInput label="Start" name="Selection start" value={a} ctx={ctx} unit={unit} showUnit={false} active={!!sel} snap={snap}
        check={(x) => (b == null ? beyond(x) : why(x, b))} onSet={(x, ex) => { if (b != null) onSet(x, b, !!ex || (sel == null && pex.current)); else { pex.current = !!ex; setPa(x); } }} />
      <TimeInput label="End" name="Selection end" value={b} ctx={ctx} unit={unit} showUnit={false} active={!!sel} snap={snap}
        check={(y) => (a == null ? beyond(y) : why(a, y))} onSet={(y, ex) => { if (a != null) onSet(a, y, !!ex || (sel == null && pex.current)); else { pex.current = !!ex; setPb(y); } }} />
      <TimeInput label="Length" name="Selection length" value={a != null && b != null ? b - a : null} ctx={ctx} active={!!sel} disabled={a == null} snap={snap}
        check={(l) => (a == null ? null : why(a, a + l))} onSet={(l, ex) => { if (a != null) onSet(a, a + l, ex); }} />
      <span class="selbar__on ell" title={on}>{on}</span>
      {extra}
    </div>
  );
}
