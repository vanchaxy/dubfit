// Plain-language texts of the step screens (review templates, the
// accept-all summary, approval sentences), built
// from the core's structured facts (crates/core/src/api/steps.rs).

import { frameFixCard, frameFixOption } from './drift';
import { removeCutWords } from './editor/cutwords';
import { subAdAccept, subAdFound, subAdOption, subAdTitle, subAdWhy, type SubAdNumbers } from './subads';
import type { RenderFit, ReviewItem, ReviewOption } from './model';

const MINUS = '−';

/** A length in words: `0.25 s`, `5.5 s`, `30 s`, `1:04`. */
export function secs(s: number | null | undefined): string {
  const a = Math.abs(s ?? 0);
  if (a >= 60) {
    const m = Math.floor(a / 60);
    return `${m}:${String(Math.round(a - m * 60)).padStart(2, '0')}`;
  }
  const v = a < 10 ? a.toFixed(2) : a.toFixed(1);
  return `${v.replace(/\.?0+$/, '')} s`;
}

/** A signed length: `+0.23 s`, `−1.65 s`. */
export function signed(s: number, d = 2): string {
  const k = 10 ** d;
  const r = Math.round(s * k) / k;
  return `${r < 0 ? MINUS : '+'}${Math.abs(r).toFixed(d)} s`;
}

/** Short time: `6:41`, `10:01.2`, `1:02:03`. */
export function at(t: number | null | undefined, tenths = true): string {
  const x = Math.max(0, t ?? 0);
  const ds = Math.round(x * 10);
  const h = Math.floor(ds / 36000), m = Math.floor(ds / 600) % 60, s = Math.floor(ds / 10) % 60, d = ds % 10;
  const base = h > 0 ? `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}` : `${m}:${String(s).padStart(2, '0')}`;
  return tenths && d ? `${base}.${d}` : base;
}

