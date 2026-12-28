// Subtitle ad findings on Review: card words, the
// matched parts highlighted (card numbers already masked by the app), the
// option labels and the QR picture.

export interface SubAdMatch { kind: string; label: string; shown: string; cue: number }
export interface SubAdNumbers {
  key: string; kind: string; text: string; matches: SubAdMatch[]; category: string; reason: string;
  suggested: string; options: string[]; credits: boolean; banner: boolean; cues: number[]; events: number;
  /** `payload` is always null: QR codes are flagged by shape, never decoded. */
  qr?: { payload?: string | null; modules: string[]; events: number } | null; after?: string | null;
  action?: string; decided_by?: string | null;
}

export const SUB_KIND_TITLE: Record<string, string> = {
  promo: 'Promo cue',
  link: 'Link',
  payment: 'Payment details',
  qr: 'QR code',
  banner: 'Banner-style cue',
  credit_block: 'Credit block',
};

/** "link · Telegram", "bank card", "QR code · Monobank jar". */
export function matchSummary(x: SubAdNumbers): string {
  const labels = [...new Set((x.matches ?? []).filter((m) => m.kind !== 'keywords').map((m) => m.label))];
  if (!labels.length) return (x.matches ?? []).map((m) => m.label).join(', ') || x.category.replace(/_/g, ' ');
  return labels.join(', ');
}

/** What was found, in one sentence. */
export function subAdFound(x: SubAdNumbers): string {
  const cues = x.cues?.length ?? 0;
  switch (x.kind) {
    case 'qr': {
      const n = x.qr?.events ?? x.events;
      return x.action === 'delete' ? `QR code removed (${n} drawing events).` : `A QR code drawn with ${n} drawing events.`;
    }
    case 'credit_block':
      return `A studio credit block of ${cues} ${cues === 1 ? 'cue' : 'cues'} with ${matchSummary(x)}.`;
    default:
      return `${matchSummary(x).replace(/^./, (c) => c.toUpperCase())} in cue ${x.cues?.[0] ?? ''}.`.replace(' in cue .', '.');
  }
}

/** Why it matters (utp rules, page 4 §3.3). */
export function subAdWhy(x: SubAdNumbers): string {
  if (x.kind === 'credit_block') return 'A credit block that asks for support, shows payment details or a QR code is removed whole.';
  if (x.credits) return 'Credits at the end are allowed, but links and payment details are not — anywhere.';
  if (x.kind === 'qr')
    return x.decided_by === 'auto'
      ? 'A QR code is junk in a release (links are forbidden); removed automatically — Keep brings it back.'
      : 'A QR code is junk in a release (links are forbidden); it is removed by default.';
  return 'utp allows subtitle inserts only as credits at the end; links and payment details are forbidden everywhere.';
}

/** The card's kind title: a removed QR code says so. */
export function subAdTitle(x: SubAdNumbers): string {
  if (x.kind === 'qr' && x.action === 'delete') return `QR code removed (${x.qr?.events ?? x.events} drawing events)`;
  return SUB_KIND_TITLE[x.kind] ?? 'Subtitle finding';
}

/** An option's label for a finding of `kind`. */
export function subAdOption(kind: string, name: string): string {
  if (name === 'delete') return kind === 'qr' ? 'Delete the QR code' : kind === 'credit_block' ? 'Delete the whole block' : 'Delete the cue';
  if (name === 'trim') return kind === 'credit_block' ? 'Keep the credits, remove the QR code, links and payment details' : 'Trim just that part';
  if (name === 'keep') return 'Keep';
  return name;
}

/** The short line of Accept all. */
export function subAdAccept(x: SubAdNumbers, at: string): string {
  const what = (SUB_KIND_TITLE[x.kind] ?? 'subtitle finding').toLowerCase();
  if (x.suggested === 'trim') return `Trim the ${what} out of the subtitle at ${at}`;
  if (x.suggested === 'keep') return `Keep the subtitle ${what} at ${at}`;
  return `Delete the subtitle ${what} at ${at}`;
}

/** `text` split into parts, the matched ones marked (first occurrence of each match). */
export function highlight(text: string, matches: SubAdMatch[]): { t: string; hit: boolean }[] {
  const spans: [number, number][] = [];
  for (const m of matches ?? []) {
    if (!m.shown || m.kind === 'keywords' || m.kind === 'qr') continue;
    const i = text.indexOf(m.shown);
    if (i >= 0 && !spans.some(([a, b]) => i < b && a < i + m.shown.length)) spans.push([i, i + m.shown.length]);
  }
  spans.sort((a, b) => a[0] - b[0]);
  const out: { t: string; hit: boolean }[] = [];
  let k = 0;
  for (const [a, b] of spans) {
    if (a > k) out.push({ t: text.slice(k, a), hit: false });
    out.push({ t: text.slice(a, b), hit: true });
    k = b;
  }
  if (k < text.length) out.push({ t: text.slice(k), hit: false });
  return out;
}

/** The dark cells of a QR picture (`#` rows) as [x, y]. */
export function qrCells(modules: string[]): [number, number][] {
  const out: [number, number][] = [];
  modules.forEach((row, y) => [...row].forEach((c, x) => { if (c === '#') out.push([x, y]); }));
  return out;
}
