// Task timing: the step and "x of ~y", the
// tool's own progress, elapsed and time left (live, else this computer's
// history of the kind), and slow vs stuck. Pure: tested in
// jobtiming.test.ts.

/** A tool's progress inside a job step (`JobRecord.detail`). */
export interface JobDetail { tool: string; fraction?: number | null; done?: number | null; total?: number | null; unit?: string | null; rate?: number | null; at_ms: number }
/** This computer's history of one kind of job (`job_times`). */
export interface KindTimes { median_secs: number; runs: number; stages?: number | null; rates?: Record<string, number> }

export interface TimingJob {
  kind: string; state: string; progress: number; message: string; started_ts?: number | null; created_ts: number;
  stages?: { name: string }[]; detail?: JobDetail | null; updated_ms?: number | null;
}

/** No progress for this long: "maybe stuck". */
export const STUCK_SECS = 5 * 60;

const dur = (s: number) => (s < 60 ? `${Math.max(1, Math.round(s))} s` : s < 3600 ? `${Math.round(s / 60)} min` : `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`);

/** "whisper 312 of 1500 s · 4.6 audio s/s", "qaac 45 %", "ffmpeg 120 s". */
export function detailWords(d: JobDetail | null | undefined): string {
  if (!d) return '';
  const unit = d.unit === 's' ? ' s' : d.unit ? ` ${d.unit}` : '';
  let w = d.tool;
  if (d.done != null && d.total) w += ` ${Math.round(d.done)} of ${Math.round(d.total)}${unit}`;
  else if (d.fraction != null) w += ` ${Math.round(d.fraction * 100)} %`;
  else if (d.done != null) w += ` ${Math.round(d.done)}${unit}`;
  if (d.rate != null && d.rate > 0) w += ` · ${d.rate.toFixed(1)} ${d.unit === 's' ? 'audio s/s' : `${d.unit ?? ''}/s`}`;
  return w;
}

/** Seconds left: the tool's own rate, else the job's fraction, else the
 * kind's history minus what has run. Null when nothing can tell. */
export function secondsLeft(j: TimingJob, nowMs: number, h?: KindTimes | null): number | null {
  const el = elapsedSecs(j, nowMs);
  if (j.state === 'queued') return h ? h.median_secs : null;
  const d = j.detail;
  // The tool's own estimate covers its step only; with the history it
  // also counts the rest of the job.
  let live: number | null = null;
  if (j.progress >= 0.05 && j.progress < 1 && el >= 5) live = (el * (1 - j.progress)) / j.progress;
  if (d && d.done != null && d.total && d.rate && d.rate > 0) {
    const step = Math.max(0, (d.total - d.done) / d.rate);
    live = live == null ? step : Math.max(live, step);
  }
  if (h && h.runs >= 2 && j.progress < 0.2) {
    const hist = Math.max(0, h.median_secs - el);
    return live == null ? hist : Math.max(hist, Math.min(live, h.median_secs * 2));
  }
  return live;
}

export function elapsedSecs(j: TimingJob, nowMs: number): number {
  return Math.max(0, nowMs / 1000 - (j.started_ts ?? j.created_ts));
}

/** The pace: `ok`, `slow` (still reporting, under half the usual rate, or
 * twice the usual time) or `stuck` (nothing reported for 5 min). */
export function pace(j: TimingJob, nowMs: number, h?: KindTimes | null): { state: 'ok' | 'slow' | 'stuck'; words: string } {
  if (j.state !== 'running') return { state: 'ok', words: '' };
  const last = Math.max(j.detail?.at_ms ?? 0, j.updated_ms ?? 0, (j.started_ts ?? j.created_ts) * 1000);
  const quiet = (nowMs - last) / 1000;
  if (quiet >= STUCK_SECS) return { state: 'stuck', words: `No progress for ${Math.floor(quiet / 60)} min — maybe stuck` };
  const usual = j.detail && h?.rates?.[j.detail.tool];
  if (j.detail?.rate && usual && j.detail.rate < usual * 0.5) return { state: 'slow', words: `Slow — the GPU or CPU is busy (${j.detail.rate.toFixed(1)} vs usually ${usual.toFixed(1)}); still working` };
  if (h && h.runs >= 2 && elapsedSecs(j, nowMs) > 2 * h.median_secs && quiet < 60) return { state: 'slow', words: `Slow — running ${dur(elapsedSecs(j, nowMs))}, usually ${dur(h.median_secs)}; still working` };
  return { state: 'ok', words: '' };
}

/** The step line: "Ads · step 3 of ~7 · whisper 312 of 1500 s · 4.6 audio s/s". */
export function stepWords(j: TimingJob, h?: KindTimes | null): string {
  const n = Math.max(1, j.stages?.length ?? 1);
  const of = h?.stages && h.stages >= n ? ` of ~${h.stages}` : '';
  const parts = [j.message || j.kind, `step ${n}${of}`];
  const d = detailWords(j.detail);
  if (d) parts.push(d);
  return parts.join(' · ');
}

/** Elapsed and left in words: "3 min · about 4 min left", "usually ~6 min". */
export function timeWords(j: TimingJob, nowMs: number, h?: KindTimes | null): string {
  if (j.state === 'queued') return h && h.runs >= 1 ? `usually ~${dur(h.median_secs)}` : '';
  const left = secondsLeft(j, nowMs, h);
  const el = dur(elapsedSecs(j, nowMs));
  return left == null ? el : `${el} · about ${dur(left)} left`;
}
