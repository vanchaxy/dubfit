// The Logs drawer and the ad corpus
// note on Review cards. Pure functions, tested in logs.test.ts.

import type { CorpusMark, LogLevel, LogLine } from './model';

const RANK: Record<LogLevel, number> = { error: 1, warn: 2, info: 3, debug: 4, trace: 5 };
export const LEVEL_WORD: Record<LogLevel, string> = { error: '× error', warn: '! warning', info: 'i info', debug: '· debug', trace: '· trace' };
export const LEVEL_CLS: Record<LogLevel, string> = { error: 'err', warn: 'warn', info: 'acc', debug: 'df-muted', trace: 'df-muted' };
/** The area chips the tab shows, and the log areas each covers. */
export const AREA_CHIPS: [string, string[]][] = [['tools', ['tools']], ['tasks', ['jobs']], ['MCP', ['mcp']], ['playback', ['playback', 'mpv']], ['project', ['project', 'app']], ['interface', ['ui-bridge']]];
/** Lines kept in the view. */
export const KEEP = 5000;

export function areaChip(area: string): string {
  return AREA_CHIPS.find(([, a]) => a.includes(area))?.[0] ?? area;
}

export interface LogView { level: LogLevel; areas: string[]; search: string; job: number | null }

export function visible(lines: LogLine[], v: LogView): LogLine[] {
  const max = RANK[v.level];
  const areas = v.areas.flatMap((c) => AREA_CHIPS.find(([n]) => n === c)?.[1] ?? [c]);
  const q = v.search.trim().toLowerCase();
  return lines.filter((l) => RANK[l.level] <= max
    && (!areas.length || areas.includes(l.area))
    && (v.job === null || l.job === v.job)
    && (!q || l.message.toLowerCase().includes(q)));
}

/** New lines merged into the kept ones (by sequence number, the newest
 * `KEEP`). */
export function merge(kept: LogLine[], incoming: LogLine[]): LogLine[] {
  const last = kept.length ? kept[kept.length - 1].seq : 0;
  const add = incoming.filter((l) => l.seq > last);
  const all = add.length ? kept.concat(add) : kept;
  return all.length > KEEP ? all.slice(all.length - KEEP) : all;
}

/** Paused: the view keeps the lines up to `frozenSeq`; the rest are
 * counted ("Paused · N new lines"). */
export function paused(lines: LogLine[], v: LogView, frozenSeq: number): { shown: LogLine[]; newLines: number } {
  const vis = visible(lines, v);
  const shown = vis.filter((l) => l.seq <= frozenSeq);
  return { shown, newLines: vis.length - shown.length };
}

/** `01:14:02.118` local time. */
export function clockMs(ms: number): string {
  const d = new Date(ms);
  const p = (n: number, w = 2) => String(n).padStart(w, '0');
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

/** The copy form of lines. */
export function linesText(lines: LogLine[]): string {
  return lines.map((l) => `${clockMs(l.ts_ms)} ${l.level.toUpperCase().padEnd(5)} ${l.area}${l.job ? ` [job ${l.job}]` : ''} ${l.message}`).join('\n');
}

const CATEGORY_WORDS: Record<string, string> = {
  voiceover_credit: 'voice-over credit', sponsor_ad: 'sponsor ad', website_visit: 'website promo', subscribe_request: 'subscribe request',
  telegram_promo: 'Telegram promo', social_media_promo: 'social media promo', donation_request: 'donation request',
  military_donation: 'military donation request', channel_promo: 'channel promo', other: 'other promo', none: 'not an ad',
};
/** The categories a saved ad can be corrected to (not "none": a rejected
 * candidate is "not an ad" by its decision). */
export const AD_CATEGORIES: [string, string][] = Object.entries(CATEGORY_WORDS).filter(([k]) => k !== 'none');
export function categoryWords(c: string): string {
  return CATEGORY_WORDS[c] ?? c.replace(/_/g, ' ');
}

/** The quiet line under a decided ad card, or null when not saved. */
export function corpusNote(m: CorpusMark | null | undefined): string | null {
  if (!m) return null;
  if (m.decision === 'not_an_ad') return `✓ Saved to ad corpus as "not an ad" · ${m.studio} — helps measure false alarms`;
  return `✓ Saved to ad corpus as ${categoryWords(m.category)} · ${m.studio}`;
}

/** Per-studio rows for Settings → Ads: the five biggest, the rest folded. */
export function studioRows(studios: { studio: string; entries: number; not_an_ad: number }[]): { studio: string; entries: number; not_an_ad: number }[] {
  if (studios.length <= 5) return studios;
  const rest = studios.slice(4);
  return [...studios.slice(0, 4), { studio: `Other (${rest.length} studios)`, entries: rest.reduce((a, s) => a + s.entries, 0), not_an_ad: rest.reduce((a, s) => a + s.not_an_ad, 0) }];
}

/** "38 MB". */
export function size(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${Math.round(bytes / (1024 * 1024))} MB`;
}
