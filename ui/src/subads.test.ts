import { describe, expect, it } from 'vitest';
import { highlight, qrCells, subAdAccept, subAdFound, subAdOption, subAdWhy, type SubAdNumbers } from './subads';
import { acceptLine, reviewCard } from './words';
import type { ReviewItem } from './model';

const promo: SubAdNumbers = {
  key: 'link@6-6', kind: 'link', text: 'Заходьте в наш канал: t.me/studioa — там усі новини!',
  matches: [{ kind: 'link', label: 'link · Telegram', shown: 't.me/studioa', cue: 7 }], category: 'telegram_promo', reason: '',
  suggested: 'delete', options: ['delete', 'trim', 'keep'], credits: false, banner: false, cues: [7], events: 1,
};

const item = (n: SubAdNumbers): ReviewItem => ({
  key: `subads:${n.key}`, track: '3:0', track_name: 'Ukrainian subtitles — Full', state: 'suggested', start_secs: 41.2, end_secs: 45.2,
  kind: 'sub_ad', template: 'subtitle_ad', numbers: n as unknown as Record<string, any>, counts: true,
  options: n.options.map((o) => ({ name: o, recommended: o === n.suggested, chosen: false, possible: true })) as ReviewItem['options'],
});

describe('subtitle ad cards', () => {
  it('words, options and no audio cost', () => {
    expect(subAdFound(promo)).toBe('Link · Telegram in cue 7.');
    expect(subAdWhy(promo)).toContain('only as credits at the end');
    expect(subAdWhy({ ...promo, credits: true })).toContain('Credits at the end are allowed');
    const c = reviewCard(item(promo));
    expect(c.title.startsWith('Link · ')).toBe(true);
    expect(c.options.map((o) => o.label)).toEqual(['Delete the cue', 'Trim just that part', 'Keep']);
    expect(c.options[0].cost).toBe('no audio cost');
    expect(c.options[2].cost).toBe('');
    expect(acceptLine(item(promo))).toMatch(/^Delete the subtitle link at /);
    expect(subAdOption('credit_block', 'delete')).toBe('Delete the whole block');
    expect(subAdAccept({ ...promo, suggested: 'trim', kind: 'payment' }, '0:23:30')).toBe('Trim the payment details out of the subtitle at 0:23:30');
  });

  it('highlights the match, draws the QR code', () => {
    const h = highlight(promo.text, promo.matches);
    expect(h.filter((p) => p.hit).map((p) => p.t)).toEqual(['t.me/studioa']);
    expect(h.map((p) => p.t).join('')).toBe(promo.text);
    const qr: SubAdNumbers = { ...promo, kind: 'qr', options: ['delete', 'keep'], matches: [{ kind: 'qr', label: 'QR code', shown: '600 drawing events', cue: 0 }], qr: { payload: null, modules: ['#.', '.#'], events: 600 } };
    expect(subAdFound(qr)).toBe('A QR code drawn with 600 drawing events.');
    // Removed by the scan itself: a decided card, revertible.
    const removed = { ...qr, action: 'delete', decided_by: 'auto' };
    expect(subAdFound(removed)).toBe('QR code removed (600 drawing events).');
    expect(subAdWhy(removed)).toContain('removed automatically');
    const c = reviewCard({ ...item(removed), state: 'confirmed' });
    expect(c.title.startsWith('QR code removed (600 drawing events) · ')).toBe(true);
    expect(c.options.map((o) => o.label)).toEqual(['Delete the QR code', 'Keep']);
    expect(c.found).not.toMatch(/reads|decod/i);
    expect(qrCells(qr.qr!.modules)).toEqual([[0, 0], [1, 1]]);
    expect(subAdFound({ ...qr, kind: 'credit_block', cues: [1, 2, 3], matches: [{ kind: 'qr', label: 'QR code', shown: '600 drawing events', cue: 0 }] })).toBe('A studio credit block of 3 cues with QR code.');
  });
});
