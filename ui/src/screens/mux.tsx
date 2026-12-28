// Step 6 Mux: three
// tabs holding four sections — Naming and tracks (the naming form, the
// release name as labelled parts, the output tracks in mux order, the
// utp rule check), Cover · Chapters · Tags · Attachments, and After the
// mux (the file read back, the cross-check, MediaInfo). The head of the
// tabs has the rule check's count and Mux the release file….

import { useEffect, useRef } from 'preact/hooks';
import { call, copyText } from '../bridge';
import { askApproval, go, loadPreview, openApproval, run, toast } from '../actions';
import { MiText, useMediaInfo } from '../components/mediainfo';
import { MuxExtras, RuleCheckExtras } from './muxextras';
import type { OutputPreview, OutTrack } from '../model';
import { cleanNaming, confirmValues, crossCheckWords, EPISODE_FORMS, episodeInputs, fieldOfPart, findingsOf, namingChangedWords, PART_LABEL, ruleOf, shownWords, suggestionOf, suggestionWords, visibleParts } from '../naming';
import { delayWords, fixOf, flagWords, kindTag, NAMING_GROUPS, originWords, readBackRows, ruleHead, ruleLines, writtenWords, type MuxTab } from '../muxwords';
import { provenanceAll } from '../renderwords';
import { get, set, useStore } from '../store';

// ------------------------------------------------------------ naming form

// The naming form: pick lists for the closed lists (utp pages/33),
// combo boxes for the open ones, toggles for the flags, a season/episode
// picker; fields that don't apply are greyed with the reason; every
// suggestion is dotted with its reason.

type Kind = 'text' | 'num' | 'select' | 'combo' | 'toggle';
const LABEL: Record<string, string> = {
  title: 'Name', aka: 'AKA (original title)', locale: 'LOCALE', episode_form: 'Season / episode', year: 'Year', cut: 'Cut', ratio: 'Ratio',
  repack: 'Re-release', edition: 'Edition', tag: 'Tag', kind: 'Type', source: 'Source', region: 'Region', resolution: 'Resolution',
  hdr: 'HDR', vcodec: 'Video codec', acodec: 'Codec', channels: 'Channels', object: 'Object', episode_name: 'Episode name (MKV Title)',
  hybrid: 'Hybrid', three_d: '3D', imdb: 'IMDB', tmdb: 'TMDB', tvdb: 'TVDB',
};
const KIND: Record<string, Kind> = {
  title: 'text', aka: 'text', locale: 'combo', year: 'num', episode_name: 'text', cut: 'combo', edition: 'combo', ratio: 'select', repack: 'select',
  hybrid: 'toggle', three_d: 'toggle', kind: 'select', region: 'select', resolution: 'select', hdr: 'select', vcodec: 'select',
  acodec: 'select', channels: 'select', object: 'select', tag: 'text',
};
const HINT: Record<string, string> = {
  title: 'IMDb international title', aka: 'only if it differs from Name', locale: 'only to tell apart the same name + year',
  cut: 'theatrical is left out', ratio: 'none (original aspect ratio)', repack: 'none', edition: 'Remastered, Restored…',
  tag: 'optional · empty', region: 'none', hdr: 'SDR (none)', vcodec: 'none', source: 'none', object: 'none', episode_name: 'for the MKV title',
};

let timer: ReturnType<typeof setTimeout> | null = null;
function setField(k: string, v: unknown) {
  set((s) => ({ naming: { ...s.naming, [k]: v } }));
  if (timer) clearTimeout(timer);
  timer = setTimeout(loadPreview, 350);
}