/** Long time for card titles: `0:10:01.200`. */
export function tcLong(t: number): string {
  const ms = Math.round(Math.max(0, t) * 1000);
  const h = Math.floor(ms / 3600000), m = Math.floor(ms / 60000) % 60, s = Math.floor(ms / 1000) % 60, f = ms % 1000;
  return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(f).padStart(3, '0')}`;
}

const n = (k: number, one: string, many: string) => `${k} ${k === 1 ? one : many}`;
const cap = (x: string) => x.charAt(0).toUpperCase() + x.slice(1);

// ------------------------------------------------------------ review

export interface Card {
  title: string;
  found: string;
  why: string;
  options: {
    name: string; label: string; recommended: boolean; chosen: boolean; possible: boolean; note?: string; cost: string; costKind: 'ok' | 'cost' | 'none';
    /** End of track: shown side by side, with what the option does to the length and the QC duration line. */
    main?: boolean; effect?: string; qc?: string;
  }[];
  /** A note under the options (whole-track costs). */
  note?: string;
}

const KIND_TITLE: Record<string, string> = {
  end_original_longer: 'End: original longer',
  start_original_longer: 'Start: original longer',
  replacement: 'Replacement',
  repeat_after_ad: 'Repeat after ad',
  cut: 'Cut',
  your_cut: 'Your cut',
  unclear_boundary: 'Unclear boundary',
  tempo_section: 'Tempo section',
  speed_unclear: 'Speed unclear',
  promo_over_content: 'Promo over the scene',
  promo_over_dialogue: 'Promo over dialogue',
  fundraising: 'Fundraising appeal',
  long_credits: 'Long credits',
  ad_cut: 'Ad cut',
  fill: 'Fill from original',
  promo_replaced: 'Promo replaced',
  silence: 'Silence',
  speed_section: 'Speed section',
  subtitle_region: 'Subtitles unsure',
  subtitle_ad: 'Subtitles',
  subtitle_image: 'Image subtitles',
  subtitle_unscanned: 'Subtitles not scanned',
  qc_problem: 'Check after render',
  frame_fix: 'Frame correction',
  sync_step: 'Sync step',
  sting: 'Sound where the base is silent',
};

function ratioPct(label?: string | null, ratio?: number | null): { pct: string; dir: string } | null {
  let r = ratio ?? null;
  if (r == null && label) {
    const m = /^(\d+(?:\.\d+)?)\/(\d+(?:\.\d+)?)/.exec(label);
    if (m) r = Number(m[1]) / Number(m[2]);
  }
  if (r == null || !isFinite(r)) return null;
  return { pct: `${(Math.abs(r - 1) * 100).toFixed(2)} %`, dir: r > 1 ? 'faster' : 'slower' };
}

const quote = (t?: string | null) => (t && t.trim() ? ` «${t.trim()}»` : '');

/** One option's label (recommended first). */
export function optionLabel(it: ReviewItem, o: ReviewOption): string {
  const t = it.template;
  if (t === 'frame_fix') return frameFixOption(o.detail);
  if (t === 'subtitle_ad') return subAdOption(it.numbers?.kind ?? '', o.name);
  if (t === 'subtitle_unscanned') return 'Scan for ads';
  if (t === 'sync_step') return syncStepOption(it, o.name);
  const k = o.name;
  const L: Record<string, Record<string, string>> = {
    end_original_longer: { keep: "Keep the dub's end", keep_silence: "Dub's end, then silence", fill: 'Fill the rest from the original', silence: "Cut the dub's end, then silence", cut: 'End at the last match' },
    start_original_longer: { extend: "Continue the dub's sync back to the start", fill: 'Fill from the original', silence: 'Silence' },
    replacement: { fill: 'Cut the dub part and fill from the original', silence: 'Cut the dub part and leave silence' },
    repeat_after_ad: { accept: 'Cut ad and repeat' },
    cut: { accept: 'Cut it', confirm: 'Cut it', reject: 'Remove this cut' },
    your_cut: { confirm: 'Keep the cut', reject: 'Remove this cut' },
    unclear_boundary: { accept: 'Keep' },
    tempo_section: { tempo: 'Tempo change', resample: 'Speed change', keep: 'Keep', fill: 'Fill from original' },
    speed_unclear: { resample: 'Speed change', tempo: 'Tempo change', keep: 'Keep', fill: 'Fill from original' },
    sting: { silence: `Silence the ${it.numbers?.edge === 'end' ? 'last' : 'first'} ${n(Number(it.numbers?.frames ?? 1), 'frame', 'frames')} (0 s)`, base: "The base's sound (fade)", keep: 'Keep' },
    promo_over_content: { mute: 'Replace with original bed', keep: 'Keep' },
    promo_over_dialogue: { keep: 'Keep', mute: 'Replace with original bed' },
    fundraising: { keep: 'Keep', mute: 'Cut/Mute' },
    long_credits: { mute: 'Trim', keep: 'Keep' },
    ad_cut: { confirm: 'Cut the ad', reject: 'Remove this cut' },
    fill: { confirm: 'Fill from the original', reject: 'Keep the dub here' },
    promo_replaced: { confirm: 'Replace with original bed', reject: 'Keep the dub' },
    silence: { confirm: 'Keep the silence', reject: 'Bring the dub back' },
    speed_section: { confirm: it.numbers.tempo ? 'Keep the tempo change' : 'Keep the speed change', reject: 'Normal speed' },
    subtitle_region: { keep: 'Keep', adjust: 'Adjust (drag)', other_method: 'Sync by another method' },
    qc_problem: { smooth_join: 'Smooth this join', ignore: 'Ignore' },
  };
  return L[t]?.[k] ?? cap(k.replace(/_/g, ' '));
}

function costOf(it: ReviewItem, o: ReviewOption): { cost: string; costKind: 'ok' | 'cost' | 'none' } {
  if (it.whole_track || o.reencoded_secs == null) return { cost: '', costKind: 'none' };
  const d = o.delta_secs ?? 0;
  if (d > 0.0005) return { cost: `+${secs(d)} re-encoded`, costKind: 'cost' };
  if ((o.reencoded_secs ?? 0) <= 0.0005) return { cost: 'nothing re-encoded', costKind: 'ok' };
  return { cost: '', costKind: 'none' };
}

/** A review card's texts from its template and numbers. */
export function reviewCard(it: ReviewItem): Card {
  const x = it.numbers ?? {};
  const a = at(x.at_secs ?? it.start_secs), b = at(x.end_secs ?? it.end_secs);
  const len = secs(x.secs ?? it.end_secs - it.start_secs);
  let found = '', why = '';
  switch (it.template) {
    case 'end_original_longer':
      found = `After the last matching scene the original runs ${secs(x.past_secs)} more${x.dub_more_secs ? `; the dub has ${secs(x.dub_more_secs)} of its own there` : ''}.`;
      why = 'The release must cover the whole video, or end where the dub ends.';
      break;
    case 'start_original_longer':
      found = `The original starts ${secs(x.ref_secs ?? x.secs)} before the dub's first matching scene${x.dub_secs ? ` (the dub has ${secs(x.dub_secs)} of its own there)` : ''}.`;
      why = 'The release must cover the whole video.';
      break;
    case 'replacement':
      found = `Between ${a} and ${b} the dub has ${secs(x.dub_secs)} of its own, the original has ${secs(x.ref_secs)}.`;
      why = 'Usually an ad replacing a scene.';
      break;
    case 'repeat_after_ad':
      found = `After the ad at ${a} the dub repeats ${secs(x.repeat_secs)}.`;
      why = 'Repeats would show twice.';
      break;
    case 'cut':
      found = `${cap(secs(x.dub_secs ?? x.secs))} of the dub at ${a} ${x.dub_secs != null ? 'has' : 'have'} no counterpart in the base.`.replace(' have ', ' has ');
      why = "The release follows the base video: material the base doesn't have is removed and the dub after it moves up.";
      break;
    case 'unclear_boundary':
      found = `The switch at ${a} is in a dialogue-only stretch; its placement is uncertain.`;
      why = 'Up to a few frames of lip-sync.';
      break;
    case 'tempo_section': {
      const p = ratioPct(x.ratio_label, null);
      found = `Section ${a}–${b} plays ${p ? `${p.pct} ${p.dir} ` : ''}with the pitch kept (tempo-changed source).`;
      why = x.speed_shift_st != null ? `Fixing it by speed would shift the pitch ${Number(x.speed_shift_st).toFixed(2)} semitone.` : 'Fixing it by speed would shift the pitch.';
      break;
    }
    case 'speed_unclear': {
      const p = ratioPct(x.ratio_label, null);
      found = `Section ${a}–${b} is ${p ? p.pct : 'a little'} off; the pitch can't be measured clearly.`;
      why = 'A wrong choice shifts the pitch.';
      break;
    }
    case 'promo_over_content':
      found = `Ukrainian voice at ${a} where the original has no speech:${quote(it.transcript ?? x.text)}${x.category ? ` (${x.category})` : ''}.`;
      why = 'utp forbids ads and studio promos.';
      break;
    case 'promo_over_dialogue':
      found = `Possible promo over translated dialogue at ${a}${quote(it.transcript ?? x.text)}.`;
      why = 'Muting would remove a Ukrainian line too.';
      break;
    case 'fundraising':
      found = `Fundraising appeal at ${a}${quote(it.transcript ?? x.text)}.`;
      why = 'Not covered by the rules; your call.';
      break;
    case 'long_credits':
      found = `Studio credits at ${a} (${len}).`;
      why = 'utp allows up to 2 credits, about 15 s, 30 s at most.';
      break;
    case 'your_cut':
      // A hand edit, nothing was found.
      found = '';
      why = `Your cut: ${len} of the dub at ${a} is skipped; the dub after it moves up ${len}.`;
      break;
    case 'ad_cut':
      found = `${cap(len)} in the dub with no counterpart in the base:${quote(it.transcript)}${x.category ? ` (${x.category})` : ''}.`;
      why = 'The release follows the base video; anything with no counterpart is cut. utp also forbids ads.';
      break;
    case 'fill':
      found = `The dub has nothing for ${len} at ${a}; the original's audio fills it${x.gain_db != null ? ` (level ${x.gain_db < 0 ? MINUS : '+'}${Math.abs(x.gain_db).toFixed(1)} dB)` : ''}.`;
      why = 'The release must cover the whole video.';
      if (x.pause) {
        found = `Act-break pause: black frames on the base at ${a} (${len}) where the dub has nothing; filled from the original.`;
        why = 'The base keeps black frames the dub\'s master trimmed. Accepted automatically; revertible.';
      }
      break;
    case 'promo_replaced':
      found = `The dub's voice at ${a} is replaced by the original bed (${len})${x.category ? ` — ${x.category}` : ''}.`;
      why = 'utp forbids ads and studio promos.';
      break;
    case 'silence':
      found = `${cap(len)} of silence at ${a}.`;
      why = 'Nothing plays here; silence frames are copied, not re-encoded.';
      break;
    case 'speed_section':
      found = `Between ${a} and ${b} the dub plays at ×${Number(x.ratio ?? 1).toFixed(4)} of the base${x.tempo ? ' (tempo change, pitch kept)' : ''}.`;
      why = x.tempo ? 'A tempo change keeps the pitch; a speed change moves it.' : 'A speed change moves the pitch slightly.';
      break;
    case 'subtitle_region':
      found = `${it.track_name} unsure ${a}–${b}${x.confidence != null ? ` (confidence ${Number(x.confidence).toFixed(2)})` : ''}.`;
      why = 'Cues may be early or late here.';
      break;
    case 'sync_step':
      ({ found, why } = syncStepCard(it));
      break;
    case 'frame_fix':
      ({ found, why } = frameFixCard(it));
      break;
    case 'sting':
      found = `The dub sounds ${x.edge === 'end' ? `at the end, ${a}–${b}` : `at the start, ${a}–${b}`} where every base track is silent.`;
      why = 'Often a channel sting or click of a WEB source. Silencing whole frames re-encodes nothing.';
      break;
    case 'subtitle_ad':
      found = subAdFound(x as SubAdNumbers);
      why = subAdWhy(x as SubAdNumbers);
      break;
    case 'subtitle_image':
      found = `${it.track_name} is an image subtitle track (${x.codec ?? 'PGS/VobSub'}).`;
      why = "Ads (promo text, links, QR codes) can't be detected in image subtitles — check them by eye.";
      break;
    case 'subtitle_unscanned':
      found = x.scanned ? `${it.track_name} changed since it was scanned for ads.` : `${it.track_name} isn't scanned for ads yet.`;
      why = 'Promo text, links, payment details and QR codes are found by the scan.';
      break;
    case 'qc_problem':
      found = `${x.text ?? 'A check found a problem'}.`.replace(/\.\.$/, '.');
      why = x.check === 'Joins' ? 'Audible on some players.' : 'Found by the checks after the render.';
      break;
    default:
      found = it.kind;
  }
  const kindTitle = it.template === 'subtitle_ad' ? subAdTitle(x as SubAdNumbers) : KIND_TITLE[it.template] ?? cap(it.kind);
  const title = it.template === 'subtitle_image' || it.template === 'subtitle_unscanned' ? kindTitle : `${kindTitle} · ${it.end_secs - it.start_secs > 0.05 ? `${tcLong(it.start_secs)}–${tcLong(it.end_secs)}` : tcLong(it.start_secs)}`;
  const options = it.options.map((o) => {
    const c = costOf(it, o);
    const cutT = it.template === 'ad_cut' || it.template === 'cut' || it.template === 'your_cut';
    const note = !o.possible
      ? cutT
        ? `Not possible: it would put the dub ${len} out of sync.`
        : 'Not possible here.'
      : cutT && o.name === 'reject'
        ? removeCutWords(x.secs ?? it.end_secs - it.start_secs, it.template === 'your_cut' ? 'yours' : 'found')
        : undefined;
    // Subtitle edits never re-encode audio.
    const sub = it.template === 'subtitle_ad' && o.name !== 'keep' ? { cost: 'no audio cost', costKind: 'ok' as const } : c;
    return { name: o.name, label: optionLabel(it, o), recommended: o.recommended, chosen: !!o.chosen, possible: o.possible, note, ...sub };
  });
  if (it.template === 'unclear_boundary' && !options.some((o) => o.name === 'adjust'))
    options.push({ name: 'adjust', label: 'Adjust — drag the boundary on the timeline', recommended: false, chosen: false, possible: true, note: undefined, cost: '', costKind: 'none' });
  if (it.template === 'end_original_longer') endings(it, options);
  const note = it.whole_track && it.counts && it.kind !== 'qc' ? 'the track is re-encoded once either way' : undefined;
  return { title, found, why, options, note };
}

