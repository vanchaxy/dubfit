import { describe, expect, it } from 'vitest';
import type { FitSummary, RenderFit, ReviewItem } from './model';
import { acceptAll, at, keepReasonPrompt, renderApproval, reviewCard, secs, signed } from './words';

const fit = (o: Partial<FitSummary>): FitSummary => ({
  track: '1:0', kind: 'audio', name: 'Ukrainian MVO (StudioA)', state: 'analyzed',
  sections: [{ start_secs: 0, end_secs: 1420, offset_secs: 0.23, speed: 1, tempo: false, confidence: 'high', median_psr: 27 }],
  confidence: { word: 'high', min_psr: 27, open_boundary: false },
  speed: { kind: 'same', measured: false, changed_sections: 0, ratios: [], tempo: false, rows: [] },
  edits: { cuts: [], fills: [], mutes: [], silences: [], speed: [] },
  reencoded: { whole_track: false, secs: 0, percent: 0, pieces: 0 },
  to_check: 0,
  ...o,
});

const item = (o: Partial<ReviewItem>): ReviewItem => ({
  key: 'k', track: '1:0', track_name: 'Ukrainian MVO (StudioA)', state: 'suggested', start_secs: 601.2, end_secs: 631.2,
  kind: 'cut', template: 'ad_cut', numbers: { at_secs: 601.2, secs: 30 }, counts: true,
  options: [
    { name: 'confirm', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 },
    { name: 'reject', recommended: false, possible: false, reencoded_secs: null },
  ],
  ...o,
});

describe('words', () => {
  it('formats lengths and times', () => {
    expect(secs(0.25)).toBe('0.25 s');
    expect(secs(30)).toBe('30 s');
    expect(secs(5.5)).toBe('5.5 s');
    expect(secs(7.1)).toBe('7.1 s');
    expect(secs(64)).toBe('1:04');
    expect(signed(-1.65)).toBe('−1.65 s');
    expect(at(601.2)).toBe('10:01.2');
    expect(at(401)).toBe('6:41');
  });
});

