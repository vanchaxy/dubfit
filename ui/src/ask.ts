// The app's own question dialog: a yes/no question or a short
// text (a reason, a name) in place of the browser's confirm() and
// prompt(). One question at a time; a second waits for the first.

import { set } from './store';

export interface Ask {
  title: string;
  /** Lines under the title. */
  body?: string;
  /** The primary button's words (default "OK"). */
  ok?: string;
  /** The other button's words (default "Cancel"). */
  cancel?: string;
  /** The primary button in the danger colour. */
  danger?: boolean;
  /** Present: a text field with this label; the reply is its text. */
  text?: { label: string; value?: string; placeholder?: string; required?: boolean };
}

type Reply = string | boolean | null;
interface Pending { ask: Ask; done: (r: Reply) => void }

const queue: Pending[] = [];

function show() {
  set({ ask: queue[0]?.ask ?? null });
}

function push(ask: Ask): Promise<Reply> {
  return new Promise((done) => {
    queue.push({ ask, done });
    if (queue.length === 1) show();
  });
}

/** True for the primary button (or Enter), false for Cancel or Esc. */
export function askConfirm(ask: Omit<Ask, 'text'>): Promise<boolean> {
  return push(ask).then((r) => r === true);
}

/** The trimmed text, or null for Cancel, Esc or (when required) nothing typed. */
export function askText(ask: Ask & { text: NonNullable<Ask['text']> }): Promise<string | null> {
  return push(ask).then((r) => (typeof r === 'string' ? r : null));
}

/** Whether the primary button can be pressed with this text. */
export function canAnswer(ask: Ask, text: string): boolean {
  return !ask.text || !ask.text.required || text.trim().length > 0;
}

/** Answers the open question: `ok` with the field's text (or true), or
 * cancelled. The next waiting question opens. */
export function answer(ok: boolean, text = '') {
  const p = queue.shift();
  if (!p) return;
  if (!ok) p.done(p.ask.text ? null : false);
  else if (p.ask.text) {
    const t = text.trim();
    p.done(canAnswer(p.ask, t) ? t : null);
  } else p.done(true);
  show();
}