/** End of track: what each ending does to the length,
 * from the analysis' numbers, and how the QC duration line will read. The
 * dub's end, its end + silence and the fill sit side by side. */
function endings(it: ReviewItem, options: Card['options']) {
  const x = it.numbers ?? {};
  const past = x.past_secs as number | undefined;
  const short = (x.short_secs as number | undefined) ?? (past != null ? Math.max(0, past - (x.dub_more_secs ?? 0)) : undefined);
  const sil = (x.silence_secs as number | undefined) ?? short;
  const fill = (x.fill_secs as number | undefined) ?? past;
  const n = (v?: number) => (v == null ? '' : `${secs(v)} `);
  for (const o of options) {
    switch (o.name) {
      case 'keep':
        o.main = true;
        o.effect = short != null ? `Track ends ${secs(short)} before the video.` : 'Track ends where the dub ends, before the video.';
        o.qc = 'QC: duration as info — "ends with the dub"';
        break;
      case 'keep_silence':
        o.main = true;
        o.effect = `Matches the video: ${n(sil)}of codec silence frames after the dub.`;
        o.qc = 'QC: duration matches';
        break;
      case 'fill':
        o.main = true;
        o.effect = `Matches the video: the original's last ${fill != null ? `${secs(fill)}, ` : ''}level-matched${x.dub_more_secs ? `, in place of the dub's own ${secs(x.dub_more_secs)}` : ''}.`;
        o.qc = 'QC: duration matches';
        break;
      case 'silence':
        o.effect = `Matches the video: the dub's own end is cut, then ${n(past)}of silence.`;
        o.qc = 'QC: duration matches';
        break;
      case 'cut':
        o.effect = past != null ? `Track ends ${secs(past)} before the video, at the last match.` : 'Track ends at the last match.';
        o.qc = 'QC: duration as info — "ends at the last match"';
        break;
    }
    if (o.cost === 'nothing re-encoded') o.cost = '0 s re-encoded';
  }
}

