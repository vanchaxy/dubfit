// Check → Text: a readable list of a subtitle track's cues
// or a fitted track's recognised speech (whisper of the whole track from ad
// detection), following the playhead; filters All / Ads / Cleared / Noise.
// Click a line to jump there; select lines (or words inside one line) and
// mark them: Mute as an ad, Not an ad, Allowed credit, Recognition noise.
// Space plays the selection with 2 s around it.

import { useEffect, useRef, useState } from 'preact/hooks';
import { run, toast } from '../actions';
import { call } from '../bridge';
import { ed, pushMix, seek, select, setEd, useEd } from '../editor/state';
import { selectCue, trackOf } from '../editor/subs';
import { momentAtTime, momentTracks } from '../check/moments';
import { moments } from './decision';
import { tc } from '../editor/timemap';
import { AD_CATEGORIES, categoryWords } from '../logs';
import { useStore } from '../store';
import {
  currentLine, filterCounts, filterLines, findLines, isCredit, linesIn, markCalls, pick, playRange, selectionRange, speechLines, subAdMarks, subAdReq, subLines, wordsText,
  type CueAdMark, type MarkKind, type SpeechText, type TextFilter, type TextLine, type WordSel,
} from '../textview';

/** The chosen source, remembered per session: `subs:<lane>` or `speech:<fit>`. */
let lastSource: string | null = null;

