import { describe, expect, it } from 'vitest';
import { cleanNaming, confirmValues, crossCheckWords, durationWords, episodeInputs, fieldOfPart, findingsOf, kbpsWords, namingChangedWords, PART_LABEL, searchParts, shownWords, sizeWords, suggestionOf, suggestionWords, visibleParts, type NamingView } from './naming';

// An episode's preview, trimmed (as output_preview returns it).
const pv: NamingView = {
  naming: { title: "Example's Big Show", season: 1, episode: 1, episode_form: 'episode', year: 2015, kind: 'BDRip', resolution: '1080p', hdr: null, vcodec: 'x265', tag: null, hybrid: false },
  guessed: ['title', 'season', 'episode', 'year', 'kind', 'resolution', 'hdr', 'vcodec'],
  suggested: [
    { field: 'title', value: "Example's Big Show", reason: 'from the base file name' },
    { field: 'season', value: 1, reason: 'from the base file name' },
    { field: 'episode', value: 1, reason: 'from the base file name' },
    { field: 'year', value: 2015, reason: 'from the base file name' },
    { field: 'kind', value: 'BDRip', reason: 'from the base file name' },
    { field: 'resolution', value: '1080p', reason: 'from the video stream: 1920×1080 progressive' },
    { field: 'hdr', value: '', reason: 'from the video stream: no HDR metadata: SDR' },
    { field: 'vcodec', value: 'x265', reason: 'from the video stream: HEVC encoded by x265: rips use the encoder name' },
  ],
  naming_form: {
    type: 'BDRip', rules: 'utp pages/33 (2026-07-29)', fields: [
      { field: 'source', shown: false, required: false, reason: 'Source is not used for BDRip: remuxes and rips have none', values: [], open: false },
      { field: 'region', shown: true, required: false, reason: 'optional for remuxes and rips', values: ['USA'], open: false },
      { field: 'acodec', shown: false, required: false, reason: 'not needed: the best Ukrainian track is AAC 2.0 (neither lossless nor Atmos)', values: [], open: false },
    ],
  },
  name_parts: [
    { field: 'name', text: "Example's Big Show", suggested: true, missing: false },
    { field: 'episode', text: 'S01E01', suggested: true, missing: false },
    { field: 'kind', text: 'BDRip', suggested: true, missing: false },
  ],
  naming_findings: [{ field: 'region', error: true, text: 'Region is required for disc images' }],
};

describe('naming form', () => {
  it('labels the parts and maps them to fields', () => {
    expect(pv.name_parts!.map((p) => PART_LABEL[p.field])).toEqual(['Name', 'Episode', 'Type']);
    expect(fieldOfPart('name')).toBe('title');
    expect(fieldOfPart('episode')).toBe('episode_form');
    expect(fieldOfPart('kind')).toBe('kind');
  });

  it('hides fields that do not apply, with the reason', () => {
    expect(shownWords(pv, 'source')).toEqual({ shown: false, why: 'Source is not used for BDRip: remuxes and rips have none', required: false });
    expect(shownWords(pv, 'region').shown).toBe(true);
    expect(shownWords(pv, 'acodec').why).toContain('AAC 2.0');
    expect(shownWords(pv, 'title').shown).toBe(true);
  });

  it('counts and confirms the suggestions', () => {
    expect(suggestionWords(pv, {})).toBe('8 fields filled automatically · confirm them');
    expect(suggestionWords(pv, { title: 'X', season: 1, episode: 1, year: 1, kind: 'BDRip', resolution: '1080p', hdr: '' })).toBe('1 field filled automatically · confirm it');
    expect(suggestionOf(pv, {}, 'resolution')?.reason).toContain('1920×1080');
    expect(suggestionOf(pv, { resolution: '2160p' }, 'resolution')).toBeUndefined();
    expect(suggestionOf(pv, {}, 'episode_form')?.field).toBe('season');
    const c = confirmValues(pv, { title: 'Mine' });
    expect(c.title).toBeUndefined();
    expect(c).toMatchObject({ season: 1, episode: 1, year: 2015, kind: 'BDRip', resolution: '1080p', hdr: '', vcodec: 'x265', episode_form: 'episode' });
  });

  it('sends empty strings (clear a suggestion) but not empty numbers', () => {
    expect(cleanNaming({ tag: '', hdr: '', year: '', season: undefined, title: 'A', hybrid: false, cut: null })).toEqual({ tag: '', hdr: '', title: 'A', hybrid: false });
  });

  it('shows the inputs each episode form needs', () => {
    expect(episodeInputs('episode')).toEqual({ season: true, episode: true, daily: false, special: false });
    expect(episodeInputs('daily')).toEqual({ season: false, episode: false, daily: true, special: false });
    expect(episodeInputs('special')).toEqual({ season: true, episode: true, daily: false, special: true });
    expect(episodeInputs('film').season).toBe(false);
  });

  it('puts findings on their field', () => {
    expect(findingsOf(pv, 'region').map((f) => f.text)).toEqual(['Region is required for disc images']);
    expect(findingsOf(pv, 'kind')).toEqual([]);
  });
});