/** "Accept all suggestions": what each one becomes. */
export function acceptLine(it: ReviewItem): string {
  const x = it.numbers ?? {};
  const a = at(x.at_secs ?? it.start_secs), b = at(x.end_secs ?? it.end_secs);
  const len = secs(x.secs ?? it.end_secs - it.start_secs);
  const rec = it.options.find((o) => o.recommended);
  switch (it.template) {
    case 'ad_cut': return `Cut ${len} ad at ${a}`;
    case 'subtitle_ad': return subAdAccept(x as SubAdNumbers, a);
    case 'cut': return `Cut ${secs(x.dub_secs ?? x.secs)} at ${a}`;
    case 'your_cut': return `Keep your cut of ${secs(x.secs)} at ${a}`;
    case 'fill': return x.at_secs < 0.05 ? `Fill ${len} intro from original` : `Fill ${len} from original at ${a}`;
    case 'promo_replaced':
    case 'promo_over_content': return `Replace the promo at ${a} with the original bed (${len})`;
    case 'silence': return `Silence ${len} at ${a}`;
    case 'speed_section': return `${x.tempo ? 'Tempo' : 'Speed'} change in ${a}–${b}`;
    case 'end_original_longer': return rec?.name === 'keep' ? 'Keep the end as the dub ends' : `End: ${rec ? optionLabel(it, rec).toLowerCase() : 'recommended option'}`;
    case 'start_original_longer': return rec?.name === 'fill' ? `Fill the start from the original (${secs(x.ref_secs ?? x.secs)})` : `Start: ${rec ? optionLabel(it, rec).toLowerCase() : 'recommended option'}`;
    case 'unclear_boundary': return `Keep the boundary at ${a}`;
    case 'tempo_section': return `Tempo change in ${a}–${b}`;
    case 'speed_unclear': return `${rec?.name === 'tempo' ? 'Tempo' : 'Speed'} change in ${a}–${b}`;
    case 'replacement': return `Cut the dub part at ${a} and fill from the original`;
    case 'repeat_after_ad': return `Cut the ad and the repeat at ${a}`;
    case 'sync_step': return `Shift ${a}–${b} by ${n(Number(x.frames ?? 1), 'audio frame', 'audio frames')}`;
    case 'sting': return `Silence ${a}–${b} (${n(Number(x.frames ?? 1), 'frame', 'frames')})`;
    case 'frame_fix': return `${x.drop === false ? 'Insert' : 'Drop'} one frame at ${a}${x.worst_ms != null ? ` (worst sync ${Math.round(x.worst_ms)} ms)` : ''}`;
    default: return `${rec ? optionLabel(it, rec) : 'Accept'} at ${a}`;
  }
}

