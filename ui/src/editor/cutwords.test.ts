import { describe, expect, it } from 'vitest';
import { cutLengthCheck, cutLengthWords, cutOrigin, originWords, removeCutWords, wholeFrames } from './cutwords';
import { rejectWords } from './regions';
import { ownsUndo } from '../keys';

describe('a cut in the inspector', () => {
  it('found automatically or made by you', () => {
    expect(cutOrigin({ detail: { origin: 'yours' } })).toBe('yours');
    expect(cutOrigin({ detail: { origin: 'found', found: '…' } })).toBe('found');
    expect(cutOrigin({ detail: {} })).toBe('found');
    expect(originWords('yours')).toBe('Your cut — made by hand (Delete on a selection)');
    expect(originWords('found')).toBe('Found automatically');
  });

  it('"Remove this cut" says what it does; a found cut warns of the sync', () => {
    expect(rejectWords('cut')).toBe('Remove this cut');
    expect(removeCutWords(0.16, 'yours')).toBe('The 0.16 s comes back; the dub after it moves back 0.16 s.');
    expect(removeCutWords(0.16, 'found')).toBe('The 0.16 s comes back; the dub after it moves back 0.16 s. The base has nothing there, so the dub after it will be 0.16 s out of sync with the base.');
  });

  it('the length in whole frames of its dub', () => {
    expect(wholeFrames(0.2, 0.032)).toBeCloseTo(0.192, 12);
    expect(wholeFrames(0.2, 1024 / 44100)).toBeCloseTo(9 * 1024 / 44100, 12);
    expect(wholeFrames(0.01, 0.032)).toBe(0);
    expect(cutLengthWords(0.16, 0.192)).toBe('0.16 s → 0.19 s: the dub after it moves up 0.03 s more');
    expect(cutLengthWords(0.192, 0.16)).toBe('0.19 s → 0.16 s: the dub after it moves back 0.03 s');
    expect(cutLengthWords(0.16, 0)).toBe('Removes the cut: the 0.16 s comes back; the dub after it moves back 0.16 s.');
    expect(cutLengthCheck(-0.1)).toContain('0 removes it');
    expect(cutLengthCheck(0)).toBeNull();
  });
});

describe('Ctrl+Z is the app\'s Undo outside text fields', () => {
  it('ticks, radios and lists have no text undo', () => {
    expect(ownsUndo({ tagName: 'INPUT', type: 'checkbox' })).toBe(false);
    expect(ownsUndo({ tagName: 'INPUT', type: 'radio' })).toBe(false);
    expect(ownsUndo({ tagName: 'SELECT' })).toBe(false);
    expect(ownsUndo({ tagName: 'BUTTON' })).toBe(false);
    expect(ownsUndo({ tagName: 'INPUT', type: 'text' })).toBe(true);
    expect(ownsUndo({ tagName: 'TEXTAREA' })).toBe(true);
    expect(ownsUndo(null)).toBe(false);
  });
});
