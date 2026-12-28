import { describe, expect, it } from 'vitest';
import { boxRows, cueTextKey, cueTextReq, editedMark, f2Place, normalizeCueText, originalReq, savedWords, tagsNote, wasWords } from './cuetext';

describe('A cue’s text in place', () => {
  it('Enter saves, Shift+Enter is a new line, Esc cancels', () => {
    expect(cueTextKey({ key: 'Enter' })).toBe('save');
    expect(cueTextKey({ key: 'Enter', shiftKey: true })).toBe('newline');
    expect(cueTextKey({ key: 'Escape' })).toBe('cancel');
    expect(cueTextKey({ key: 'а' })).toBeNull();
    // An input method still composing keeps its Enter.
    expect(cueTextKey({ key: 'Enter', isComposing: true })).toBeNull();
  });

  it('sends the words typed, several lines, nothing when unchanged', () => {
    expect(normalizeCueText('  Друга \r\n змінена  \n')).toBe('Друга\nзмінена');
    expect(cueTextReq('4:2', 2, 'Друга\nрядок', 'Друга\nзмінена ')).toEqual({ req: { track: '4:2', action: 'text', cue: 2, text: 'Друга\nзмінена' } });
    expect(cueTextReq('4:2', 2, 'Друга\nрядок', ' Друга\r\nрядок')).toEqual({});
    expect(originalReq('4:2', 2)).toEqual({ track: '4:2', action: 'original', cue: 2 });
  });

  it('refuses an empty text and braces in words', () => {
    expect(cueTextReq('4:2', 1, 'a', ' \n ').why).toContain('drop the cue');
    expect(cueTextReq('4:2', 1, 'a', '{\\i1}a').why).toContain('style tags');
  });

  it('marks an edited cue and says what it was', () => {
    expect(editedMark({ o: 'Друга\nрядок' })).toBe('✎');
    expect(editedMark({})).toBe('');
    expect(wasWords({ o: 'Друга\nрядок' })).toBe('Was: Друга / рядок');
    expect(wasWords({ o: null })).toBe('');
  });

  it('says the tags stay (none, one, several)', () => {
    expect(tagsNote(0)).toBe('');
    expect(tagsNote(undefined)).toBe('');
    expect(tagsNote(1)).toBe('Tags kept: 1 — its style tag stays where it is; type only the words');
    expect(tagsNote(3)).toContain('Tags kept: 3 — its style tags stay');
  });

  it('the toast, the box size and where F2 edits', () => {
    expect(savedWords({ label: 'Cue 2: text "Друга / змінена"' })).toBe('Cue 2: text "Друга / змінена". Ctrl+Z undoes it.');
    expect(savedWords({ unchanged: true })).toBe('Nothing changed');
    expect(boxRows('a')).toBe(2);
    expect(boxRows('a\nb\nc')).toBe(4);
    expect(boxRows('1\n2\n3\n4\n5\n6\n7')).toBe(6);
    expect(f2Place('subs', true)).toBe('table');
    expect(f2Place('subs', false)).toBe('inspector');
    expect(f2Place('cues', false)).toBe('list');
    expect(f2Place(null, true)).toBe('inspector');
  });
});