export interface AcceptAll {
  count: number;
  lines: { text: string; track: string; cost: string; costKind: 'ok' | 'cost' | 'none' }[];
  open: { text: string; track: string; option: string }[];
  totals: string;
  sentence: string;
  title: string;
  then: string;
}

/** The summary dialog of "Accept all suggestions". */
export function acceptAll(items: ReviewItem[], includeNeeds: boolean): AcceptAll {
  const decisions = items.filter((i) => i.counts);
  // Accept all applies only a sync step's jump fix: drifting and
  // unsure stretches stay open, even with the needs included.
  const fixable = (i: ReviewItem) => i.template !== 'sync_step' || i.options.some((o) => o.name === 'shift');
  const sug = decisions.filter((i) => i.state === 'suggested' && fixable(i));
  const needs = decisions.filter((i) => i.state === 'needs');
  const take = includeNeeds ? [...sug, ...needs.filter(fixable)] : sug;
  const lines = take.map((i) => {
    const rec = i.options.find((o) => o.recommended);
    let cost = '', costKind: 'ok' | 'cost' | 'none' = 'none';
    if (i.whole_track) { cost = 're-encoded once already'; costKind = 'none'; }
    else if (rec && rec.reencoded_secs != null) {
      const d = rec.delta_secs ?? 0;
      if (d > 0.0005) { cost = `+${secs(d)} re-encoded`; costKind = 'cost'; }
      else if (i.kind === 'fill' || i.kind === 'mute') { cost = 're-encoded (in the total below)'; costKind = 'cost'; }
      else { cost = 'nothing re-encoded'; costKind = 'ok'; }
    }
    return { text: acceptLine(i), track: shortName(i.track_name), cost, costKind };
  });
  const open = (includeNeeds ? needs.filter((i) => !fixable(i)) : needs).map((i) => {
    const rec = i.options.find((o) => o.recommended);
    return { text: `${KIND_TITLE[i.template] ?? i.kind} — ${reviewCard(i).found.replace(/\.$/, '')}`, track: shortName(i.track_name), option: rec ? optionLabel(i, rec) : '' };
  });
  // Re-encoded per track after this: the recommended options' totals.
  const per = new Map<string, string>();
  for (const i of take.length ? take : decisions) {
    const rec = i.options.find((o) => o.recommended);
    if (i.whole_track) per.set(shortName(i.track_name), 'once');
    else if (rec?.reencoded_secs != null) {
      const prev = per.get(shortName(i.track_name));
      const v = rec.reencoded_secs;
      if (!prev || prev !== 'once') per.set(shortName(i.track_name), v <= 0.0005 ? 'nothing' : secs(v));
    }
  }
  const totals = [...per].map(([t, v]) => `${t} ${v}`).join(' · ');
  const k = take.length;
  const steps = take.filter((i) => i.template === 'sync_step').length;
  const left = decisions.filter((i) => i.template === 'sync_step' && !fixable(i) && (i.state === 'needs' || i.state === 'suggested')).length;
  const what = lines.map((l) => l.text.charAt(0).toLowerCase() + l.text.slice(1)).join(', ')
    + (steps || left ? ` (${n(steps, 'sync step', 'sync steps')} fixed${left ? `; ${left} left to listen to` : ''})` : '');
  return {
    count: k,
    lines,
    open,
    totals: totals ? `Re-encoded: ${totals}` : '',
    sentence: k ? `Accept ${n(k, 'suggestion', 'suggestions')}: ${what}.` : 'Nothing to accept.',
    title: `Accept ${n(k, 'suggestion', 'suggestions')}?`,
    then: open.length ? `Render is offered once the open ${open.length === 1 ? 'decision is' : 'decisions are'} made.` : 'Render is offered next.',
  };
}