function Input({ pv, k, kind, needs, label }: { pv: OutputPreview; k: string; kind: Kind; needs?: boolean; label?: string }) {
  const s = useStore();
  const own = s.naming;
  const r = ruleOf(pv, k);
  const cur = own[k] !== undefined ? own[k] : pv.naming[k];
  const val = cur === null || cur === undefined ? '' : String(cur);
  const ref = useRef<HTMLInputElement & HTMLSelectElement>(null);
  useEffect(() => { if (s.focusField === k) ref.current?.focus(); }, [s.focusField]);
  const sug = suggestionOf(pv, own, k);
  const cls = `cell-input${kind === 'num' ? ' input--mono' : ''}${needs ? ' input--needs' : ''}${sug ? ' input--sug' : ''}`;
  const title = sug ? `Filled for you: ${sug.reason}` : r?.reason;
  const name = label ?? LABEL[k] ?? k;
  if (kind === 'toggle') {
    return <label class="row g6 nfield__toggle" title={title}><input type="checkbox" checked={!!cur} onChange={(e) => setField(k, (e.target as HTMLInputElement).checked)} />{cur ? 'on' : 'off'}</label>;
  }
  if (kind === 'select') {
    const values = r?.values ?? [];
    return (
      <select ref={ref} class={cls} value={val} title={title} aria-label={name} onChange={(e) => setField(k, (e.target as HTMLSelectElement).value)}>
        {!r?.required ? <option value="">{HINT[k] ?? 'none'}</option> : !val ? <option value="">Choose…</option> : null}
        {val && !values.includes(val) && <option value={val}>{val} (not on the list)</option>}
        {values.map((v) => <option value={v}>{v}</option>)}
      </select>
    );
  }
  const list = kind === 'combo' ? `dl-${k}` : undefined;
  return (
    <>
      <input ref={ref} class={cls} value={val} title={title} list={list} placeholder={needs ? 'to fill in' : HINT[k] ?? ''} aria-label={name} inputMode={kind === 'num' ? 'numeric' : undefined}
        onChange={(e) => {
          const t = (e.target as HTMLInputElement).value.trim();
          setField(k, kind === 'num' ? (t === '' ? undefined : Number(t)) : t);
        }} />
      {list && <datalist id={list}>{(r?.values ?? []).map((v) => <option value={v} />)}</datalist>}
    </>
  );
}

function EpisodePicker({ pv }: { pv: OutputPreview }) {
  const s = useStore();
  const own = s.naming;
  const form = String(own.episode_form ?? pv.naming.episode_form ?? 'film');
  const show = episodeInputs(form);
  const sug = suggestionOf(pv, own, 'episode_form');
  return (
    <span class="row g4 nfield__ep">
      <select class={`cell-input${sug ? ' input--sug' : ''}`} value={form} title={sug ? `Filled for you: ${sug.reason}` : 'pages/33: the year goes after the season'} aria-label="Season / episode form"
        onChange={(e) => setField('episode_form', (e.target as HTMLSelectElement).value)}>
        {EPISODE_FORMS.map(([v, w]) => <option value={v}>{w}</option>)}
      </select>
      {show.season && <Input pv={pv} k="season" kind="num" label="Season" />}
      {show.episode && <Input pv={pv} k="episode" kind="num" label="Episode" />}
      {show.daily && <Input pv={pv} k="daily" kind="text" label="Date" />}
      {show.special && <Input pv={pv} k="special" kind="text" label="Special" />}
    </span>
  );
}

/** One field of the form: label with required / optional, the input, and
 * why (the suggestion's reason, else the rule's). */
function Field({ pv, k }: { pv: OutputPreview; k: string }) {
  const s = useStore();
  const own = s.naming;
  if (k === 'imdb' || k === 'tmdb' || k === 'tvdb') {
    return (
      <label class="nfield"><span class="nfield__l">{LABEL[k]}</span>
        <input class="cell-input input--mono" value={pv.ids[k] ?? ''} placeholder={k === 'imdb' ? 'tt…' : k === 'tmdb' ? 'tv/…' : 'series/…'} aria-label={LABEL[k]}
          onChange={(e) => run('project_settings_set', { [k]: (e.target as HTMLInputElement).value || null }).then(loadPreview)} />
        <span class="nfield__why">{pv.ids[k] ? 'from the base’s tags or typed by you' : 'none in the base’s tags · optional'}</span></label>
    );
  }
  const w = shownWords(pv, k);
  if (!w.shown) {
    return <div class="nfield nfield--off" title={w.why}><span class="nfield__l">{LABEL[k] ?? k}</span><span class="nfield__off">—</span><span class="nfield__why">{w.why}</span></div>;
  }
  const kind: Kind = k === 'source' ? (ruleOf(pv, 'source')?.open ? 'combo' : 'select') : KIND[k] ?? 'text';
  const needs = (pv.naming_missing ?? []).includes(k) && own[k] === undefined;
  const sug = suggestionOf(pv, own, k);
  const fs = findingsOf(pv, k);
  const conflicts = (pv.conflicts ?? []).filter((c) => c.field === k);
  return (
    <div class={`nfield${s.focusField === k ? ' nfield--focus' : ''}${k === 'episode_form' ? ' nfield--wide' : ''}`}>
      <span class="nfield__l">{LABEL[k] ?? k} {w.required ? <span class="warn">required</span> : k === 'tag' ? <span class="df-faint">optional</span> : null}</span>
      {k === 'episode_form' ? <EpisodePicker pv={pv} /> : <Input pv={pv} k={k} kind={kind} needs={needs} />}
      <span class="nfield__why">{sug ? sug.reason : needs ? 'to fill in before the mux' : w.why || (w.required ? '' : 'optional')}</span>
      {fs.map((f) => <span class={f.error ? 'err nfield__why' : 'warn nfield__why'}>{f.error ? '× ' : '! '}{f.text}</span>)}
      {conflicts.map((c) => (
        <span class="row g4 wrap nfield__why"><span class="warn">! {c.reason}:</span>
          <button type="button" class={`df-option${String(pv.naming[k]) === c.from_stream ? ' df-option--on' : ''}`} onClick={() => setField(k, c.from_stream)}>{c.from_stream} (stream)</button>
          <button type="button" class={`df-option${String(pv.naming[k]) === c.from_name ? ' df-option--on' : ''}`} onClick={() => setField(k, c.from_name)}>{c.from_name} (name)</button></span>
      ))}
    </div>
  );
}

