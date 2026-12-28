import { describe, expect, it } from 'vitest';
import { deleteReq, deletedCount, deletedRow, deletedWords, isDeleteKey, restoreReq } from './cuedelete';

describe('deleting a cue', () => {
  it('asks for one cue or several, sorted, once each', () => {
    expect(deleteReq('2:3', [4])).toEqual({ track: '2:3', action: 'delete', cue: 4 });
    expect(deleteReq('2:3', [9, 3, 9])).toEqual({ track: '2:3', action: 'delete', cues: [3, 9] });
    expect(deleteReq('2:3', [])).toBeNull();
    expect(deleteReq('2:3', [0])).toBeNull();
    expect(restoreReq('2:3', [5])).toEqual({ track: '2:3', action: 'restore', cue: 5 });
    expect(restoreReq('2:3', [5, 1])).toEqual({ track: '2:3', action: 'restore', cues: [1, 5] });
  });
  it('takes the Delete key outside text boxes only', () => {
    expect(isDeleteKey({ key: 'Delete' })).toBe(true);
    expect(isDeleteKey({ key: 'Delete', target: { tagName: 'DIV' } })).toBe(true);
    expect(isDeleteKey({ key: 'Delete', target: { tagName: 'TEXTAREA' } })).toBe(false);
    expect(isDeleteKey({ key: 'Delete', target: { tagName: 'INPUT' } })).toBe(false);
    expect(isDeleteKey({ key: 'Delete', ctrlKey: true })).toBe(false);
    expect(isDeleteKey({ key: 'Backspace' })).toBe(false);
  });
  it('says what happened and how to take it back', () => {
    expect(deletedWords({ label: 'Deleted cue 4 "Четверта"', action: 'delete' })).toBe('Deleted cue 4 "Четверта" — left out of the release; kept after a re-sync. Ctrl+Z or Restore brings it back.');
    expect(deletedWords({ label: 'Restored cue 4', action: 'restore' })).toBe('Restored cue 4. Ctrl+Z undoes it.');
    expect(deletedRow({ n: 4, t: 'a\nb' })).toEqual({ n: '4', text: 'a / b', note: 'deleted — not in the release' });
    expect(deletedCount(2)).toBe(' · 2 deleted');
    expect(deletedCount(0)).toBe('');
  });
});