describe('MediaInfo view', () => {
  it('finds and counts matches, case-insensitive', () => {
    const t = 'Overall bit rate : 8 584 kb/s\nBit rate : 7 600 kb/s\n';
    const r = searchParts(t, 'bit rate');
    expect(r.count).toBe(2);
    expect(r.parts.filter((p) => p.hit).map((p) => p.text)).toEqual(['bit rate', 'Bit rate']);
    expect(r.parts.map((p) => p.text).join('')).toBe(t);
    expect(searchParts(t, '  ').count).toBe(0);
  });

  it('writes sizes, durations and bitrates as MediaInfo does', () => {
    expect(sizeWords(1_524_713_390)).toBe('1.42 GiB');
    expect(durationWords(1420.019)).toBe('0:23:40.019');
    expect(kbpsWords(8584)).toBe('8 584 kb/s');
    expect(kbpsWords(209)).toBe('209 kb/s');
  });

  it('sums up the cross-check', () => {
    expect(crossCheckWords([])).toEqual({ cls: 'ok', text: 'MediaInfo matches every title' });
    expect(crossCheckWords([{ severity: 'error', rule: 'MediaInfo', text: 'x' }, { severity: 'error', rule: 'MediaInfo', text: 'y' }]).text).toBe('2 mismatches found');
    expect(crossCheckWords([{ severity: 'warn', rule: 'MediaInfo', text: 'x' }]).cls).toBe('warn');
  });
});

describe('release name preview', () => {
  it('leaves no slot for an empty field, keeps a placeholder for a missing one', () => {
    const parts = [
      { field: 'name', text: 'Show', suggested: false, missing: false },
      { field: 'hdr', text: '', suggested: true, missing: false },
      { field: 'vcodec', text: '  ', suggested: false, missing: false },
      { field: 'resolution', text: '', suggested: false, missing: true },
      { field: 'kind', text: 'BDRip', suggested: false, missing: false },
    ];
    expect(visibleParts(parts).map((p) => p.field)).toEqual(['name', 'resolution', 'kind']);
  });
  it('says when the naming changed since the last mux', () => {
    expect(namingChangedWords('Show.S01E01.2015.BDRip.1080p.mkv', 'Show.S01E01.2015.BDRip.1080p.mkv')).toBeNull();
    expect(namingChangedWords(null, 'Show.mkv')).toBeNull();
    const w = namingChangedWords('Show.S01E01.2015.BDRip.1080p.mkv', 'Show.S01E01.2015.Hybrid.BDRip.1080p.mkv');
    expect(w).toContain('Naming changed since this mux — mux again to use the new name');
    expect(w).toContain('Show.S01E01.2015.Hybrid.BDRip.1080p.mkv');
  });
});