function NamingForm({ pv }: { pv: OutputPreview }) {
  const s = useStore();
  const toFill = pv.naming_missing ?? [];
  const sugWords = suggestionWords(pv, s.naming);
  const audio = pv.audio_field;
  const audioOff = !!audio && !shownWords(pv, 'acodec').shown;
  return (
    <section class="mux-form" aria-label="Naming">
      <div class="row g8 wrap"><b class="h-heading">Naming</b><span class="df-caption grow">per {pv.naming_form?.rules ?? 'utp pages/33'} · dotted = filled for you, hover for why</span>
        <button class="df-btn btn-sm" type="button" title="Drop what you typed here; take the name from the base again" onClick={() => { set({ naming: {} }); loadPreview(); }}>Take from the base again</button></div>
      <div class="row g6 wrap">
        {sugWords ? <span class="df-chip df-chip--info" title="Values filled from the base file name, the streams or Settings">{sugWords}</span> : <span class="df-chip df-chip--ok"><span class="df-glyph">✓</span>confirmed</span>}
        <button class="df-btn btn-sm" type="button" disabled={!sugWords} onClick={() => { set((st) => ({ naming: { ...st.naming, ...confirmValues(pv, st.naming) } })); loadPreview(); toast('Naming confirmed'); }}>Confirm naming</button>
      </div>
      {toFill.length > 0 && <div class="rline" role="status"><span class="warn">?</span><span class="grow">{pv.naming_missing_words}</span></div>}
      {NAMING_GROUPS.map((g) => {
        const note = g.name === 'Audio field' ? (audioOff ? `— not needed: ${audio!.reason}` : audio?.reason ? `— ${audio.reason}` : '') : g.note;
        return (
          <div class="ngroup">
            <div class="ngroup__head"><b>{g.name}</b> <span class="df-muted">{note}</span></div>
            <div class="ngroup__grid">
              {g.fields.map((k) => (g.name === 'Audio field' && audioOff
                ? <div class="nfield nfield--off"><span class="nfield__l">{LABEL[k]}</span><span class="nfield__off">—</span><span class="nfield__why">not in the name</span></div>
                : <Field pv={pv} k={k} />))}
            </div>
          </div>
        );
      })}
    </section>
  );
}

// ------------------------------------------------------------ right column

function NamePanel({ pv }: { pv: OutputPreview }) {
  const parts = visibleParts(pv.name_parts ?? []);
  return (
    <section class="panel mux-sec" aria-label="Release name">
      <div class="row g8"><b>Release name — click a part to edit its field</b><span class="sp"></span>
        <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => { copyText(pv.release); toast('Release name copied'); }}>Copy</button></div>
      <div class="row g4 wrap">
        {parts.map((p) => (
          <button type="button" class={`np${p.suggested ? ' np--sug' : ''}${p.missing ? ' np--missing' : ''}`} title={`${PART_LABEL[p.field] ?? p.field}${p.suggested ? ' — filled for you, confirm it' : ''}`}
            onClick={() => set({ focusField: fieldOfPart(p.field) })}>
            <b>{p.missing ? `[${PART_LABEL[p.field] ?? p.field}?]` : p.text}</b><i>{PART_LABEL[p.field] ?? p.field}</i>
          </button>
        ))}
      </div>
      <div class="mux-kv">
        <span class="df-muted">File name</span><span class="row g6"><span class="df-mono brk">{pv.file_name}</span>
          <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => { copyText(pv.file_name); toast('File name copied'); }}>Copy</button></span>
        <span class="df-muted">MKV Title</span><span class="df-mono brk">{pv.mkv_title || '(empty)'}</span>
        <span class="df-muted">Folder</span><span>none (a single file) · a season is one flat folder</span>
      </div>
      {!pv.naming.tag && <span class="ok df-caption">✓ no tag — valid, the tag is optional</span>}
    </section>
  );
}

