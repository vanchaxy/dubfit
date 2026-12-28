import { describe, expect, it } from 'vitest';
import { soloChange } from './hearing';

const ids = (s: Set<string>) => [...s].sort();

describe('solo is exclusive', () => {
  it('a click solos only that lane', () => {
    expect(ids(soloChange(new Set(['ref']), 'dub', false))).toEqual(['dub']);
    expect(ids(soloChange(new Set(['ref', 'res']), 'dub', false))).toEqual(['dub']);
  });
  it('a click on the only soloed lane ends the solo', () => {
    expect(ids(soloChange(new Set(['dub']), 'dub', false))).toEqual([]);
  });
  it('a click on one of several soloed lanes keeps only it', () => {
    expect(ids(soloChange(new Set(['dub', 'ref']), 'dub', false))).toEqual(['dub']);
  });
  it('Ctrl+click adds and removes', () => {
    expect(ids(soloChange(new Set(['ref']), 'dub', true))).toEqual(['dub', 'ref']);
    expect(ids(soloChange(new Set(['ref', 'dub']), 'dub', true))).toEqual(['ref']);
  });
});
