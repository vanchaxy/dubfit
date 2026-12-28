// A cue's text edited in place: one text box used by the
// Subtitles tab's cell, the Cues tab's row and the inspector. Enter saves
// (one history node), Shift+Enter starts a new line, Esc cancels; leaving
// the box cancels too. The cue's style tags stay where they are (the core
// keeps them); the user types only the words.

import type { ComponentChildren } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { boxRows, cueTextKey, editedMark, tagsNote, wasWords } from '../editor/cuetext';
import { closeCueText, saveCueText } from '../editor/subs';

export function CueTextEditor({ lane, cue, children }: { lane: string; cue: { n: number; t: string; tg?: number }; children?: ComponentChildren }) {
  const [v, setV] = useState(cue.t);
  const box = useRef<HTMLDivElement>(null);
  const busy = useRef(false);
  const onKey = (e: KeyboardEvent) => {
    e.stopPropagation();
    const k = cueTextKey(e);
    if (k === 'cancel') {
      e.preventDefault();
      closeCueText();
    } else if (k === 'save') {
      e.preventDefault();
      if (busy.current) return;
      busy.current = true;
      void saveCueText(lane, cue.n, cue.t, (e.currentTarget as HTMLTextAreaElement).value).finally(() => { busy.current = false; });
    }
  };
  const onOut = (e: FocusEvent) => {
    const to = e.relatedTarget as Node | null;
    if (!busy.current && (!to || !box.current?.contains(to))) closeCueText();
  };
  const note = tagsNote(cue.tg);
  return (
    <div class="cue-edit col" ref={box} onFocusOut={onOut as any} onClick={(e) => e.stopPropagation()} onDblClick={(e) => e.stopPropagation()}>
      <textarea class="input cue-edit__box" lang="uk" rows={boxRows(v)} value={v} autoFocus aria-label={`Text of cue ${cue.n}`}
        onInput={(e) => setV((e.target as HTMLTextAreaElement).value)} onKeyDown={onKey as any} />
      {children && <div class="row g6 wrap">{children}</div>}
      <span class="df-caption">Enter saves · Shift+Enter new line · Esc cancels{note ? ` · ${note}` : ''}</span>
    </div>
  );
}

/** The edited mark (✎) with the original text in its tooltip. */
export function EditedMark({ cue }: { cue: { o?: string | null } }) {
  const m = editedMark(cue);
  if (!m) return null;
  return <span class="cue-edited" title={`Text edited by hand. ${wasWords(cue)}`} aria-label="edited">{m}</span>;
}
