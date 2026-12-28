// Short dub names in Check: the studio, never the
// file name, and one total for the re-encoded seconds with a per-dub table
// on click instead of one endless line. Pure, tested in dubname.test.ts.

import type { Budget } from '../editor/model';
import { shortName } from '../syncwords';

/** "StudioB" for "Ukrainian MVO (StudioB)" or a dub whose studio is known;
 * a file name in brackets gives the part after the episode
 * ("(Example.Show.S01E02.Студія.Приклад.mp4)" → "Студія Приклад"); a name
 * without brackets stays as it is. */
export function shortDub(name: string, studio?: string | null): string {
  if (studio && studio.trim()) return studio.trim();
  return shortName(name);
}

export interface BudgetRow { track: string; name: string; secs: number | null; percent: number | null; whole: boolean; words: string }

/** The status bar's one line and the table behind it: "Re-encoded 61.5 s
 * in 8 dubs · most: StudioB 4.3 %"; a dub re-encoded whole is named
 * ("· StudioD whole track"); "nothing" when no dub re-encodes. */
export function budgetSummary(budgets: Budget[], name: (b: Budget) => string): { line: string; rows: BudgetRow[] } {
  const rows: BudgetRow[] = budgets.map((b) => ({
    track: b.track, name: name(b), secs: b.reencoded_secs, percent: b.percent, whole: b.whole_track,
    words: b.whole_track ? 'once (whole track)' : b.reencoded_secs === null ? '…' : `${b.reencoded_secs.toFixed(2)} s (${(b.percent ?? 0).toFixed(2)} %)`,
  }));
  if (!rows.length) return { line: 'Re-encoded: —', rows };
  const whole = rows.filter((r) => r.whole);
  const parts = rows.filter((r) => !r.whole && (r.secs ?? 0) > 0);
  const pending = rows.some((r) => !r.whole && r.secs === null);
  const total = parts.reduce((a, r) => a + (r.secs ?? 0), 0);
  const most = [...parts].sort((a, b) => (b.percent ?? 0) - (a.percent ?? 0))[0];
  const n = parts.length;
  let line = n ? `Re-encoded ${+total.toFixed(1)} s in ${n} ${n === 1 ? 'dub' : 'dubs'}` : whole.length ? 'Re-encoded' : 'Re-encoded: nothing';
  if (most && n > 1) line += ` · most: ${most.name} ${+(most.percent ?? 0).toFixed(1)} %`;
  else if (most) line += ` (${+(most.percent ?? 0).toFixed(1)} %)`;
  if (whole.length) line += `${n ? ' ·' : ':'} ${whole.length === 1 ? `${whole[0].name} whole track` : `${whole.length} dubs whole`}`;
  if (pending) line += ' · …';
  return { line, rows };
}
