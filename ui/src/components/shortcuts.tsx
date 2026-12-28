// The shortcut sheet (?) and the rebinding list (Settings → Keyboard
// shortcuts).

import { useEffect, useRef, useState } from 'preact/hooks';
import { conflict, keyOf, onKeysChange, rebind, setUserKeys, showKey, SHORTCUTS, type Shortcut } from '../keys';
import { set, useStore } from '../store';
import { openSettings } from '../actions';

function useKeys() {
  const [, force] = useState(0);
  useEffect(() => onKeysChange(() => force((n) => n + 1)), []);
}

function Row({ s, editable }: { s: Shortcut; editable: boolean }) {
  const [capture, setCapture] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const changed = !s.fixed && keyOf(s.id) !== s.key;
  const onKey = (e: KeyboardEvent) => {
    if (!capture) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') { setCapture(false); setErr(null); return; }
    const why = conflict(s.id, e.key);
    if (why) { setErr(why); return; }
    rebind(s.id, e.key);
    setErr(null);
    setCapture(false);
  };
  return (
    <div class="sheet__row">
      <span>{s.label}{err && <div class="df-caption err">{err}</div>}</span>
      <span class={capture ? 'df-kbd keycap capture' : 'df-kbd keycap'}>{capture ? 'press a key' : showKey(s.id)}</span>
      {editable ? (
        s.fixed ? <span class="df-caption">fixed</span> : (
          <span class="row g4">
            <button class="df-btn df-btn--quiet btn-xs" type="button" aria-label={`Change the key for ${s.label}`} onKeyDown={onKey} onBlur={() => setCapture(false)} onClick={() => { setCapture(true); setErr(null); }}>{capture ? 'Esc to cancel' : 'Change…'}</button>
            {changed && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => rebind(s.id, null)}>Reset</button>}
          </span>
        )
      ) : <span></span>}
    </div>
  );
}

export function ShortcutList({ editable = false }: { editable?: boolean }) {
  useKeys();
  const groups = [...new Set(SHORTCUTS.map((s) => s.group))];
  return (
    <div class="col g10">
      <div class="sheet__grid">
        {groups.map((g) => (
          <section class="col g4" aria-label={g}>
            <span class="section-label">{g}{g !== 'Everywhere' ? ' · in Check' : ''}</span>
            {SHORTCUTS.filter((s) => s.group === g).map((s) => <Row s={s} editable={editable} />)}
          </section>
        ))}
      </div>
      {editable && <div class="row"><button class="df-btn btn-sm" type="button" onClick={() => setUserKeys({})}>Reset all to the defaults</button></div>}
    </div>
  );
}

/** The sheet: a dialog over any screen (?), Esc closes it. */
export function ShortcutSheet() {
  const s = useStore();
  const box = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (s.sheet) box.current?.focus(); }, [s.sheet]);
  if (!s.sheet) return null;
  const close = () => set({ sheet: false });
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="sheet-title" onKeyDown={(e) => { if (e.key === 'Escape' || e.key === '?') { e.preventDefault(); close(); } }}>
      <section class="df-dialog sheet">
        <div class="row"><h2 class="df-dialog__title" id="sheet-title">Keyboard shortcuts</h2><span class="sp"></span>
          <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => { close(); openSettings('keys'); }}>Change keys…</button>
          <button class="df-btn btn-sm" type="button" ref={box} onClick={close}>Close <span class="df-kbd">Esc</span></button></div>
        <ShortcutList />
      </section>
    </div>
  );
}
