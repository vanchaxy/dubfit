// Step 1 — Base and sources: one list of
// every file with the base's radio button, each file's streams and import
// check, MediaInfo, Remove and Relink; the inspector of the selected file
// (the base by default); Add files… and drop anywhere; the empty state
// before a base is chosen.

import { askConfirm } from '../ask';
import { useEffect } from 'preact/hooks';
import { addFiles, chooseBase, go, run } from '../actions';
import { call, pickPath } from '../bridge';
import { ACCEPTED_KINDS, BASE_RADIO_TITLE, baseChangeQuestion, diagFindings, diagWords, fileRows, intakeTitle, streamLines, type Diag, type DiagFinding, type DiagNote, type FileRow } from '../intake';
import type { PoolSource, Summary } from '../model';
import { get, set, useStore } from '../store';

const Upload = ({ size = 16 }: { size?: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
    <path d="M12 16V4"></path><path d="m7 9 5-5 5 5"></path><path d="M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3"></path>
  </svg>
);

function dur(s?: number | null) {
  if (!s) return '';
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = s % 60;
  return `${h ? `${h}:` : ''}${String(m).padStart(h ? 2 : 1, '0')}:${x.toFixed(3).padStart(6, '0')}`;
}

const setDiag = (path: string, d: Diag) => set((s) => ({ diags: { ...s.diags, [path]: d } }));

let checking = false;
/** The import check of every file not checked yet, one file at a time
 * (each reads the file once; its demuxed streams are cached for Sync). */
async function checkFiles() {
  if (checking) return;
  checking = true;
  try {
    for (;;) {
      const s = get();
      const next = [...s.pool].sort((a, b) => Number(b.base) - Number(a.base) || a.id - b.id).find((p) => !p.missing && !s.diags[p.path]);
      if (!next || get().route !== 'intake') break;
      setDiag(next.path, { state: 'checking' });
      const r = await call<{ findings?: DiagFinding[]; notes?: DiagNote[] }>('diagnose_source', { id: String(next.id) })
        .then((x) => ({ state: 'done', findings: diagFindings(x) }) as Diag)
        .catch((e) => ({ state: 'failed', error: String(e?.message ?? e) }) as Diag);
      setDiag(next.path, r);
    }
  } finally {
    checking = false;
  }
}

/** Another file becomes the base; asks first when synced dubs would start
 * over. False when the user said no. */
async function makeBase(f: FileRow): Promise<boolean> {
  const sum = await call<Summary>('analysis_summary').catch(() => null);
  const analysed = (sum?.tracks ?? []).filter((t) => t.kind === 'audio' && t.state === 'analyzed').length;
  const q = baseChangeQuestion(f.name, analysed);
  if (q && !(await askConfirm({ title: `Make ${f.name} the base?`, body: q, ok: 'Make it the base' }))) return false;
  await run('base_set', { id: f.id }, `${f.name} is the base`);
  return true;
}

async function relink(f: FileRow) {
  const p = await pickPath('file', `Find ${f.name}`);
  if (p[0]) await run('source_relink', { id: f.id, path: p[0] }, `${f.name} found again`);
}

async function remove(f: FileRow) {
  if (f.base && !(await askConfirm({ title: `Remove the base ${f.name}?`, body: 'Its tracks leave the release; choose another base after. It is one undo step.', ok: 'Remove', danger: true }))) return;
  await run('source_remove', { id: f.id }, `Removed ${f.name}`);
}

function FileList({ rows, sel }: { rows: FileRow[]; sel: number | null }) {
  const anyBase = rows.some((r) => r.base);
  return (
    <div class="panel ilist" role="table" aria-label="Files">
      <div class="ilist__row ilist__head" role="row"><span></span><span>File</span><span>Streams</span><span>On import</span><span></span></div>
      {rows.map((f) => (
        <div class={`ilist__row${f.id === sel ? ' on' : ''}${f.base ? ' ilist__row--base' : ''}`} role="row" aria-selected={f.id === sel} onClick={() => set({ intakeSel: f.id })}>
          <span>{f.canBase && <input type="radio" name="base" checked={f.base} data-base={f.base ? '1' : ''} aria-label={`Make ${f.name} the base`} title={BASE_RADIO_TITLE}
            onClick={(e) => e.stopPropagation()} onChange={async () => {
              // Said no: the radios show the base again.
              if (!f.base && !(await makeBase(f))) {
                document.querySelectorAll<HTMLInputElement>('input[name="base"]').forEach((x) => { x.checked = x.dataset.base === '1'; });
              }
            }} />}</span>
          <span class="minw0"><b class="ell blk" title={f.path}>{f.name}</b><span class="df-caption">{f.kind}{f.missing && <span class="err"> · missing</span>}</span></span>
          <span class="df-muted small">{f.streams}</span>
          <span class={`small ${f.diag.cls}`} title={f.diag.more.join('\n')}><span aria-hidden="true">{f.diag.glyph}</span> {f.diag.text}</span>
          <span class="row g4 end">
            {f.missing
              ? <button class="df-btn btn-xs" type="button" onClick={(e) => { e.stopPropagation(); relink(f); }}>Relink…</button>
              : <button class="df-btn btn-xs" type="button" onClick={(e) => { e.stopPropagation(); set({ mediainfoView: { path: f.path, title: f.name } }); }}>MediaInfo</button>}
            <button class="df-btn btn-xs" type="button" aria-label={`Remove ${f.name}`} title="Remove this file and its tracks" onClick={(e) => { e.stopPropagation(); remove(f); }}>×</button>
          </span>
        </div>
      ))}
      {!anyBase && rows.length > 0 && <div class="msg"><span class="glyph warn">!</span><span class="grow">No base yet: choose the file whose video you keep with its round button, or add a release with video.</span></div>}
      <div class="drop ilist__drop" onClick={() => addFiles()}><Upload /> Drop more: {ACCEPTED_KINDS}</div>
    </div>
  );
}

function Inspector({ src }: { src?: PoolSource }) {
  const s = useStore();
  if (!s.inspectorOpen) return (
      <aside class="inspector inspector--rail" aria-label="Inspector, collapsed">
        <button class="tbtn" type="button" aria-label="Show inspector" onClick={() => set({ inspectorOpen: true })}>◂</button>
        <span class="section-label vertical">Inspector · file</span>
      </aside>
    );
  const g = src && s.roles?.groups.find((x) => x.source === src.id);
  const rows = src ? fileRows([src], s.roles, s.diags) : [];
  const f = rows[0];
  const d = src ? s.diags[src.path] : undefined;
  const findings = d?.state === 'done' ? d.findings : [];
  return (
    <aside class="inspector inspector--wide" aria-label="Inspector">
      <div class="inspector__head">
        <span class="row"><span class="section-label">Inspector · file</span><span class="sp"></span>
          {s.compact && <button class="tbtn" type="button" aria-label="Hide inspector" onClick={() => set({ inspectorOpen: false })}>▸</button>}</span>
        <span class="h-title ell" title={f?.path}>{!src ? 'Nothing selected' : src.base && g ? `${g.title} — the base` : f?.name}</span>
        {src && <span class="df-caption ell" title={src.path}>{f?.name}{src.duration_secs ? ` · ${dur(src.duration_secs)}` : ''}{src.chapters ? ` · ${src.chapters} chapters` : ''}{src.fonts ? ` · ${src.fonts} fonts` : ''}</span>}
      </div>
      <div class="inspector__body inspector__scroll">
        {!src && <p class="m0 df-caption">Select a file to see its streams and import check.</p>}
        {src && <>
          <div class="istreams">
            {streamLines(g).map((x) => (
              <div class="istream"><span class="df-caption">{x.kind}</span><span class="minw0"><b>{x.name}</b><span class="df-caption blk ell" title={x.detail}>{x.detail}</span></span><span class="df-caption">{x.note}</span></div>
            ))}
          </div>
          <span class="section-label">On import</span>
          {f?.missing ? <span class="err">× The file is not where it was. Relink… finds it again; its tracks, fits and decisions stay.</span>
            : !d || d.state !== 'done' ? <span class={diagWords(d).cls}>{diagWords(d).glyph} {diagWords(d).text}</span>
            : findings.length === 0 ? <span class="ok">✓ no CRC errors, no clipping, no fps hint, nothing to note</span>
            : findings.map((x) => {
              const w = diagWords({ state: 'done', findings: [x] });
              return <span class={w.cls} title={x.detail}><span aria-hidden="true">{w.glyph}</span> {x.message}
                {s.details && x.detail && <span class="df-caption blk df-mono">{x.detail}</span>}</span>;
            })}
          <div class="row g6">
            {!f?.missing && <button class="df-btn btn-sm" type="button" onClick={() => set({ mediainfoView: { path: src.path, title: f?.name } })}>MediaInfo</button>}
            {d && d.state !== 'checking' && <button class="df-btn df-btn--quiet btn-sm" type="button" onClick={() => { set((st) => { const n = { ...st.diags }; delete n[src.path]; return { diags: n }; }); checkFiles(); }}>Check again</button>}
          </div>
          {src.base && <span class="df-caption">Database IDs (IMDB, TMDB, TVDB) read from its tags are on Mux → Naming, where they can be changed.</span>}
        </>}
        {s.season && <span class="df-faint">Season projects add each episode's files by themselves from the season's groups.</span>}
      </div>
    </aside>
  );
}

export function IntakeScreen() {
  const s = useStore();
  const rows = fileRows(s.pool, s.roles, s.diags);
  const base = s.pool.find((p) => p.base);
  const sel = s.pool.find((p) => p.id === s.intakeSel) ?? base ?? s.pool[0];
  useEffect(() => { void checkFiles(); }, [s.pool.map((p) => p.path).join('|')]);
  if (!s.pool.length) {
    return (
      <main class="content">
        <div class="screenhead">
          <div class="col g2"><h1 class="h-title-lg">Base and sources</h1>
            <span class="df-muted">First the base: the release whose video you keep. Its original-language audio is the sync reference.</span></div>
        </div>
        <div class="screenbody">
          <div class="drop empty drop--big" onClick={chooseBase}>
            <Upload size={22} />
            <span class="h-title ink">Choose the release whose video you'll keep</span>
            <span>Usually the Blu-ray, English or original-language release. Drop it here — or every file at once, dubs and subtitles too.</span>
            <button class="df-btn df-btn--primary" type="button">Browse…</button>
            <span class="df-caption">{ACCEPTED_KINDS}</span>
          </div>
        </div>
      </main>
    );
  }
  const baseOnly = s.workflow?.steps[1]?.text === 'Done · the base is enough';
  return (
    <>
      <main class="content">
        <div class="screenhead">
          <div class="col g2 minw0"><h1 class="h-title-lg">{intakeTitle(s.pool.length)}</h1>
            <span class="df-muted">Drop files or folders anywhere here. The base is the release whose video you keep; every stream of every file goes into one pool for Track roles.</span></div>
          <span class="sp"></span>
          <button class="df-btn" type="button" onClick={() => addFiles()}>Add files…</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!base} onClick={() => go('roles')}>Continue to Track roles <span class="df-kbd">Ctrl+2</span></button>
        </div>
        <div class="screenbody scroll">
          <FileList rows={rows} sel={sel?.id ?? null} />
          {base && s.pool.length === 1 && (baseOnly ? (
            <div class="msg panel"><span class="glyph ok">✓</span><span class="grow">The base is enough — its own tracks go to the output. Add files any time to change that.</span>
              <button class="df-btn btn-sm" type="button" onClick={() => run('project_settings_set', { base_only: false })}>Undo</button></div>
          ) : (
            <div class="msg panel"><span class="glyph acc">i</span><span class="grow">Add the Ukrainian dubs and subtitles — or, if the base already has everything (for example a Ukrainian track to keep), say so.</span>
              <button class="df-btn btn-sm" type="button" onClick={() => run('project_settings_set', { base_only: true }, 'Sources: the base is enough')}>The base is enough</button></div>
          ))}
        </div>
      </main>
      <Inspector src={sel} />
    </>
  );
}