/** "Ukrainian MVO (StudioA)" → "Ukrainian MVO". */
export function shortName(name: string): string {
  return name.replace(/\s*\(.*\)\s*$/, '').replace(/ — .*$/, '');
}

// ------------------------------------------------------------ render

/** The plan sentence of a fit (Render card and its approval). */
export function planSentence(f: RenderFit): string {
  const p = f.plan;
  if (!p) return 'The plan is not ready yet.';
  if (p.whole_track) {
    const why = p.why?.kind === 'variable'
      ? `speed changes in ${n(p.why.sections ?? 0, 'section', 'sections')}`
      : `speed change${p.why?.fps ? ` ${p.why.fps}` : ''}`;
    return `Whole track re-encoded once (${why}): ${f.format ?? 'same format'}${f.encoder ? `, with ${f.encoder.words}` : ''}.`;
  }
  const copied = at(p.copied_secs ?? 0);
  if (!p.reencoded_secs) return `Copied without re-encoding: ${copied} · nothing re-encoded.`;
  const pieces = p.pieces ?? [];
  return `Copied without re-encoding: ${copied} · Re-encoded: ${secs(p.reencoded_secs)} (${p.percent.toFixed(2)} %) in ${n(pieces.length, 'piece', 'pieces')}.`;
}

/** One re-encoded piece in words. */
export function pieceWords(p: NonNullable<NonNullable<RenderFit['plan']>['pieces']>[number]): string {
  const e = p.edit;
  const g = e?.gain_db != null ? ` · ${e.gain_db < 0 ? MINUS : '+'}${Math.abs(e.gain_db).toFixed(1)} dB` : '';
  if (e?.kind === 'mute') return `${e.category && e.category !== 'not an ad' ? cap(e.category) : 'Promo'} at ${at(e.at_secs)} replaced with the original bed · ${secs(p.secs)}${g}`;
  if (e?.kind === 'fill') return `${e.intro ? 'Intro filled from the original' : `Fill from original at ${at(e.at_secs)}`} · ${secs(p.secs)}${g}`;
  return `${cap(p.why || 'edit')} at ${at(p.start_secs)} · ${secs(p.secs)}`;
}

