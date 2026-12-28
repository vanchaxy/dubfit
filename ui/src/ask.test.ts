import { describe, expect, it } from 'vitest';
import { answer, askConfirm, askText, canAnswer } from './ask';
import { get } from './store';

describe("the app's own question dialog", () => {
  it('a yes/no question: the primary button is true, Cancel or Esc false', async () => {
    const a = askConfirm({ title: 'Derive the fit again?' });
    expect(get().ask).not.toBeNull();
    expect(get().ask?.title).toBe('Derive the fit again?');
    answer(true);
    expect(await a).toBe(true);
    expect(get().ask).toBeNull();
    const b = askConfirm({ title: 'Remove the base?', danger: true });
    answer(false);
    expect(await b).toBe(false);
  });

  it('a reason: trimmed text, null when cancelled; a required field needs text', async () => {
    const ask = { title: 'Keep it as it is?', text: { label: 'Why', required: true } };
    expect(canAnswer(ask, '  ')).toBe(false);
    expect(canAnswer(ask, 'music bridge')).toBe(true);
    expect(canAnswer({ title: 'x', text: { label: 'Name' } }, '')).toBe(true);
    const a = askText(ask);
    answer(true, '  the music bridge is kept  ');
    expect(await a).toBe('the music bridge is kept');
    const b = askText(ask);
    answer(true, '   ');
    expect(await b).toBeNull();
    const c = askText(ask);
    answer(false, 'typed then Esc');
    expect(await c).toBeNull();
  });

  it('one question at a time: the second opens when the first is answered', async () => {
    const a = askConfirm({ title: 'first' });
    const b = askText({ title: 'second', text: { label: 'Name', value: 'my check' } });
    expect(get().ask?.title).toBe('first');
    answer(true);
    expect(await a).toBe(true);
    expect(get().ask?.title).toBe('second');
    expect(get().ask?.text?.value).toBe('my check');
    answer(true, 'my check');
    expect(await b).toBe('my check');
    expect(get().ask).toBeNull();
  });
});