function TrackRow({ t }: { t: OutTrack }) {
  const title = t.kind === 'video' ? `${t.name ?? 'Video'}${t.video ? ` · ${t.video}` : ''}` : t.title ?? t.name ?? '—';
  return (
    <>
      <div class={`otrow${t.findings.some((f) => f.severity === 'error') ? ' otrow--err' : t.findings.length ? ' otrow--warn' : ''}`}>
        <span class="df-mono df-muted">{t.n}</span>
        <span class="df-caption">{kindTag(t.kind)}</span>
        <span class="uk df-mono small ell" lang="uk" title={title}>{title}</span>
        <span class="df-caption ell">{t.kind === 'video' ? '' : t.lang_name}</span>
        <span class="df-caption acc ell">{flagWords(t)}</span>
        <span class="df-caption df-mono">{delayWords(t.delay_ms)}</span>
        <span class="df-caption ell" title={originWords(t)}>{originWords(t)}</span>
      </div>
      {t.findings.map((f) => {
        const fix = fixOf(f);
        return (
          <div class="otrow otrow--note"><span></span><span></span>
            <span class={f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'acc'}>{f.severity === 'error' ? '× ' : f.severity === 'warn' ? '! ' : 'i '}{f.text}
              {fix && t.track && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); set({ selected: t.track!, route: 'roles', inspectorOpen: true, focusField: fix.field }); }}>{fix.label}</a></>}</span>
          </div>
        );
      })}
    </>
  );
}

function TracksPanel({ pv }: { pv: OutputPreview }) {
  return (
    <section class="panel mux-sec p0" aria-label="Output tracks in mux order">
      <div class="mux-sec__head"><b>{pv.tracks.length} output tracks, in mux order</b><span class="df-caption grow">titles per pages/40 from the rendered streams · order, flags and parts are edited in Track roles</span>
        <a class="acc" href="#" onClick={(e) => { e.preventDefault(); go('roles'); }}>Track roles →</a></div>
      <div class="otrow otrow--head df-caption"><span>#</span><span>Kind</span><span>Title</span><span>Language</span><span>Flags</span><span>Delay</span><span>Origin</span></div>
      {pv.tracks.map((t) => <TrackRow t={t} />)}
    </section>
  );
}

function RulePanel({ pv, tab }: { pv: OutputPreview; tab: (t: MuxTab) => void }) {
  const lines = ruleLines(pv);
  return (
    <section class="panel mux-sec" aria-label="utp rule check on the planned file">
      <b>utp rule check on the planned file</b>
      {lines.map((l) => (
        <div class="rline"><span class={l.cls}>{l.glyph}</span><span class={`grow ${l.cls === 'ok' ? '' : l.cls}`}>{l.text}
          {l.go === 'extras' && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); tab('extras'); }}>edit</a></>}</span></div>
      ))}
      <RuleCheckExtras pv={pv} />
      <span class="df-caption">Each finding on a track sits on its row above, with its fix.</span>
    </section>
  );
}

// ------------------------------------------------------------ after the mux