describe('review templates', () => {
  it('an ad cut: found, why, the recommended option first and its cost', () => {
    const c = reviewCard(item({ transcript: 'Залишайтеся з нами!', numbers: { at_secs: 601.2, secs: 30, category: 'channel promo' } }));
    expect(c.title).toBe('Ad cut · 0:10:01.200–0:10:31.200');
    expect(c.found).toBe('30 s in the dub with no counterpart in the base: «Залишайтеся з нами!» (channel promo).');
    expect(c.why).toContain('utp also forbids ads');
    expect(c.options[0]).toMatchObject({ label: 'Cut the ad', recommended: true, cost: 'nothing re-encoded', costKind: 'ok' });
    expect(c.options[1]).toMatchObject({ label: 'Remove this cut', possible: false, note: 'Not possible: it would put the dub 30 s out of sync.' });
  });
  it('a cut: "Remove this cut" with what it does', () => {
    const reject = { name: 'reject', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 };
    const found = reviewCard(item({ template: 'cut', numbers: { at_secs: 601.2, secs: 0.16 }, options: [item({}).options[0], reject] }));
    expect(found.options[1]).toMatchObject({ label: 'Remove this cut', possible: true });
    expect(found.options[1].note).toBe('The 0.16 s comes back; the dub after it moves back 0.16 s. The base has nothing there, so the dub after it will be 0.16 s out of sync with the base.');
    expect(found.found).toContain('no counterpart in the base');
    // A hand cut: no "found" text, "Your cut", keep or remove.
    const mine = reviewCard(item({ template: 'your_cut', state: 'changed', numbers: { at_secs: 601.2, secs: 0.16 }, options: [item({}).options[0], reject] }));
    expect(mine.title).toBe('Your cut · 0:10:01.200–0:10:31.200');
    expect(mine.found).toBe('');
    expect(mine.why).toBe('Your cut: 0.16 s of the dub at 10:01.2 is skipped; the dub after it moves up 0.16 s.');
    expect(mine.options.map((o) => o.label)).toEqual(['Keep the cut', 'Remove this cut']);
    expect(mine.options[1].note).toBe('The 0.16 s comes back; the dub after it moves back 0.16 s.');
  });
  it('end: original longer, every option with its cost', () => {
    const c = reviewCard(item({
      template: 'end_original_longer', kind: 'review', state: 'needs', start_secs: 1413, end_secs: 1420.1,
      numbers: { at_secs: 1413, past_secs: 7.1, dub_more_secs: 1.3 },
      options: [
        { name: 'keep', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 },
        { name: 'fill', recommended: false, possible: true, reencoded_secs: 7.1, delta_secs: 7.1 },
        { name: 'silence', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 },
      ],
    }));
    expect(c.title.startsWith('End: original longer · ')).toBe(true);
    expect(c.found).toBe('After the last matching scene the original runs 7.1 s more; the dub has 1.3 s of its own there.');
    expect(c.why).toBe('The release must cover the whole video, or end where the dub ends.');
    expect(c.options.map((o) => [o.label, o.cost])).toEqual([
      ["Keep the dub's end", '0 s re-encoded'],
      ['Fill the rest from the original', '+7.1 s re-encoded'],
      ["Cut the dub's end, then silence", '0 s re-encoded'],
    ]);
  });
  it('end of track: the three endings side by side with their real numbers', () => {
    const c = reviewCard(item({
      template: 'end_original_longer', kind: 'review', state: 'needs', start_secs: 2497.5, end_secs: 2530,
      numbers: { at_secs: 2497.5, past_secs: 32.5, dub_more_secs: 29.3, short_secs: 3.11, silence_secs: 3.11, fill_secs: 32.5 },
      options: [
        { name: 'keep', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 },
        { name: 'keep_silence', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 },
        { name: 'fill', recommended: false, possible: true, reencoded_secs: 32.5, delta_secs: 32.5 },
        { name: 'silence', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 },
        { name: 'cut', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 },
      ],
    }));
    const main = c.options.filter((o) => o.main);
    expect(main.map((o) => [o.label, o.effect, o.cost, o.qc])).toEqual([
      ["Keep the dub's end", 'Track ends 3.11 s before the video.', '0 s re-encoded', 'QC: duration as info — "ends with the dub"'],
      ["Dub's end, then silence", 'Matches the video: 3.11 s of codec silence frames after the dub.', '0 s re-encoded', 'QC: duration matches'],
      ['Fill the rest from the original', "Matches the video: the original's last 32.5 s, level-matched, in place of the dub's own 29.3 s.", '+32.5 s re-encoded', 'QC: duration matches'],
    ]);
    const more = c.options.filter((o) => !o.main);
    expect(more.map((o) => o.label)).toEqual(["Cut the dub's end, then silence", 'End at the last match']);
    expect(more[1].effect).toBe('Track ends 32.5 s before the video, at the last match.');
  });
  it('a promo over the scene keeps the Ukrainian transcript', () => {
    const c = reviewCard(item({
      template: 'promo_over_content', kind: 'mute', start_secs: 401, end_secs: 406.5,
      transcript: 'Більше серій на нашому сайті', numbers: { at_secs: 401, secs: 5.5, category: 'website promo' },
      options: [
        { name: 'mute', recommended: true, possible: true, reencoded_secs: 5.78, delta_secs: 5.5 },
        { name: 'keep', recommended: false, possible: true, reencoded_secs: 0.28, delta_secs: 0 },
      ],
    }));
    expect(c.found).toBe('Ukrainian voice at 6:41 where the original has no speech: «Більше серій на нашому сайті» (website promo).');
    expect(c.why).toBe('utp forbids ads and studio promos.');
    expect(c.options[0]).toMatchObject({ label: 'Replace with original bed', cost: '+5.5 s re-encoded' });
  });
  it('a tempo section on a whole-track encode says so once', () => {
    const c = reviewCard(item({
      template: 'tempo_section', kind: 'review', whole_track: true, start_secs: 622.6, end_secs: 1180,
      numbers: { at_secs: 622.6, end_secs: 1180, ratio_label: '1/0.95', speed_shift_st: 0.89 },
      options: [
        { name: 'tempo', recommended: true, possible: true }, { name: 'resample', recommended: false, possible: true },
        { name: 'keep', recommended: false, possible: true }, { name: 'fill', recommended: false, possible: true },
      ],
    }));
    expect(c.found).toBe('Section 10:22.6–19:40 plays 5.26 % faster with the pitch kept (tempo-changed source).');
    expect(c.why).toBe('Fixing it by speed would shift the pitch 0.89 semitone.');
    expect(c.options.map((o) => o.label)).toEqual(['Tempo change', 'Speed change', 'Keep', 'Fill from original']);
    expect(c.note).toBe('the track is re-encoded once either way');
  });
  it('an unclear boundary offers dragging on the timeline', () => {
    const c = reviewCard(item({ template: 'unclear_boundary', kind: 'review', start_secs: 1180, end_secs: 1180, numbers: { at_secs: 1180 }, options: [{ name: 'accept', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 }] }));
    expect(c.title).toBe('Unclear boundary · 0:19:40.000');
    expect(c.options.map((o) => o.label)).toEqual(['Keep', 'Adjust — drag the boundary on the timeline']);
  });
  it('no internals in any template text', () => {
    const kinds = ['end_original_longer', 'start_original_longer', 'replacement', 'repeat_after_ad', 'cut', 'unclear_boundary', 'tempo_section', 'speed_unclear', 'promo_over_content', 'promo_over_dialogue', 'fundraising', 'long_credits', 'ad_cut', 'fill', 'promo_replaced', 'silence', 'speed_section', 'subtitle_region', 'qc_problem'];
    for (const t of kinds) {
      const c = reviewCard(item({ template: t, numbers: { at_secs: 10, secs: 2, past_secs: 3, dub_more_secs: 1, dub_secs: 4, ref_secs: 2, repeat_secs: 1, ratio_label: '25/24', ratio: 1.04, text: 'Click at 0:10.0' } }));
      for (const s of [c.title, c.found, c.why, ...c.options.map((o) => o.label)]) {
        expect(s).not.toMatch(/undefined|NaN|1:0\b|review:|_/);
      }
    }
  });
});

