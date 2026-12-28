// The open question of `askConfirm` / `askText`: the app's own
// dialog in place of the browser's. Enter answers, Esc cancels; focus
// starts in the text field, else on the safe button.

import { useEffect, useRef, useState } from 'preact/hooks';
import { answer, canAnswer } from '../ask';
import { useStore } from '../store';

export function AskDialog() {
  const s = useStore();
  const a = s.ask;
  const [text, setText] = useState('');
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    setText(a?.text?.value ?? '');
    if (a?.text) setTimeout(() => field.current?.select(), 0);
  }, [a]);
  if (!a) return null;
  const ok = canAnswer(a, text);
  const onKey = (e: KeyboardEvent) => {
    e.stopPropagation();
    if (e.key === 'Escape') { e.preventDefault(); answer(false); }
    else if (e.key === 'Enter' && !e.shiftKey && (e.target as HTMLElement).tagName !== 'BUTTON') {
      e.preventDefault();
      if (ok) answer(true, text);
    }
  };
  return (
    <div class="scrim scrim--ask" role="dialog" aria-modal="true" aria-labelledby="ask-title" aria-describedby={a.body ? 'ask-body' : undefined} onKeyDown={onKey}>
      <section class="df-dialog dialog-460">
        <h2 class="df-dialog__title" id="ask-title">{a.title}</h2>
        {a.body && <p class="m0 ask-body" id="ask-body">{a.body}</p>}
        {a.text && (
          <label class="ask-field">
            <span class="df-caption">{a.text.label}{a.text.required ? ' · required' : ''}</span>
            <textarea ref={field} class="input" rows={2} value={text} placeholder={a.text.placeholder} onInput={(e) => setText((e.target as HTMLTextAreaElement).value)} />
          </label>
        )}
        <div class="row end">
          <button class="df-btn" type="button" autoFocus={!a.text} onClick={() => answer(false)}>{a.cancel ?? 'Cancel'}</button>
          <button class={a.danger ? 'df-btn df-btn--danger' : 'df-btn df-btn--primary'} type="button" disabled={!ok} onClick={() => answer(true, text)}>{a.ok ?? 'OK'}</button>
        </div>
      </section>
    </div>
  );
}
