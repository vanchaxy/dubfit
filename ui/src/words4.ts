// Words of the Season dashboard, Settings → Tools, the Tasks drawer
// and the short track names of the editor and step headers, built
// from the core's facts (season_status / season_info, tools_status, jobs).

import { secs } from './words';
import { stepLabel } from './homewords';
import type { Approval } from './model';

// ------------------------------------------------------------ short names

const MEDIA_EXT = /\.(mkv|mka|mp4|m4a|ac3|eac3|ec3|aac|dts|dtshd|thd|flac|wav|opus|srt|ass|ssa|sup|mks)$/i;
const NOISE = new Set([
  'ukr', 'ua', 'uk', 'eng', 'en', 'jpn', 'jap', 'ja', 'rus', 'ru', 'und', 'dub', 'mvo', 'dvo', 'svo', 'avo', 'line',
  'bdrip', 'bdremux', 'remux', 'webrip', 'web', 'dl', 'webdl', 'hdtv', 'dvdrip', 'bluray', 'x264', 'x265', 'h264', 'h265', 'hevc', 'avc',
  'aac', 'ac3', 'eac3', 'dts', 'flac', 'truehd', 'atmos', 'audio', 'sub', 'subs', 'forced', 'full', 'sdh',
]);

const tokens = (s: string) => s.replace(MEDIA_EXT, '').split(/[\s._\-[\]()'’]+/).filter(Boolean);

/** A track name without the file it came from: "Ukrainian MVO (Example S01E02
 * ukr MVO StudioA.mkv)" → "Ukrainian MVO (StudioA)"; tokens shared with
 * the base file, episode numbers, languages, voice-over types and release
 * words are dropped. Names without a file in brackets stay as they are. */
export function trackLabel(name: string, baseFile?: string | null): string {
  const m = /^(.*) \(([^()]+)\)$/.exec(name);
  if (!m || !MEDIA_EXT.test(m[2])) return name;
  const base = new Set(tokens(baseFile ?? '').map((t) => t.toLowerCase()));
  const head = m[1];
  const headWords = new Set(head.toLowerCase().split(/\s+/));
  const left = tokens(m[2]).filter((t) => {
    const l = t.toLowerCase();
    return !NOISE.has(l) && !base.has(l) && !headWords.has(l) && !/^s\d+e\d+$/i.test(t) && !/^e?\d{1,3}$/i.test(t) && !/^\d{3,4}p$/i.test(t) && !/^(19|20)\d\d$/.test(t);
  });
  return left.length ? `${head} (${left.join(' ')})` : head;
}

// ------------------------------------------------------------ season

export interface SeasonException { kind: string; message: string; track?: string | null; at_secs?: number | null }
export interface EpisodeRow {
  id: string; project: string; status: string; files: Record<string, string>; template_version?: number | null;
  exceptions: number; exception_list: SeasonException[]; review_open: number; reencoded_secs?: number | null; reencoded_whole?: boolean; budget_pct?: number | null;
  qc?: string | null; final_sync_ms?: number | null; muxed?: string | null; ambiguities: string[];
  /** Every review item ("3 of 11") and the workflow step. */
  review_total?: number; step?: { current: number; id: string } | null;
}
export interface SeasonGroup { name: string; role: 'base' | 'extra'; dir?: string | null; files: string[]; pattern?: string | null }
export interface SeasonInfo {
  path: string; name: string; groups: SeasonGroup[];
  episodes: { id: string; files: Record<string, { path: string; matched_by: string }>; project: string; project_exists: boolean; ambiguities: string[] }[];
  unmatched: string[]; templates: { version: number; from: string; created_at?: number }[]; active_template?: number | null;
}

export type EpState = 'muxed' | 'applying' | 'attn' | 'ready' | 'rendered' | 'not' | 'error';

/** An episode's status: glyph, class and words. */
export function episodeState(r: EpisodeRow, job?: { progress: number } | null, pending = false): { state: EpState; glyph: string; cls: string; words: string } {
  if (job) return { state: 'applying', glyph: '▸', cls: 'acc', words: `Applying template · ${Math.round(job.progress * 100)}%` };
  switch (r.status) {
    case 'muxed': return { state: 'muxed', glyph: '✓', cls: 'ok', words: 'Muxed' };
    case 'rendered': return { state: 'rendered', glyph: '●', cls: 'acc', words: pending ? 'Rendered · waits for approval' : 'Rendered · mux next' };
    case 'ready': return { state: 'ready', glyph: '●', cls: 'acc', words: pending ? 'Ready · waits for approval' : 'Ready to render' };
    case 'review': return { state: 'attn', glyph: '!', cls: 'warn', words: 'Needs attention' };
    case 'error': return { state: 'error', glyph: '×', cls: 'err', words: "Can't open the episode" };
    case 'applied': return { state: 'ready', glyph: '●', cls: 'acc', words: 'Template applied' };
    case 'new': return { state: 'not', glyph: '○', cls: '', words: 'Project created · not started' };
    default: return { state: 'not', glyph: '○', cls: '', words: 'Matched · not started' };
  }
}

/** An exception in words, without review ids. */
export function exceptionWords(x: SeasonException): string {
  let m = x.message.replace(/^#\d+\s+/, '').replace(/\s*\[(Ask|ask|auto|Auto)\]\s*$/, '').trim();
  m = m.charAt(0).toUpperCase() + m.slice(1);
  if (x.kind === 'files' && !/add|drop/i.test(m)) m += ' — add it or drop the track';
  if ((x.kind === 'review' || x.kind === 'ads') && !/decide|check/i.test(m)) m += ' — decide';
  return m;
}

export function reencodedWords(r: EpisodeRow): string {
  if (r.reencoded_whole) return 'whole track (speed change)';
  if (r.reencoded_secs == null) return '—';
  if (r.reencoded_secs <= 0) return 'nothing';
  return `${secs(r.reencoded_secs)}${r.budget_pct != null ? ` (${r.budget_pct.toFixed(2)} %)` : ''}`;
}

export function qcWords(qc?: string | null): { text: string; cls: string } {
  if (!qc) return { text: '—', cls: 'df-muted' };
  const q = qc.toLowerCase();
  if (q === 'pass') return { text: '✓ pass', cls: 'ok' };
  if (q === 'info') return { text: '✓ pass (notes)', cls: 'ok' };
  if (q === 'warn') return { text: '! warnings', cls: 'warn' };
  if (q === 'fail') return { text: '× failed', cls: 'err' };
  return { text: qc, cls: '' };
}

export function syncWords(ms?: number | null): string {
  if (ms == null) return '—';
  return `${ms < 0 ? '−' : '+'}${Math.abs(ms).toFixed(1)} ms`;
}

const plural = (n: number, one: string, many = one + 's') => `${n} ${n === 1 ? one : many}`;

/** The dashboard's line under the title. */
export function seasonLine(states: EpState[]): string {
  const c = (s: EpState) => states.filter((x) => x === s).length;
  const parts: string[] = [];
  if (c('muxed')) parts.push(`${c('muxed')} muxed`);
  if (c('applying')) parts.push(`${c('applying')} applying`);
  if (c('attn')) parts.push(`${c('attn')} need attention`);
  if (c('ready') + c('rendered')) parts.push(`${c('ready') + c('rendered')} ready`);
  if (c('error')) parts.push(`${c('error')} can't open`);
  if (c('not')) parts.push(`${c('not')} not started`);
  return parts.join(' · ') || 'No episodes matched yet';
}

/** The Step column: "4 Check", "✓ 6 Mux", "waiting", "applying · 40 %". */
export function stepWords(r: EpisodeRow, job?: { progress: number } | null): { text: string; cls: string } {
  if (job) return { text: `applying · ${Math.round(job.progress * 100)} %`, cls: 'acc' };
  if (r.status === 'muxed') return { text: '✓ 6 Mux', cls: 'ok' };
  if (r.status === 'error') return { text: "× can't open", cls: 'err' };
  if (!r.step) return { text: 'waiting', cls: 'df-muted' };
  const n = Number(stepLabel(r.step.current).split(' ')[0]);
  return { text: stepLabel(r.step.current), cls: n === 4 ? 'chk' : 'acc' };
}

/** Open in Check: "3 of 11", "0", "—" without a project. */
export function openWords(r: EpisodeRow): string {
  if (!r.step && !r.template_version && !r.review_open) return '—';
  const total = r.review_total ?? r.review_open;
  return total ? `${r.review_open} of ${total}` : '0';
}

/** The Exceptions column: the first in words ("1 dub missing", "× StudioD
 * unmatched"), "—" when none. */
export function exceptionCell(r: EpisodeRow): { text: string; cls: string; more: number } {
  const first = r.exception_list[0];
  if (first) return { text: exceptionWords(first), cls: first.kind === 'qc' ? 'err' : 'warn', more: r.exceptions - 1 };
  if (r.ambiguities[0]) return { text: `Unclear match: ${r.ambiguities[0]}`, cls: 'warn', more: r.ambiguities.length - 1 };
  return { text: '—', cls: 'df-muted', more: 0 };
}

/** QC · MediaInfo: "✓ pass · MediaInfo", "× failed", "—". */
export function qcMiWords(r: EpisodeRow): { text: string; cls: string; mediainfo: boolean } {
  const q = qcWords(r.qc);
  return { text: r.status === 'muxed' && q.text !== '—' ? `${q.text} · MediaInfo` : r.status === 'muxed' ? 'MediaInfo' : q.text, cls: q.cls, mediainfo: r.status === 'muxed' };
}

/** A group's count: "12 of 13" episodes have its file. */
export function groupCount(g: SeasonGroup, info: SeasonInfo): { text: string; ok: boolean } {
  const n = info.episodes.length;
  const has = info.episodes.filter((e) => e.files[g.name]).length;
  return { text: `${has} of ${n}`, ok: has === n };
}

/** Files no episode took, each with the group it most likely belongs to
 * (the group whose folder holds it), for Assign…. */
export function unplacedRows(info: SeasonInfo): { path: string; name: string; group: string | null }[] {
  const norm = (p: string) => p.replace(/[\\/]+/g, '/').replace(/\/$/, '').toLowerCase();
  return info.unmatched.map((p) => {
    const dir = norm(p).split('/').slice(0, -1).join('/');
    const g = info.groups.find((x) => (x.dir && norm(x.dir) === dir) || x.files.some((f) => norm(f) === norm(p)));
    return { path: p, name: p.split(/[\\/]/).pop() ?? p, group: g?.name ?? null };
  });
}

/** The episode a request belongs to (its plain words name the episode or
 * its project). */
export function approvalEpisode(a: Approval, rows: Pick<EpisodeRow, 'id' | 'project'>[]): string | undefined {
  const s = `${a.summary ?? ''} ${JSON.stringify(a.plain ?? {})}`;
  return rows.find((r) => s.includes(r.id) || (r.project && s.includes(r.project.split(/[\\/]/).pop()!.replace(/\.dubfit$/, ''))))?.id;
}

/** What a pending request does, in words. */
export function approvalWhat(a: Approval): string {
  const p = a.plain ?? {};
  if (p.what === 'render_batch') {
    const fs = (p.renders ?? []) as { plan?: { reencoded_secs?: number | null } }[];
    const re = fs.reduce((x, f) => x + (f.plan?.reencoded_secs ?? 0), 0);
    return `Render ${fs.length} ${fs.length === 1 ? 'dub' : 'dubs'} · ${re > 0 ? `${secs(re)} re-encoded` : 'nothing re-encoded'}`;
  }
  if (p.what === 'render' && p.render) {
    const re = p.render.plan?.reencoded_secs ?? 0;
    return `Render ${p.render.name} · ${re > 0 ? `${secs(re)} re-encoded` : 'nothing re-encoded'}`;
  }
  if (p.what === 'mux') return `Mux ${p.file_name ?? 'the release file'}`;
  if (p.what === 'overwrite') return `Replace ${p.file_name ?? 'a file'}`;
  if (p.what === 'delete') return p.text ?? 'Delete files';
  return a.op.replace(/_/g, ' ');
}

/** The "Approve all pending (N)…" dialog's rows: episode, what, who. */
export function approveAllRows(list: Approval[], rows: Pick<EpisodeRow, 'id' | 'project'>[]): { id: number; episode: string; what: string; who: string }[] {
  return list
    .filter((a) => a.state === 'pending')
    .map((a) => ({ id: a.id, episode: approvalEpisode(a, rows) ?? '—', what: approvalWhat(a), who: a.actor === 'mcp' ? 'asked by Claude' : 'your request' }))
    .sort((a, b) => a.episode.localeCompare(b.episode) || a.id - b.id);
}

/** What a template carries, in words (the template card). */
export function templateCarries(t: any): string[] {
  if (!t) return [];
  const out: string[] = [];
  const layout = t.layout ?? [];
  if (layout.length) out.push(`Track layout and roles (${plural(layout.length, 'track')})`);
  const subs = layout.map((p: any) => p.sub_method).filter(Boolean);
  if (subs.length) out.push(`subtitle method (${[...new Set(subs)].join(', ')})`);
  const enc = t.encode?.encoder ?? t.encode?.name;
  out.push(`encode settings${enc ? ` (${enc})` : ''}`);
  if (t.naming) out.push('naming scheme');
  const ads = t.ads?.categories ?? t.decisions?.filter?.((d: any) => d.kind === 'ad');
  if (ads?.length) out.push('ad decisions by category');
  const dec = Array.isArray(t.decisions) ? t.decisions.length : 0;
  if (dec) out.push(`${plural(dec, 'review decision')} by kind`);
  const psr = t.thresholds?.min_psr ?? t.thresholds?.min_segment_psr;
  out.push(`thresholds${psr ? ` (sections below ${Number(psr).toFixed(1)} confidence are flagged)` : ''}`);
  if (t.signatures?.length) out.push(`${plural(t.signatures.length, 'known promo')} by fingerprint`);
  return out;
}

export const MEASURED_AGAIN = ['Offsets, sections and cuts', 'Speed, fills and gains', 'Ad positions and text (known ads by their fingerprint)', 'Loudness and QC', 'MediaInfo'];

// ------------------------------------------------------------ tools

export interface ToolRow {
  tool: string; package: string; requirement: 'required' | 'optional' | string; status: 'ok' | 'outdated' | 'missing' | 'broken' | string;
  origin?: string | null; path?: string | null; version?: string | null; pinned_version?: string | null; caveats: [string, string][]; override_path?: string | null;
}
export interface ToolReceipt { version: string; source: string; verified: string; size: number; sha256: string; installed_at: number }
export interface ToolOutcome { state: 'installed' | 'failed' | 'mismatch' | 'network' | 'cancelled' | string; message: string; version?: string | null; ts: number; job_id?: number | null }
export interface ToolUpdate { current: string; latest?: string | null; newer: boolean; published?: string | null; notes?: string | null; url?: string | null; size?: number | null; sha256?: string | null; installable: boolean; error?: string | null }
export interface ToolPackage {
  name: string; version: string; url: string; homepage: string; size?: number | null; license: string; sha256: string; sha256_source?: string | null;
  sha1?: string; verification?: 'sha256' | 'sha1' | 'size' | string | null;
  installable: boolean; not_installable?: string | null; optional: boolean; notes?: string | null;
  download_page?: string | null; instructions?: string | null; github?: string | null;
  installed?: ToolReceipt | null; last?: ToolOutcome | null; update?: ToolUpdate | null;
  /** qaac: Apple's installer "Get Apple DLLs" downloads (its unversioned link; not pinned). */
  apple_dlls?: ToolAppleInstaller | null;
}
export interface ToolAppleReceipt { itunes_version?: string | null; url: string; size: number; sha256: string; dlls: string[]; installed_at: number }
export interface ToolAppleInstaller { url: string; host: string; installed?: ToolAppleReceipt | null }
export interface ToolsStatus { tools_dir: string; tools: ToolRow[]; packages: ToolPackage[]; blocking: string[]; video_tools?: string | null }

/** Name, purpose and what a missing package blocks. */
export const PACKAGE_WORDS: Record<string, { name: string; what: string; blocks: string; folder?: boolean }> = {
  ffmpeg: { name: 'ffmpeg, ffprobe', what: 'Reading, decoding and analysis', blocks: 'Blocks: reading files, Sync, Render and the checks — almost everything.', folder: true },
  mkvtoolnix: { name: 'MKVToolNix', what: 'Reading MKV files, muxing, statistics tags', blocks: 'Blocks: reading MKV sources and Mux.', folder: true },
  eac3to: { name: 'eac3to', what: 'DTS and lossless decoding and encoding', blocks: 'Blocks: DTS and lossless dubs (decoding and DTS patches).' },
  deew: { name: 'deew', what: 'Drives the Dolby encoder', blocks: 'Blocks: Render of AC-3 / E-AC-3 tracks and compatibility copies.' },
  dee: { name: 'Dolby encoder (DEE)', what: "AC-3 / E-AC-3 output. Can't be downloaded — point to your own DEE 6.7 folder.", blocks: 'Blocks: Render of AC-3 / E-AC-3 tracks and compatibility copies.', folder: true },
  dee_shim: { name: 'dee_shim', what: 'Helps deew with TrueHD (DRC none, 96 kHz), 5.0 and 7.1 encodes', blocks: 'Blocks: those TrueHD, 5.0 and 7.1 Dolby encodes.' },
  truehdd: { name: 'truehdd', what: 'TrueHD decoding (Atmos sources)', blocks: 'Blocks: TrueHD and Atmos dubs.' },
  mediainfo: { name: 'MediaInfo', what: 'Reads the final file: After the mux, the cross-check, the MKV check', blocks: "Blocks: After the mux's read-back and cross-check, and MediaInfo in the MKV check." },
  mpv: { name: 'Video preview (libmpv)', what: 'Video in Check. Everything else works without it.', blocks: 'Check shows still frames instead of video.' },
  qaac: { name: 'qaac', what: 'AAC re-encoding of fills, mutes and speed changes', blocks: 'Blocks: Render of AAC tracks.' },
  sox: { name: 'sox', what: 'High-quality speed and tempo changes', blocks: 'Blocks: speed and tempo changes.' },
  whisper: { name: 'Speech recognition (whisper)', what: 'Finding promos by speech; subtitle alignment to speech. Never makes subtitle text.', blocks: 'Blocks: ad detection by speech and subtitle sync to speech.', folder: true },
};

export interface PackageRow { package: string; name: string; what: string; blocks: string; folder: boolean; required: boolean; tools: ToolRow[]; status: string; version?: string | null; pinned?: string | null; origin?: string | null; path?: string | null; override?: string | null; caveats: { warn: boolean; text: string }[]; pkg?: ToolPackage }

const RANK: Record<string, number> = { ok: 0, outdated: 1, partial: 1, missing: 2, broken: 3 };

/** Tools grouped by package (ffmpeg + ffprobe, the three mkvtoolnix
 * programs), worst status first within the package. */
export function packageRows(st: ToolsStatus): PackageRow[] {
  const by = new Map<string, ToolRow[]>();
  for (const t of st.tools) by.set(t.package, [...(by.get(t.package) ?? []), t]);
  return [...by.entries()].map(([pkg, ts]) => {
    const worst = [...ts].sort((a, b) => (RANK[b.status] ?? 0) - (RANK[a.status] ?? 0))[0];
    const w = PACKAGE_WORDS[pkg] ?? { name: pkg, what: '', blocks: '' };
    return {
      package: pkg, name: w.name, what: w.what, blocks: w.blocks, folder: !!w.folder || ts.length > 1,
      required: ts.some((t) => t.requirement === 'required'), tools: ts, status: worst.status,
      version: ts[0].version, pinned: ts[0].pinned_version, origin: worst.origin ?? ts[0].origin, path: worst.path ?? ts[0].path,
      override: ts.find((t) => t.override_path)?.override_path ?? null,
      caveats: [...new Map(ts.flatMap((t) => t.caveats.map(([l, x]) => [x, { warn: l === 'warning', text: x }] as const))).values()],
      pkg: st.packages.find((p) => p.name === pkg),
    };
  });
}

/** Where a running install job is for a package: its stage and percent. */
export interface InstallNow { job: number; stage: 'downloading' | 'verifying' | 'extracting' | 'checking' | 'queued'; percent: number }

/** The package's part of the running `tools_install` job, if any. */
export function installNow(jobs: { id: number; kind: string; state: string; label: string; message: string; progress: number }[], pkg: string): InstallNow | null {
  const of = (label: string) => {
    const apple = /^Get Apple DLLs for ([\w-]+)$/.exec(label);
    return apple ? [apple[1]] : label.replace(/^Get tools:\s*/, '').split(/,\s*/);
  };
  const j = jobs.find((x) => x.kind === 'tools_install' && (x.state === 'running' || x.state === 'queued') && of(x.label).includes(pkg));
  if (!j) return null;
  const m = /^([\w-]+): (downloading|verifying|extracting|checking)$/.exec(j.message ?? '');
  if (!m || m[1] !== pkg) return { job: j.id, stage: 'queued', percent: 0 };
  return { job: j.id, stage: m[2] as InstallNow['stage'], percent: Math.round((j.progress ?? 0) * 100) };
}

/** A package's status in words, with its glyph and class: a running
 * install first, then the last install's failure, then health. */
export function toolStatusWords(r: PackageRow, now?: InstallNow | null): { text: string; cls: string; sub?: string; bar?: number } {
  if (now) {
    switch (now.stage) {
      case 'downloading': return { text: `↓ Downloading · ${now.percent} %`, cls: 'acc', bar: now.percent };
      case 'verifying': return { text: 'Verifying checksum…', cls: 'acc', bar: 100 };
      case 'extracting': return { text: 'Extracting…', cls: 'acc', bar: 100 };
      case 'checking': return { text: 'Checking the version…', cls: 'acc', bar: 100 };
      default: return { text: '○ Waiting to download', cls: 'df-muted' };
    }
  }
  const last = r.pkg?.last;
  if (last && last.state === 'mismatch' && r.status !== 'ok') return { text: '■ Blocked', cls: 'err', sub: "Checksum mismatch — the download isn't the pinned file. Not installed." };
  if (last && (last.state === 'failed' || last.state === 'network' || last.state === 'refused') && r.status !== 'ok') return { text: '× Failed', cls: 'err', sub: failedWords(last) };
  switch (r.status) {
    case 'ok': return { text: r.pkg?.last?.state === 'installed' ? '✓ Installed' : '✓ Ready', cls: 'ok' };
    case 'outdated': return { text: '! Outdated', cls: 'warn' };
    case 'partial': return { text: '! Partly installed', cls: 'warn' };
    case 'broken': return { text: '× Not working', cls: 'err' };
    default: return r.required ? { text: '× Missing', cls: 'err' } : { text: '○ Not installed', cls: 'df-muted' };
  }
}

/** A failed install's reason in a few words. */
export function failedWords(o: ToolOutcome): string {
  const m = o.message;
  if (o.state === 'refused') {
    const site = /^(\S+) refused/.exec(m)?.[1];
    return `${site === 'videohelp.com' ? 'VideoHelp' : site ?? 'The site'} refused the download for now — try again later, or Install from a file…`;
  }
  const cut = /got (\d+) of (\d+) bytes/.exec(m);
  if (cut) return `connection lost at ${Math.floor((Number(cut[1]) / Number(cut[2])) * 100)} %`;
  if (o.state === 'network') return /404|not found/i.test(m) ? 'the download is no longer there (HTTP 404)' : 'could not download (network)';
  if (/does not start/.test(m)) return "the new copy doesn't start; the old one is kept";
  if (/not in the archive/.test(m)) return "the archive doesn't hold the expected files";
  if (/inside the install folder/.test(m)) return 'your own copy is in that folder; not replaced';
  if (/space|os error 112/i.test(m)) return 'the disk is full';
  return m.length > 90 ? `${m.slice(0, 90)}…` : m;
}

/** The one action that fixes a row. */
export type ToolAction = 'cancel' | 'get' | 'retry' | 'redownload' | 'update' | 'apple-get' | 'apple' | 'from-file' | 'dee' | null;
export function toolAction(r: PackageRow, now?: InstallNow | null): ToolAction {
  if (now) return 'cancel';
  if (r.package === 'dee') return r.status === 'ok' ? null : 'dee';
  const p = r.pkg;
  if (!p) return null;
  if (!p.installable) return r.status === 'ok' && !r.caveats.some((c) => c.warn) ? null : 'from-file';
  if (r.status === 'partial' && r.package === 'qaac') return p.apple_dlls ? 'apple-get' : 'apple';
  if (r.status !== 'ok' && r.status !== 'outdated') {
    if (p.last?.state === 'mismatch') return 'redownload';
    if (p.last && ['failed', 'network', 'cancelled', 'refused'].includes(p.last.state)) return 'retry';
    return 'get';
  }
  if (p.update?.newer && p.update.installable) return 'update';
  if (r.status === 'outdated') return 'get';
  return null;
}

export const ACTION_WORD: Record<Exclude<ToolAction, null>, string> = {
  cancel: 'Cancel', get: 'Get', retry: 'Retry', redownload: 'Re-download', update: 'Update', 'apple-get': 'Get Apple DLLs', apple: 'Add Apple DLLs from a folder…', 'from-file': 'Install from a file…', dee: 'I have it, locate…',
};

/** "Get Apple DLLs (about 200 MB download)": Apple's link names no
 * version, so the size isn't known before the download. */
export function appleGetLabel(a?: ToolAppleInstaller | null): string {
  return a ? 'Get Apple DLLs (about 200 MB download)' : ACTION_WORD['apple-get'];
}

/** Secondary buttons beside the main action: the folder way for Apple's
 * DLLs, Install from a file… after a refused download. */
export function toolSecondary(r: PackageRow, act: ToolAction): ('apple' | 'from-file')[] {
  const out: ('apple' | 'from-file')[] = [];
  if (act === 'apple-get') out.push('apple');
  if (act !== 'cancel' && act !== 'from-file' && r.pkg?.last?.state === 'refused') out.push('from-file');
  return out;
}

/** How the download is checked, in words. */
export function verifyWords(p: ToolPackage): string {
  switch (p.verification) {
    case 'sha256': {
      const src = p.sha256_source;
      // A hash the developers computed from an approved download (no
      // published checksum) says so rather than "from".
      return `SHA-256 pinned in the app${src ? (src.startsWith('computed') ? ` — ${src}` : ` (from ${src})`) : ''}`;
    }
    case 'sha1': return 'SHA-1 published by its download site, and its exact size';
    case 'size': return 'its exact size (the site publishes no checksum), the archive check and a version check';
    default: return 'not verifiable';
  }
}

/** Packages that can be downloaded now (one click, and missing, broken,
 * outdated or failed). */
export function downloadable(rows: PackageRow[]): PackageRow[] {
  return rows.filter((r) => r.pkg?.installable && r.status !== 'ok' && r.status !== 'partial');
}

/** Updates that can be installed (newer, with a published checksum). */
export function updatesReady(rows: PackageRow[]): PackageRow[] {
  return rows.filter((r) => r.pkg?.update?.newer && r.pkg.update.installable && r.status !== 'missing');
}

/** The first-run summary: every package to download (whisper, 1.4 GB,
 * unticked), Apple's DLLs for qaac when the table names Apple's installer
 * (ticked, after qaac in the same job), and the manual steps. */
export interface FirstRun { downloads: { row: PackageRow; checked: boolean }[]; apple: ToolAppleInstaller | null; manual: { package: string; title: string; text: string; link?: string | null }[]; bytes: number }
export function firstRunPlan(rows: PackageRow[]): FirstRun {
  const downloads = downloadable(rows).map((row) => ({ row, checked: row.package !== 'whisper' }));
  const manual: FirstRun['manual'] = [];
  const dee = rows.find((r) => r.package === 'dee');
  if (dee && dee.status !== 'ok') manual.push({ package: 'dee', title: 'Dolby encoder (DEE 6.7)', text: "Get it under Dolby's licence, then choose its folder. Only needed for AC-3 / E-AC-3 output.", link: dee.pkg?.download_page });
  const qaac = rows.find((r) => r.package === 'qaac');
  const needDlls = !!qaac && (qaac.status === 'partial' || downloads.some((d) => d.row.package === 'qaac'));
  const apple = needDlls ? qaac!.pkg?.apple_dlls ?? null : null;
  if (needDlls && !apple) manual.push({ package: 'qaac', title: 'Apple audio DLLs for qaac', text: 'Copied from your own Apple install (iTunes for Windows) with Add Apple DLLs from a folder…. Only needed for AAC re-encoding.', link: qaac!.pkg?.download_page });
  const e = rows.find((r) => r.package === 'eac3to');
  if (e && e.status !== 'ok' && !e.pkg?.installable) manual.push({ package: 'eac3to', title: 'eac3to', text: 'Its page refuses automatic downloads: download the zip in your browser, then Install from a file….', link: e.pkg?.download_page });
  const bytes = downloads.filter((d) => d.checked).reduce((a, d) => a + (d.row.pkg?.size ?? 0), 0);
  return { downloads, apple, manual, bytes };
}

export function mb(b?: number | null): string {
  if (!b) return 'size not known';
  return b >= 1_073_741_824 ? `${(b / 1_073_741_824).toFixed(2)} GB` : `${(b / 1_048_576).toFixed(1)} MB`;
}

// ------------------------------------------------------------ tasks

export interface TaskNext { text: string; action?: { label: string; route?: string | number; retry?: boolean } }

/** A failed or cancelled task's error in words, with the next step. */
export function taskFailure(kind: string, error: string | null | undefined, state: string): TaskNext {
  const e = (error ?? '').toLowerCase();
  const step: Record<string, string> = { analyze: 'sync', ads: 'sync', subsync: 'sync', speech: 'sync', render: 'render', qc: 'render', mux: 'mux' };
  const back = step[kind];
  if (state === 'cancelled' || e.includes('cancel')) return { text: 'Cancelled. Nothing was changed; start it again from its step.', action: back ? { label: 'Go to the step', route: back } : undefined };
  if (kind === 'tools_install') {
    if (/checksum mismatch|size mismatch/.test(e)) return { text: "A download wasn't the pinned file (checksum mismatch), so it wasn't installed.", action: { label: 'Settings → Tools', route: 'settings' } };
    if (/refused the download/.test(e)) return { text: 'The download site turned the app away for now (it sent a web page instead of the file). Nothing was replaced; try again later, or download it in your browser and use Install from a file….', action: { label: 'Settings → Tools', route: 'settings' } };
    if (/connection was cut|fetching|network/.test(e)) return { text: 'A download failed (network). Nothing was replaced; try again.', action: { label: 'Settings → Tools', route: 'settings' } };
    return { text: 'A tool could not be installed; the old copy is kept.', action: { label: 'Settings → Tools', route: 'settings' } };
  }
  const said = (error ?? '').split('\n').find((l) => l.includes('Settings → Tools'));
  if (said) return { text: said.slice(Math.max(0, said.indexOf('The '))).trim(), action: { label: 'Settings → Tools', route: 'settings' } };
  if (/not found|missing|is not set up|no such tool|tools\\|resolve/.test(e) && /ffmpeg|ffprobe|mkv|eac3to|deew|dee|qaac|sox|whisper|truehdd|mediainfo|tool/.test(e)) {
    return { text: 'A tool it needs is missing or not working.', action: { label: 'Settings → Tools', route: 'settings' } };
  }
  if (/denied/.test(e)) return { text: 'The request was denied, so nothing ran.' };
  if (/timed out|timeout|idle/.test(e)) return { text: 'A tool stopped answering and was stopped. Try again; if it repeats, check the tool in Settings → Tools.', action: back ? { label: 'Go to the step', route: back } : undefined };
  if (/space|disk|no room|os error 112/.test(e)) return { text: 'The disk is full. Free some space, then start it again.' };
  if (/access is denied|permission|os error 5\b/.test(e)) return { text: "A file couldn't be written (permission denied). Check that it isn't open in another program." };
  if (/unconfirmed|not confirmed|suggestion/.test(e)) return { text: 'Some suggestions are not confirmed yet.', action: { label: 'Go to Check', route: 'check' } };
  return { text: 'It stopped with an error (the full message is under Details).', action: back ? { label: 'Go to the step', route: back } : undefined };
}

/** Time left from the progress so far, when it can be told. */
export function timeLeft(progress: number, elapsedSecs: number): string | null {
  if (progress < 0.05 || progress >= 1 || elapsedSecs < 5) return null;
  const left = Math.round((elapsedSecs * (1 - progress)) / progress);
  if (left < 60) return `about ${left} s left`;
  return `about ${Math.round(left / 60)} min left`;
}