describe('accept all suggestions', () => {
  const items: ReviewItem[] = [
    item({ transcript: 'x', numbers: { at_secs: 601.2, secs: 30, category: 'channel promo' } }),
    item({
      key: 'm', template: 'promo_replaced', kind: 'mute', start_secs: 401, end_secs: 406.5, numbers: { at_secs: 401, secs: 5.5 },
      options: [{ name: 'confirm', recommended: true, possible: true, reencoded_secs: 5.78, delta_secs: 5.5 }, { name: 'reject', recommended: false, possible: true, reencoded_secs: 0.28, delta_secs: 0 }],
    }),
    item({ key: 'f', template: 'fill', kind: 'fill', start_secs: 0, end_secs: 0.25, numbers: { at_secs: 0, secs: 0.25 },
      options: [{ name: 'confirm', recommended: true, possible: true, reencoded_secs: 5.78, delta_secs: 0.28 }, { name: 'reject', recommended: false, possible: true, reencoded_secs: 5.5, delta_secs: 0 }] }),
    item({
      key: 'e', template: 'end_original_longer', kind: 'review', state: 'needs', start_secs: 1413, end_secs: 1420, numbers: { at_secs: 1413, past_secs: 7.1, dub_more_secs: 1.3 },
      options: [{ name: 'keep', recommended: true, possible: true, reencoded_secs: 5.78, delta_secs: 0 }, { name: 'fill', recommended: false, possible: true, reencoded_secs: 12.9, delta_secs: 7.1 }],
    }),
    item({ key: 'c', state: 'confirmed' }),
    item({ key: 'q', template: 'qc_problem', kind: 'qc', state: 'check', counts: false }),
  ];
  it('lists the suggestions with their option and cost; open decisions apart', () => {
    const s = acceptAll(items, false);
    expect(s.count).toBe(3);
    expect(s.title).toBe('Accept 3 suggestions?');
    expect(s.lines.map((l) => [l.text, l.cost])).toEqual([
      ['Cut 30 s ad at 10:01.2', 'nothing re-encoded'],
      ['Replace the promo at 6:41 with the original bed (5.5 s)', '+5.5 s re-encoded'],
      ['Fill 0.25 s intro from original', '+0.28 s re-encoded'],
    ]);
    expect(s.sentence).toBe('Accept 3 suggestions: cut 30 s ad at 10:01.2, replace the promo at 6:41 with the original bed (5.5 s), fill 0.25 s intro from original.');
    expect(s.open).toHaveLength(1);
    expect(s.open[0].option).toBe("Keep the dub's end");
    expect(s.totals).toBe('Re-encoded: Ukrainian MVO 5.78 s');
    expect(s.then).toBe('Render is offered once the open decision is made.');
  });
  it('the open decision joins when opted in', () => {
    const s = acceptAll(items, true);
    expect(s.count).toBe(4);
    expect(s.lines[3].text).toBe('Keep the end as the dub ends');
    expect(s.open).toHaveLength(0);
    expect(s.then).toBe('Render is offered next.');
  });
});

