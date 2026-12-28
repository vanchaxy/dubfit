// MediaInfo views: the summary of the
// final file, the cross-check lines, and the full text with search, Copy
// and Save. The Mux step shows them inline after a mux; Season and
// Sources open them as a dialog (`mediainfoView` in the store).

import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { CallError, call, copyText } from '../bridge';
import { go, toast } from '../actions';
import { crossCheckWords, durationWords, kbpsWords, searchParts, sizeWords, type MiCheck, type MiSummary } from '../naming';
import { set, useStore } from '../store';

async function safe<T>(f: () => Promise<T>): Promise<T | undefined> {
  try {
    return await f();
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
    return undefined;
  }
}

export interface MediaInfoResult {
  path: string; file_name: string; is_output: boolean; version?: string | null;
  summary: MiSummary; checks: MiCheck[]; text: string; saved?: string | null;
}

export function MiSummaryCard({ sum, after }: { sum: MiSummary; after?: string }) {
  return (
    <section class="df-card" aria-label="Final file summary">
      <div class="df-card__head"><span class="df-card__title">{after ? 'Final file — from MediaInfo' : 'From MediaInfo'}</span>{after && <span class="df-caption">{after}</span>}</div>
      <div class="row wrap g18">
        <span><span class="df-muted">Size</span> {sizeWords(sum.file_size)}</span>
        <span><span class="df-muted">Duration</span> <span class="df-tc">{durationWords(sum.duration_s)}</span></span>
        <span><span class="df-muted">Overall</span> {kbpsWords(sum.overall_kbps)}</span>
        <span><span class="df-muted">Chapters</span> {sum.chapters ? 'yes' : 'none'}</span>
      </div>
      <div class="panel ovh tablewrap">
        <table class="df-table" aria-label="Tracks as MediaInfo reads them">
          <thead><tr><th class="w36">#</th><th>Title</th><th class="w100">Format</th><th class="w56">Ch</th><th class="w100">Bitrate</th><th class="w100">Flags</th><th class="w56">Check</th></tr></thead>
          <tbody>
            {sum.rows.map((r) => (
              <tr class={r.ok ? '' : 'row-warn'}>
                <td class="df-mono">{r.n}</td>
                <td class={r.kind === 'Video' ? '' : 'df-title-preview ink'}>{r.kind === 'Video' ? `Video · ${r.detail ?? ''}` : r.title ?? <span class="df-muted">{r.kind} · {r.language ?? '—'}</span>}</td>
                <td>{r.format}</td>
                <td>{r.channels ?? '—'}</td>
                <td class="df-mono">{r.kind === 'Text' ? '—' : kbpsWords(r.bitrate_kbps)}</td>
                <td>{r.default || r.forced ? <span class="row g4">{r.default && <span class="df-chip df-chip--flag">Default</span>}{r.forced && <span class="df-chip df-chip--flag">Forced</span>}</span> : <span class="df-muted">—</span>}</td>
                <td class={r.ok ? 'ok' : 'err'}>{r.ok ? '✓' : '×'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

export function MiChecks({ checks, retitled, error }: { checks: MiCheck[]; retitled?: string | null; error?: string | null }) {
  const w = crossCheckWords(checks);
  return (
    <section class="panel" aria-label="Cross-check">
      <div class="panel__head"><span class="h-heading">Cross-check: titles and utp rules against MediaInfo</span><span class="sp"></span>{!error && <span class={w.cls}>{w.text}</span>}</div>
      {error && <div class="msg"><span class="glyph warn">!</span><span class="grow">{error}</span><button class="df-btn btn-sm" type="button" onClick={() => { set({ settingsTab: 'tools', mediainfoView: null }); go('settings'); }}>Settings → Tools</button></div>}
      {!error && checks.length === 0 && <>
        <div class="msg"><span class="glyph ok">✓</span><span class="grow">Formats, channels and bitrates match every title.</span></div>
        <div class="msg"><span class="glyph ok">✓</span><span class="grow">Atmos (JOC), HE-AAC and DTS:X: what the titles say is what MediaInfo finds.</span></div>
      </>}
      {checks.map((c) => (
        <div class="msg"><span class={c.severity === 'error' ? 'glyph err' : c.severity === 'warn' ? 'glyph warn' : 'glyph acc'}>{c.severity === 'error' ? '×' : c.severity === 'warn' ? '!' : 'i'}</span><span class="grow">{c.text}</span></div>
      ))}
      {retitled && <div class="msg"><span class="glyph acc">i</span><span class="grow"><b>{retitled.split(':')[0]}:</b>{retitled.slice(retitled.indexOf(':') + 1)}. Rewritten with mkvpropedit, no new mux.</span></div>}
    </section>
  );
}

export function MiText({ text, canSave, onSave }: { text: string; canSave: boolean; onSave?: () => void }) {
  const [q, setQ] = useState('');
  const [open, setOpen] = useState(true);
  const r = useMemo(() => searchParts(text, q), [text, q]);
  const box = useRef<HTMLInputElement>(null);
  return (
    <section class="panel col mi-panel" aria-label="Full MediaInfo">
      <div class="panel__head wrap">
        <span class="h-heading">MediaInfo — full text</span><span class="df-caption">English, as the tracker's MediaInfo field expects</span><span class="sp"></span>
        <input ref={box} class="cell-input w180" placeholder="Search" value={q} onInput={(e) => setQ((e.target as HTMLInputElement).value)}
          onKeyDown={(e) => { if (e.key === 'Escape') setQ(''); }} aria-label="Search the MediaInfo text" />
        {q.trim() && <span class="df-caption">{r.count} {r.count === 1 ? 'match' : 'matches'}</span>}
        <button class="df-btn btn-sm" type="button" onClick={() => { copyText(text); toast('MediaInfo copied'); }}>Copy</button>
        {canSave && <button class="df-btn btn-sm" type="button" onClick={onSave}>Save as .txt next to the MKV</button>}
        <button class="df-btn df-btn--quiet btn-sm" type="button" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? '▾ Collapse' : '▸ Expand'}</button>
      </div>
      {open && <pre class="mi" onKeyDown={(e) => { if (e.ctrlKey && e.key === 'f') { e.preventDefault(); box.current?.focus(); } }} tabIndex={0}>{r.parts.map((p) => (p.hit ? <mark>{p.text}</mark> : p.text))}</pre>}
    </section>
  );
}

/** Loads `mediainfo` for the episode's muxed file (or a path). */
export function useMediaInfo(args: { ep?: string; path?: string } | null, key: string): { r: MediaInfoResult | null; error: string | null; save: () => Promise<void> } {
  const [r, setR] = useState<MediaInfoResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setR(null);
    setError(null);
    if (!args) return;
    call<MediaInfoResult>('mediainfo', args).then(setR).catch((e) => setError(String(e.message ?? e)));
  }, [key]);
  const save = async () => {
    const x = await safe(() => call<MediaInfoResult>('mediainfo', { ...args, save: true }));
    if (x?.saved) toast(`Saved ${x.saved.split(/[\\/]/).pop()}`);
  };
  return { r, error, save };
}

/** The dialog Season and Sources open (`mediainfoView`). */
export function MediaInfoDialog() {
  const s = useStore();
  const v = s.mediainfoView;
  const { r, error, save } = useMediaInfo(v ? { ep: v.ep, path: v.path } : null, v ? `${v.ep ?? ''}|${v.path ?? ''}` : '');
  if (!v) return null;
  const close = () => set({ mediainfoView: null });
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="mi-title" onKeyDown={(e) => { if (e.key === 'Escape') close(); }}>
      <section class="df-dialog dialog-mi">
        <div class="row"><h2 class="df-dialog__title" id="mi-title">MediaInfo · {r?.file_name ?? v.title ?? ''}</h2><span class="sp"></span><button class="df-btn df-btn--quiet" type="button" onClick={close}>Close <span class="df-kbd">Esc</span></button></div>
        {!r && !error && <div class="col g6"><div class="df-bar"><i style={{ width: '60%' }}></i></div><span class="df-caption">Reading the file with MediaInfo…</span></div>}
        {error && <div class="msg"><span class="glyph warn">!</span><span class="grow">{error}</span></div>}
        {r && <div class="col g10 mi-body">
          <MiSummaryCard sum={r.summary} />
          <MiChecks checks={r.checks} />
          <MiText text={r.text} canSave={r.is_output} onSave={save} />
        </div>}
      </section>
    </div>
  );
}