function AfterMux({ pv, muxing, onMux }: { pv: OutputPreview; muxing: boolean; onMux: () => void }) {
  const s = useStore();
  const after = pv.after_mux;
  const { r, error, save } = useMediaInfo(after ? {} : null, after?.file_name ?? '');
  if (muxing) return <div class="mux-empty"><div class="rline"><span class="acc">▸</span><span class="grow">Muxing… then re-checking {pv.tracks.filter((t) => t.kind !== 'video').length} tracks from the written file. The progress is in the status bar.</span></div></div>;
  if (!after) {
    return (
      <div class="mux-empty"><div class="panel empty-panel"><div class="empty">
        <span class="h-title ink">Not muxed yet.</span>
        <span>Mux the release file… writes it; then every track is read back here, checked against MediaInfo, with the full MediaInfo text.</span>
      </div></div></div>
    );
  }
  const w = writtenWords(after);
  const changed = namingChangedWords(after.file_name, pv.file_name);
  const rows = readBackRows(after, pv.tracks);
  const prov = provenanceAll(s.renderOv?.fits ?? []);
  const cc = crossCheckWords(after.mediainfo_checks ?? []);
  return (
    <div class="mux-after">
      <div class="mux-after__main">
        <section class={`panel mux-sec ${after.errors ? 'mux-sec--err' : 'mux-sec--ok'}`} aria-label="Written">
          <div class="row g8 wrap"><b class="h-heading">{after.errors ? '× Written, with errors' : '✓ Written'}</b><span class="df-mono brk">{w.name}</span>{w.facts && <span class="df-muted">· {w.facts}</span>}<span class="sp"></span>
            <button class="df-btn btn-sm" type="button" onClick={() => call('app_open_folder', { what: 'output' }).catch((e) => toast(String(e.message ?? e), true))}>Open the folder</button>
            <button class="df-btn btn-sm" type="button" disabled={!prov.lines.length} onClick={() => { copyText(prov.all); toast('Processing log copied'); }}>Copy the processing log</button>
            <button class="df-btn btn-sm" type="button" onClick={onMux}>Mux again…</button></div>
          {after.retitled_words && <div class="acc">i {after.retitled_words}</div>}
          {changed ? <div class="warn" role="status">! {changed}</div> : <div class="df-caption">When the naming changes after this, it says so here: "Naming changed since this mux — mux again to use the new name".</div>}
          {after.qc_override && <div class="warn">Muxed despite a failing check: “{after.qc_override}”</div>}
        </section>
        <section class="panel mux-sec p0" aria-label="Every track read back from the file">
          <div class="mux-sec__head"><b>Every track read back from the file</b><span class="df-caption">MediaInfo + the post-mux sync check</span></div>
          <div class="rbrow rbrow--head df-caption"><span>#</span><span>Title</span><span>Format</span><span>Ch.</span><span>kbps</span><span>Flags</span><span>Check</span></div>
          {rows.map((x) => (
            <div class="rbrow"><span class="df-muted">{x.n}</span><span class="uk df-mono small ell" lang="uk" title={x.title}>{x.title}</span><span>{x.format}</span><span>{x.ch}</span><span class="df-mono">{x.kbps}</span><span class="acc">{x.flags}</span><span class={x.ok ? 'ok' : 'err'}>{x.check}</span></div>
          ))}
          {!rows.length && <div class="rline"><span class="warn">!</span><span class="grow">{after.mediainfo_error ?? 'MediaInfo did not read the file.'}</span></div>}
          <div class="rline"><span class={after.errors ? 'err' : 'ok'}>{after.errors ? '×' : '✓'}</span><span class="grow">utp rules on the written file: {after.errors ? `${after.errors} errors` : after.notes ? `${after.notes} ${after.notes === 1 ? 'note' : 'notes'}` : 'no notes'}</span></div>
        </section>
        <section class="panel mux-sec" aria-label="Cross-check">
          <div class="row g8"><b>Cross-check: titles and name against MediaInfo</b><span class="sp"></span>{!after.mediainfo_error && <span class={cc.cls}>{cc.text}</span>}</div>
          {after.mediainfo_error && <div class="rline"><span class="warn">!</span><span class="grow">{after.mediainfo_error}</span><button class="df-btn btn-sm" type="button" onClick={() => { set({ settingsTab: 'tools' }); go('settings'); }}>Settings → Tools</button></div>}
          {!after.mediainfo_error && !(after.mediainfo_checks ?? []).length && <div class="rline"><span class="ok">✓</span><span class="grow">The release name and every title match what MediaInfo reads (resolution, HDR, Atmos, HE-AAC, DTS:X).</span></div>}
          {(after.mediainfo_checks ?? []).map((c) => {
            const t = c.track != null ? pv.tracks.find((x) => x.n === c.track) : undefined;
            return (
              <div class="rline"><span class={c.severity === 'error' ? 'err' : c.severity === 'warn' ? 'warn' : 'acc'}>{c.severity === 'error' ? '×' : c.severity === 'warn' ? '!' : 'i'}</span>
                <span class="grow">{c.text}{t?.track && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); set({ selected: t.track!, route: 'roles', inspectorOpen: true, focusField: 'title' }); }}>fix the title</a></>}</span></div>
            );
          })}
        </section>
      </div>
      <div class="mux-after__mi">
        {r && <MiText text={r.text} canSave={r.is_output} onSave={save} />}
        {!r && !error && <div class="panel mux-sec"><span class="df-caption">Reading the file with MediaInfo…</span></div>}
        {error && <div class="panel mux-sec"><div class="rline"><span class="warn">!</span><span class="grow">{error}</span></div></div>}
      </div>
    </div>
  );
}