describe('render approval in words', () => {
  it('copy, re-encode, why, encoder, overwrite', () => {
    const f: RenderFit = {
      track: '1:0', name: 'Ukrainian MVO (StudioA)', format: 'AAC 2.0, 212 kbps', kind: 'same_fps', overwrites: true,
      encoder: { name: 'qaac', words: 'qaac', stand_in: false },
      plan: {
        whole_track: false, copied_secs: 1407.4, reencoded_secs: 5.78, percent: 0.41,
        pieces: [
          { start_secs: 401, end_secs: 406.5, secs: 5.5, why: 'original bed', edit: { kind: 'mute', at_secs: 401, secs: 5.5, intro: false } },
          { start_secs: 601.2, end_secs: 601.48, secs: 0.28, why: 'fill from original', edit: { kind: 'fill', at_secs: 601.2, secs: 0.25, intro: false } },
        ],
      },
    };
    expect(renderApproval(f)).toBe(
      'Copy 23:27.4 without re-encoding, re-encode 5.78 s (0.41 %) in 2 pieces (promo replaced with the original bed, fill from original) with qaac. The output replaces the previous render.',
    );
  });
});


describe('sync steps in Check', () => {
  const jump = item({
    key: 'review:7', template: 'sync_step', kind: 'sync', state: 'suggested', start_secs: 1338.7, end_secs: 1420,
    numbers: { at_secs: 1338.7, end_secs: 1420, kind: 'jump', offset_ms: 21.4, total_ms: 31, tolerance_ms: 20, frames: 1, words: '22:18.7–end: 21 ms earlier than the rest of its section (one AAC frame)' },
    options: [{ name: 'shift', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 }, { name: 'keep', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 }],
  });
  const unsure = item({
    key: 'review:8', template: 'sync_step', kind: 'sync', state: 'needs', start_secs: 58, end_secs: 146,
    numbers: { at_secs: 58, end_secs: 146, kind: 'unsure', total_ms: 87.8, tolerance_ms: 40, frames: 0, words: '0:58.0–2:26.0: flips between +28, +42 and +88 ms against the base — listen (often music or another mix)' },
    options: [{ name: 'keep', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 }],
  });
  it('says what was measured, with the options and their cost', () => {
    const c = reviewCard(jump);
    expect(c.title).toBe('Sync step · 0:22:18.700–0:23:40.000');
    expect(c.found).toBe('22:18.7–end: 21 ms earlier than the rest of its section (one AAC frame).');
    expect(c.why).toContain('Over the sync tolerance (20 ms)');
    expect(c.options.map((o) => [o.label, o.cost])).toEqual([['Shift by one audio frame', 'nothing re-encoded'], ['Keep as is', 'nothing re-encoded']]);
    const u = reviewCard(unsure);
    expect(u.why).toContain('listen before deciding');
    expect(u.options.map((o) => o.label)).toEqual(['Keep as is']);
    expect(keepReasonPrompt(jump)).toBe('Keep the sync of 22 as it is — why? (kept with the moment)'.replace('22', '22:18.7–end'));
  });
  it('a free improvement under the tolerance says it costs nothing', () => {
    const imp = item({
      key: 'review:9', template: 'sync_step', kind: 'sync', state: 'suggested', start_secs: 64.7, end_secs: 809.7,
      numbers: { at_secs: 64.7, end_secs: 809.7, kind: 'improve', offset_ms: 32.8, total_ms: 32.8, tolerance_ms: 40, frames: 2, words: '1:04.7–13:29.7: 33 ms earlier than the base; 2 whole AAC frames closer for free' },
      options: [{ name: 'shift', recommended: true, possible: true, reencoded_secs: 0, delta_secs: 0 }, { name: 'keep', recommended: false, possible: true, reencoded_secs: 0, delta_secs: 0 }],
    });
    const c = reviewCard(imp);
    expect(c.why).toContain('Within the sync tolerance (40 ms)');
    expect(c.why).toContain('0 s re-encoded');
    expect(c.options.map((o) => o.label)).toEqual(['Shift by 2 audio frames', 'Keep as is']);
  });
  it('Accept all applies only the jump fixes', () => {
    for (const needs of [false, true]) {
      const s = acceptAll([jump, unsure], needs);
      expect(s.count).toBe(1);
      expect(s.lines[0].text).toBe('Shift 22:18.7–23:40 by 1 audio frame');
      expect(s.sentence).toContain('(1 sync step fixed; 1 left to listen to)');
      expect(s.open).toHaveLength(1);
    }
  });
});