export function TextPanel() {
  const app = useStore();
  const s = useEd();
  const lanes = s.tl?.lanes ?? [];
  const subLanes = lanes.filter((l) => l.kind === 'subtitles');
  const fits = lanes.filter((l) => l.kind === 'result' && l.fit);
  const sources: [string, string][] = [
    ...fits.map((l): [string, string] => [`speech:${l.fit}`, `Speech — ${l.name}`]),
    ...subLanes.map((l): [string, string] => [`subs:${l.id}`, l.name]),
  ];
  const [src, setSrc] = useState<string | null>(lastSource);
  const source = src && sources.some(([k]) => k === src) ? src : sources[0]?.[0] ?? null;
  const [speech, setSpeech] = useState<SpeechText | null>(null);
  const [loading, setLoading] = useState(false);
  const [q, setQ] = useState('');
  const [sel, setSel] = useState<string[]>([]);
  const [anchor, setAnchor] = useState<string | null>(null);
  const [follow, setFollow] = useState(true);
  const [cat, setCat] = useState('telegram_promo');
  const [filter, setFilter] = useState<TextFilter>('all');
  const [words, setWords] = useState<WordSel | null>(null);
  const list = useRef<HTMLDivElement>(null);
  // Lines and the timeline select each other.
  const [link, setLink] = useState(true);
  const pushed = useRef<string>('');
  const isSpeech = source?.startsWith('speech:') ?? false;
  const fit = isSpeech ? source!.slice(7) : null;

  // Speech comes from the project: reload on every change of it.
  useEffect(() => {
    if (!fit) return;
    let live = true;
    setLoading(true);
    call<SpeechText>('speech_text', { track: fit })
      .then((d) => live && setSpeech(d))
      .catch((e) => live && setSpeech({ track: fit, lines: [], missing: String(e?.error ?? e) }))
      .finally(() => live && setLoading(false));
    return () => { live = false; };
  }, [fit, s.tl?.head]);
  useEffect(() => { setSel([]); setWords(null); setFilter('all'); }, [source]);
  const lane = !isSpeech ? subLanes.find((l) => `subs:${l.id}` === source) : undefined;
  const marks = lane ? subAdMarks(app.review?.items, trackOf(lane.id)) : undefined;
  const all: TextLine[] = isSpeech ? speechLines(speech) : subLines(lane?.cues, marks);
  const counts = filterCounts(all);
  const shown = findLines(filterLines(all, filter), q);
  const now = currentLine(all, s.player.pos);
  const ads = all.filter((l) => l.ad || l.subAd).length;
  // A subtitle finding's moment (its review item): opened from its row.
  const openSubAd = (m: CueAdMark) => {
    const mo = moments().find((x) => x.members.some((y) => y.it.key === m.item && y.it.track === m.track));
    if (mo) setEd({ moment: mo.key, mSel: mo.key, momentTracks: momentTracks(mo), unticked: [] });
  };
  const decideSubAd = async (m: CueAdMark, what: 'remove' | 'keep' | 'not_ad') => {
    const req = subAdReq(m, what);
    if (!req) return toast('This finding can only be kept', true);
    const words = { remove: `Subtitle ${m.kindWords} ${m.remove === 'trim' ? 'trimmed' : 'removed'}`, keep: `Subtitle ${m.kindWords} kept`, not_ad: 'Marked as not an ad — kept' }[what];
    if ((await run('subtitle_ad_decide', req)) !== undefined) toast(`${words} — Ctrl+Z undoes it`);
  };

  const textLane = isSpeech ? (fit ? `res:${fit}` : null) : lane?.id ?? null;
  useEffect(() => {
    const t = s.sel;
    if (!link || !t || !textLane || t.lane !== textLane) return;
    const k = `${t.lane}|${t.a}|${t.b}`;
    if (k === pushed.current) return;
    setSel(linesIn(all, t.a, t.b));
  }, [s.sel?.lane, s.sel?.a, s.sel?.b, link, textLane]);

  // Keep the line at the playhead in view while following.
  useEffect(() => {
    if (!follow || !now || !list.current) return;
    list.current.querySelector<HTMLElement>(`[data-key="${now}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [now, follow]);

  if (app.route !== 'check') return <div class="text-panel"><p class="df-caption m0">Open the timeline (4 Check) to read the subtitles and the recognised speech here.</p></div>;
  if (!sources.length) return <div class="text-panel"><p class="df-caption m0">No fitted audio or subtitle tracks in this project yet.</p></div>;

  const choose = (k: string) => { lastSource = k; setSrc(k); };
  const click = (l: TextLine, e: MouseEvent) => {
    setWords(null);
    const mode = e.shiftKey ? 'range' : e.ctrlKey || e.metaKey ? 'toggle' : 'one';
    const next = pick(shown, sel, l.key, mode, anchor);
    setSel(next);
    if (mode !== 'range') setAnchor(l.key);
    if (mode === 'one') void seek(l.at);
    // A subtitle line is its cue: the cue panel shows in the right column.
    if (mode === 'one' && lane && l.n != null) selectCue(lane.id, l.n);
    // A cue with a subtitle ad finding opens its moment.
    if (mode === 'one' && l.subAd) openSubAd(l.subAd);
    // A line with an ad finding: its moment is the decision the keys act on.
    if (mode === 'one' && isSpeech && fit && l.ad) {
      const m = momentAtTime(moments(), fit, l.at);
      if (m) setEd({ moment: m.key, mSel: m.key, momentTracks: momentTracks(m), unticked: [] });
    }
    // From the first selected line's start to the last one's end.
    const r = selectionRange(all, next);
    if (link && textLane && !('why' in r)) {
      pushed.current = `${textLane}|${r.start}|${r.end}`;
      select({ a: r.start, b: r.end, lane: textLane });
      setEd({ selLines: next.length });
    } else if (link && !next.length && ed().sel?.lane === textLane) select(null);
  };
  const range = selectionRange(all, sel);
  const mark = async (kind: MarkKind) => {
    if (!fit) return;
    const m = markCalls(kind, all, sel, fit, cat, words);
    if ('why' in m) return toast(m.why, true);
    const what: Record<MarkKind, string> = { mute: `Muted as ${categoryWords(cat)}`, not_ad: 'Marked as not an ad', credit: 'Kept as an allowed credit', noise: 'Marked as recognition noise', unnoise: 'Speech again (not noise)' };
    let ok = 0;
    for (const c of m.calls) if ((await run(c.tool, c.args)) !== undefined) ok++;
    if (ok) { toast(`${what[kind]}${m.calls.length > 1 ? ` (${ok} of ${m.calls.length})` : ''} — Ctrl+Z undoes it`); setSel([]); setWords(null); }
  };
  const notAd = (l: TextLine) => l.ad && run('ads_label', { track: fit, item: l.ad.id, category: 'none' }, 'Marked as not an ad');
  const play = async () => {
    const r = playRange(all, sel, words);
    if (!r) return;
    await pushMix();
    await call('app_player', { cmd: 'play', from: r.from, to: r.to }).catch(() => null);
  };
  const onKey = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).closest('input, select, textarea')) return;
    if (e.key === ' ' && (sel.length || words)) { e.preventDefault(); e.stopPropagation(); void play(); }
  };
  const pickWord = (l: TextLine, i: number, e: MouseEvent) => {
    e.stopPropagation();
    setSel([l.key]);
    setWords(e.shiftKey && words?.line === l.key ? { ...words, to: i } : { line: l.key, from: i, to: i });
  };
  const selAd = all.find((l) => sel.length === 1 && l.key === sel[0] && l.ad);

  return (
    <div class="text-panel" onKeyDown={onKey as any}>
      <div class="row g8 text-panel__bar">
        <select class="input input--sm" aria-label="What to read" value={source ?? ''} onChange={(e) => choose((e.target as HTMLSelectElement).value)}>
          {sources.map(([k, n]) => <option value={k}>{n}</option>)}
        </select>
        {!isSpeech && <span class="row g2" role="group" aria-label="Show">
          {(['all', 'ads'] as TextFilter[]).map((f) => (
            <button type="button" class={filter === f ? 'tbtn tbtn--xs on' : 'tbtn tbtn--xs'} aria-pressed={filter === f} onClick={() => setFilter(f)}
              title={f === 'ads' ? 'Cues with an ad finding: links, payment details, QR codes, banners, credit blocks' : undefined}>{f === 'all' ? 'All' : 'Ads'} {counts[f]}</button>
          ))}
        </span>}
        {isSpeech && <span class="row g2" role="group" aria-label="Show">
          {(['all', 'ads', 'cleared', 'noise'] as TextFilter[]).map((f) => (
            <button type="button" class={filter === f ? 'tbtn tbtn--xs on' : 'tbtn tbtn--xs'} aria-pressed={filter === f} onClick={() => setFilter(f)}
              title={f === 'cleared' ? 'Candidates cleared as "not an ad"' : f === 'noise' ? 'Recognition noise: never an ad' : undefined}>
              {f === 'all' ? 'All' : f === 'ads' ? 'Ads' : f === 'cleared' ? 'Cleared' : 'Noise'} {counts[f]}</button>
          ))}
        </span>}
        <input class="input input--sm text-panel__find" type="search" placeholder="Find text or #number" value={q} onInput={(e) => setQ((e.target as HTMLInputElement).value)} />
        <label class="row g4 df-caption"><input type="checkbox" checked={follow} onChange={() => setFollow(!follow)} />Follow the playhead</label>
        <label class="row g4 df-caption" title="Selecting lines selects their time on the lane, and a range selected on the lane selects its lines"><input type="checkbox" checked={link} onChange={() => setLink(!link)} />Select on the timeline too</label>
        <span class="df-caption">{all.length} lines{ads ? ` · ${ads} in ads` : ''}{isSpeech && speech?.model ? ` · whisper ${speech.model}${speech.whole === false ? ' (parts only: run ad detection again for the whole track)' : ''}` : ''}</span>
        <span class="sp"></span>
      </div>
      {isSpeech && (
        <div class="row g4 text-panel__bar">
          <span class="df-caption">{words ? `“${wordsText(all, words)}”` : sel.length ? `${sel.length} ${sel.length === 1 ? 'line' : 'lines'}` : 'Click · Shift · Ctrl · Space plays them'}</span>
          <select class="input input--sm" aria-label="Kind of ad" value={cat} onChange={(e) => setCat((e.target as HTMLSelectElement).value)}>
            {AD_CATEGORIES.map(([k, w]) => <option value={k}>{w}</option>)}
          </select>
          <button class="df-btn btn-xs" type="button" disabled={!sel.length && !words} title={words ? 'Mute only the selected words (their time)' : 'why' in range ? range.why : 'Mute this range as an ad (the original bed plays there)'} onClick={() => mark('mute')}>{words ? 'Mute these words' : 'Mute as an ad'}</button>
          <button class="df-btn btn-xs" type="button" disabled={!sel.length} onClick={() => mark('not_ad')}>Not an ad</button>
          <button class="df-btn btn-xs" type="button" disabled={!sel.length} title="A voice-over credit: kept, never cut or muted" onClick={() => mark('credit')}>Allowed credit</button>
          <button class="df-btn btn-xs" type="button" disabled={!sel.length} title="Not real Ukrainian speech: never an ad, never muted (an ad here is cleared)" onClick={() => mark('noise')}>Recognition noise</button>
          {all.some((l) => sel.includes(l.key) && l.noise && !l.noiseByRule) && <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => mark('unnoise')}>Not noise</button>}
          <span class="sp"></span>
          {selAd?.ad && <span class="df-caption" title={`Candidate ${selAd.ad.id}`}>Line {selAd.n} — {categoryWords(selAd.ad.category)} · proposed {selAd.ad.action} · by {selAd.ad.by}{selAd.residual ? ' · heard under the music' : ''} · corpus saved when you decide</span>}
        </div>
      )}
      {isSpeech && loading && !speech && <p class="df-caption m0">Loading the recognised speech…</p>}
      {isSpeech && speech?.missing && <p class="df-caption m0">{speech.missing}</p>}
      <div class="text-panel__list" ref={list} role="listbox" aria-multiselectable="true" aria-label="Lines">
        {shown.map((l) => {
          const sa = l.subAd;
          const saKept = sa && (sa.state === 'kept' || sa.state === 'not_ad' || (sa.state !== 'confirmed' && sa.state !== 'changed' && sa.action === 'keep'));
          const cls = ['text-line', l.key === now ? 'is-now' : '', sel.includes(l.key) ? 'is-sel' : '', l.ad ? (isCredit(l) ? 'is-credit' : 'is-ad') : '', sa ? (saKept ? 'is-credit' : 'is-ad') : '', l.start == null ? 'is-cut' : '', l.noise ? 'is-noise' : ''].join(' ');
          return (
            <div class={cls} data-key={l.key} role="option" aria-selected={sel.includes(l.key)} onClick={(e) => click(l, e as unknown as MouseEvent)}>
              <span class="df-mono df-muted text-line__n">{l.n}</span>
              <span class="df-mono text-line__tc">{l.start != null ? tc(l.start) : <span title="Cut from the release">cut at {tc(l.at)}</span>}</span>
              <span class="df-mono df-muted text-line__tc">{l.end != null ? tc(l.end) : ''}</span>
              <span class="text-line__text" lang="uk">{l.image ? <span class="df-muted">(image subtitle)</span>
                : sel.includes(l.key) && l.words?.length ? l.words.map((w, i) => {
                  const on = words?.line === l.key && i >= Math.min(words.from, words.to) && i <= Math.max(words.from, words.to);
                  return <><span class={on ? 'text-word is-sel' : 'text-word'} title="Click a word, Shift+click another: mute only those words" onClick={(e) => pickWord(l, i, e as unknown as MouseEvent)}>{w[2]}</span>{' '}</>;
                })
                : l.text.split('\n').map((x, i) => <>{i > 0 && <br />}{x}</>)}</span>
              <span class="text-line__tags">
                {l.flags?.map((f) => <span class="df-chip">{f}</span>)}
                {l.noise && <span class="df-chip" title="Not real Ukrainian speech: whisper wrote the original voices or music as words. Never an ad.">recognition noise</span>}
                {l.residual && <span class="df-chip" title="Heard only with the base's audio taken out — voice under music, e.g. over the credits">under the music</span>}
                {l.cleared != null && !l.ad && <span class="df-chip" title={`Ad candidate ${l.cleared} was cleared as not an ad`}>cleared · not an ad</span>}
                {l.start == null && <span class="df-chip">cut from the release</span>}
                {sa && <>
                  <span class={saKept ? 'df-chip df-chip--info' : sa.state === 'needs' ? 'df-chip df-chip--warn' : 'df-chip df-chip--error'}
                    title={`Subtitle ad finding ${sa.key}${sa.first ? '' : ' (same finding as the cue before)'} — click the row to open its moment`}>{sa.kindWords} · {sa.stateWords}</span>
                  {sa.first && <>
                    {sa.remove && !(sa.action === sa.remove && (sa.state === 'confirmed' || sa.state === 'changed')) && <button class="df-btn df-btn--quiet btn-xs" type="button" title={sa.remove === 'trim' ? 'Trim just the link / payment part out of the cue' : 'Leave the cue(s) out of the release'} onClick={(e) => { e.stopPropagation(); void decideSubAd(sa, 'remove'); }}>{sa.remove === 'trim' ? 'Trim' : 'Remove'}</button>}
                    {sa.state !== 'kept' && <button class="df-btn df-btn--quiet btn-xs" type="button" title="An ad kept on purpose (an allowed credit)" onClick={(e) => { e.stopPropagation(); void decideSubAd(sa, 'keep'); }}>Keep</button>}
                    {sa.state !== 'not_ad' && <button class="df-btn df-btn--quiet btn-xs" type="button" title="Not an ad at all: kept, and the ad corpus learns it" onClick={(e) => { e.stopPropagation(); void decideSubAd(sa, 'not_ad'); }}>Not an ad</button>}
                  </>}
                </>}
                {l.ad && <>
                  <span class={isCredit(l) ? 'df-chip df-chip--info' : l.ad.review ? 'df-chip df-chip--warn' : 'df-chip df-chip--error'} title={`Ad candidate ${l.ad.id} · ${l.ad.action} · by ${l.ad.by}`}>{categoryWords(l.ad.category)} · {l.ad.action}</span>
                  <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={(e) => { e.stopPropagation(); void notAd(l); }}>Not an ad</button>
                </>}
              </span>
            </div>
          );
        })}
        {!shown.length && !loading && <p class="df-caption m0">{q ? 'No line matches.' : isSpeech ? '' : 'This track has no lines.'}</p>}
      </div>
    </div>
  );
}