// ------------------------------------------------------------ the screen

const TABS: [MuxTab, string][] = [['naming', 'Naming and tracks'], ['extras', 'Cover · Chapters · Tags · Attachments'], ['after', 'After the mux']];

export function MuxScreen() {
  const s = useStore();
  const pv = s.preview;
  const tab = s.muxTab;
  const setTab = (t: MuxTab) => set({ muxTab: t });
  const failed = (s.renderOv?.fits ?? []).filter((f) => f.qc?.overall === 'fail');
  const muxing = s.jobs.some((j) => j.kind === 'mux' && (j.state === 'running' || j.state === 'queued'));
  const waiting = s.approvals.find((a) => a.state === 'pending' && a.plain?.what === 'mux');
  const toFill = pv?.naming_missing ?? [];
  const fitsR = s.renderOv?.fits ?? [];
  const allRendered = fitsR.length > 0 && fitsR.every((f) => f.rendered);
  // After a mux finishes, its tab shows the file read back.
  const was = useRef(muxing);
  useEffect(() => { if (was.current && !muxing) set({ muxTab: 'after' }); was.current = muxing; }, [muxing]);
  const mux = async () => {
    if (waiting) { openApproval(waiting.id); return; }
    const naming = cleanNaming(get().naming);
    // A failing check: the reason is asked in the dialog.
    await askApproval('mux', failed.length ? { naming, reason_at_approval: true } : { naming });
  };
  const head = pv ? ruleHead(pv.counts) : null;
  return (
    <main class="content">
      <div class="mux-tabs" role="tablist" aria-label="Mux">
        {TABS.map(([k, w]) => (
          <button type="button" role="tab" aria-selected={tab === k} class={tab === k ? 'mux-tab on' : 'mux-tab'} onClick={() => setTab(k)}>{w}{k === 'after' && pv?.after_mux ? ' ✓' : ''}</button>
        ))}
        <span class="sp"></span>
        {head && <span class={`df-caption ${head.cls}`}>{head.text}</span>}
        {pv && <button class="df-btn df-btn--primary" type="button" disabled={muxing || toFill.length > 0}
          title={toFill.length ? pv.naming_missing_words ?? 'Fill in the naming first' : failed.length ? 'A check failed: the mux asks for a reason' : ''} onClick={mux}>
          {muxing ? 'Muxing…' : waiting ? 'Waiting for your approval — open' : 'Mux the release file…'}
        </button>}
      </div>
      {!pv && !allRendered && (
        <div class="screenbody"><div class="panel empty-panel"><div class="empty">
          <span class="h-title ink">Render first.</span>
          <span>The final output needs every fitted dub rendered{fitsR.some((f) => !f.rendered) ? ` (not yet: ${fitsR.filter((f) => !f.rendered).map((f) => f.name).join(', ')})` : ''}.</span>
          <button class="df-btn df-btn--primary" type="button" onClick={() => go('render')}>Go to Render + QC <span class="df-kbd">Ctrl+5</span></button>
          {s.previewError && s.details && <span class="df-caption">{s.previewError}</span>}
        </div></div></div>
      )}
      {!pv && allRendered && (
        <div class="screenbody"><div class="panel empty-panel"><div class="empty">
          <span class="h-title ink">The preview couldn't be built.</span>
          <span>{s.previewError ?? 'Loading the final output…'}</span>
          <button class="df-btn" type="button" onClick={() => loadPreview()}>Try again</button>
        </div></div></div>
      )}
      {pv && tab === 'naming' && (
        <div class="mux-naming">
          <NamingForm pv={pv} />
          <div class="mux-right">
            <NamePanel pv={pv} />
            <TracksPanel pv={pv} />
            <RulePanel pv={pv} tab={setTab} />
          </div>
        </div>
      )}
      {pv && tab === 'extras' && <MuxExtras pv={pv} />}
      {pv && tab === 'after' && <AfterMux pv={pv} muxing={muxing} onMux={mux} />}
    </main>
  );
}