/** The render approval's sentence. */
export function renderApproval(f: RenderFit): string {
  const p = f.plan;
  const enc = f.encoder?.words ?? 'the encoder';
  const over = f.overwrites ? ' The output replaces the previous render.' : '';
  if (!p) return `Render ${f.name}.${over}`;
  if (p.whole_track) return `${planSentence(f).replace(/\.$/, '')}.${over}`;
  if (!p.reencoded_secs) return `Copy ${at(p.copied_secs ?? 0)} without re-encoding; nothing is re-encoded.${over}`;
  const why = [...new Set((p.pieces ?? []).map((x) => (x.edit?.kind === 'mute' ? 'promo replaced with the original bed' : x.edit?.kind === 'fill' ? (x.edit.intro ? 'intro from original' : 'fill from original') : x.why)))].join(', ');
  return `Copy ${at(p.copied_secs ?? 0)} without re-encoding, re-encode ${secs(p.reencoded_secs)} (${p.percent.toFixed(2)} %) in ${n((p.pieces ?? []).length, 'piece', 'pieces')} (${why}) with ${enc}.${over}`;
}

// ------------------------------------------------------------ sync steps

/** A sync step's option: "Shift by one audio frame", "Whole-frame steps", "Keep as is". */
function syncStepOption(it: ReviewItem, name: string): string {
  const k = Number(it.numbers?.frames ?? 1);
  if (name === 'shift') return `Shift by ${k === 1 ? 'one audio frame' : `${k} audio frames`}`;
  if (name === 'joins') return 'Whole-frame steps at quiet points';
  return 'Keep as is';
}

/** A sync step's card: what was measured and why it matters. */
function syncStepCard(it: ReviewItem): { found: string; why: string } {
  const x = it.numbers ?? {};
  const words = String(x.words ?? '').trim();
  const found = words ? `${words.charAt(0).toUpperCase()}${words.slice(1)}.` : `The predicted sync is ${Math.round(x.total_ms ?? 0)} ms off here.`;
  const tol = x.tolerance_ms != null ? ` (${Math.round(x.tolerance_ms)} ms)` : '';
  const reason = x.reason ? ` Kept: ${x.reason}.` : '';
  switch (x.kind) {
    case 'jump': return { found, why: `Over the sync tolerance${tol}; QC measures the render the same way.${reason}` };
    case 'improve': return { found, why: `Within the sync tolerance${tol}, but whole frames bring it closer to the base at no cost (0 s re-encoded).${reason}` };
    case 'wander': return { found, why: `A slowly changing offset over the sync tolerance${tol}: whole-frame steps, or a speed section (re-encoded).${reason}` };
    default: return { found, why: `Mostly music or flipping between levels: listen before deciding; nothing is fixed automatically.${reason}` };
  }
}

/** The question before Keep as is of a sync step. */
export function keepReasonPrompt(it: ReviewItem): string {
  const w = String(it.numbers?.words ?? '').split(': ')[0];
  return `Keep the sync of ${w || 'this stretch'} as it is — why? (kept with the moment)`;
}

