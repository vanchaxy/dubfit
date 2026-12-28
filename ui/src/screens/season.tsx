// The Season dashboard: create or open a
// season; one row per episode (step, exceptions, open in Check,
// re-encoded, final sync, QC · MediaInfo, Open); the template card (from
// which episode, what it carries, what is measured again, Edit); the
// groups with their counts and Assign… for a file no episode took; Add a
// group of files…, Apply the template to open episodes… and Approve all
// pending (N)… (one dialog listing every request; only the user approves).

import { useState } from 'preact/hooks';
import { call, CallError, pickPath } from '../bridge';
import { go, loadSeason, recentSeasons, refresh, rememberSeason, run, toast } from '../actions';
import type { Approval } from '../model';
import { get, set, useStore } from '../store';
import {
  approveAllRows, exceptionCell, groupCount, MEASURED_AGAIN, openWords, qcMiWords, reencodedWords, stepWords, syncWords, templateCarries, unplacedRows,
  type EpisodeRow,
} from '../words4';

// ------------------------------------------------------------ actions

async function safe<T>(f: () => Promise<T>): Promise<T | undefined> {
  set((s) => ({ busy: s.busy + 1 }));
  try {
    return await f();
  } catch (e) {
    toast(e instanceof CallError ? e.message : String(e), true);
    return undefined;
  } finally {
    set((s) => ({ busy: s.busy - 1 }));
  }
}

export async function openSeason() {
  const [p] = await pickPath('season_open', 'Open a season');
  if (!p) return;
  if (await safe(() => call('season_open', { path: p }))) {
    rememberSeason(p);
    await refresh();
    go('season');
  }
}

export async function openSeasonPath(p: string) {
  if (await safe(() => call('season_open', { path: p }))) {
    rememberSeason(p);
    await refresh();
    go('season');
  }
}

/** Opens an episode's project into the normal workspace. */
export async function openEpisode(ep: string) {
  const r = await safe(() => call('episode_select', { ep }));
  if (!r) return;
  set({ loaded: false });
  await refresh();
  const w = get().workflow;
  go(w ? Math.max(1, Math.min(w.current, 7)) : 'roles');
}

async function applyTemplate(eps: string[], force: boolean, fingerprintsOnly: boolean) {
  const jobs = await safe(() => call<{ episode: string; job_id: number }[]>('template_apply', { eps, force, ...(fingerprintsOnly ? { detect_ads: false } : {}) }));
  if (!jobs) return;
  set((s) => ({ seasonJobs: { ...s.seasonJobs, ...Object.fromEntries(jobs.map((j) => [j.episode, { id: j.job_id, progress: 0, stage: 'queued' }])) } }));
  toast(jobs.length ? `Applying the template to ${jobs.length} ${jobs.length === 1 ? 'episode' : 'episodes'}` : 'Nothing to apply — every episode is rendered (choose “redo rendered too”)');
}

/** A season job's event (from the app's event handler). */
export function seasonJobEvent(ev: { event: string; id?: number; fraction?: number; message?: string; record?: any }): boolean {
  const jobs = get().seasonJobs;
  const id = ev.id ?? ev.record?.id;
  const ep = Object.keys(jobs).find((k) => jobs[k].id === id);
  if (!ep) return false;
  if (ev.event === 'finished') {
    set((s) => {
      const n = { ...s.seasonJobs };
      delete n[ep];
      return { seasonJobs: n };
    });
    if (ev.record?.state === 'failed') toast(`${ep}: ${ev.record?.error ?? 'the template could not be applied'}`, true);
    loadSeason();
  } else if (ev.event === 'progress') {
    set((s) => ({ seasonJobs: { ...s.seasonJobs, [ep]: { ...s.seasonJobs[ep], progress: ev.fraction ?? 0, stage: ev.message ?? '' } } }));
  }
  return true;
}

// ------------------------------------------------------------ create / open

interface GroupForm { name: string; dir: string }

function CreateSeason() {
  const [path, setPath] = useState('');
  const [base, setBase] = useState('');
  const [groups, setGroups] = useState<GroupForm[]>([{ name: 'Ukrainian dub', dir: '' }]);
  const browse = async (kind: 'folder' | 'season_save', f: (p: string) => void, title: string) => {
    const [p] = await pickPath(kind, title);
    if (p) f(p);
  };
  const create = async () => {
    const r = await safe(() => call('season_create', {
      path, match_now: true,
      groups: [{ name: 'base', role: 'base', dir: base }, ...groups.filter((g) => g.dir).map((g) => ({ name: g.name || 'extra', role: 'extra', dir: g.dir }))],
    }));
    if (r) {
      rememberSeason(path);
      await refresh();
      go('season');
    }
  };
  const recent = recentSeasons();
  return (
    <main class="content">
      <div class="screenhead"><div class="col g2"><h1 class="h-title-lg">New season</h1>
        <span class="df-muted">One project per episode, made from one template. Add the base videos folder and the dubs folder.</span></div>
        <span class="sp"></span><button class="df-btn" type="button" onClick={openSeason}>Open a season…</button></div>
      <div class="screenbody scroll">
        <section class="df-card season-form" aria-label="New season">
          <label class="field"><span>Season file</span>
            <span class="row grow"><input class="input input--mono grow" value={path} placeholder="Choose where the season file goes…" onInput={(e) => setPath((e.target as HTMLInputElement).value)} />
              <button class="df-btn" type="button" onClick={() => browse('season_save', setPath, 'New season file')}>Browse…</button></span></label>
          <label class="field"><span>Base videos</span>
            <span class="row grow"><input class="input input--mono grow" value={base} placeholder="The folder with the episodes whose video you keep" onInput={(e) => setBase((e.target as HTMLInputElement).value)} />
              <button class="df-btn" type="button" onClick={() => browse('folder', setBase, 'Base videos folder')}>Browse…</button></span></label>
          {groups.map((g, i) => (
            <div class="field">
              <input class="input" aria-label="Group name" value={g.name} onInput={(e) => setGroups(groups.map((x, j) => (j === i ? { ...x, name: (e.target as HTMLInputElement).value } : x)))} />
              <span class="row grow"><input class="input input--mono grow" value={g.dir} placeholder="Folder with the dub or subtitle files" aria-label={`${g.name} folder`} onInput={(e) => setGroups(groups.map((x, j) => (j === i ? { ...x, dir: (e.target as HTMLInputElement).value } : x)))} />
                <button class="df-btn" type="button" onClick={() => browse('folder', (p) => setGroups(groups.map((x, j) => (j === i ? { ...x, dir: p } : x))), `${g.name} folder`)}>Browse…</button>
                <button class="df-btn df-btn--quiet" type="button" aria-label={`Remove ${g.name}`} onClick={() => setGroups(groups.filter((_, j) => j !== i))}>Remove</button></span>
            </div>
          ))}
          <div class="row"><button class="df-btn df-btn--quiet" type="button" onClick={() => setGroups([...groups, { name: `Group ${groups.length + 2}`, dir: '' }])}>Add group…</button>
            <span class="sp"></span>
            <button class="df-btn df-btn--primary" type="button" disabled={!path || !base} onClick={create}>Create and match episodes</button></div>
          <span class="df-caption">Files are matched to episodes by S01E03, 1x03, E03 or “Episode 3” in their names, then by length. Unclear matches are listed — nothing is guessed silently.</span>
        </section>
        {recent.length > 0 && (
          <div class="col recent"><span class="section-label">Recent seasons</span>
            {recent.map((p) => <button class="recent__item" type="button" onClick={() => openSeasonPath(p)}><span class="h-heading">{p.split(/[\\/]/).pop()?.replace(/\.dubseason$/, '')}</span></button>)}</div>
        )}
      </div>
    </main>
  );
}

// ------------------------------------------------------------ dashboard

function ApproveAllDialog({ list, rows, close }: { list: Approval[]; rows: EpisodeRow[]; close: () => void }) {
  const items = approveAllRows(list, rows);
  const ok = async () => {
    close();
    const r = await safe(() => call<{ approved: number[]; failed: { id: number; error: string }[] }>('app_approve_all', { ids: items.map((a) => a.id) }));
    if (r) toast(`Approved ${r.approved.length} of ${items.length}${r.failed.length ? ` — ${r.failed.length} could not be approved` : ''}`, r.failed.length > 0);
    await refresh();
    loadSeason();
  };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="aa-title" onKeyDown={(e) => e.key === 'Escape' && close()}>
      <section class="df-dialog dialog-620">
        <h2 class="df-dialog__title" id="aa-title">Approve {items.length} pending {items.length === 1 ? 'request' : 'requests'}?</h2>
        <p class="m0">Each runs as if you approved it on its own; nothing else is approved. Open one from Approvals to see its exact commands.</p>
        <div class="panel aa-list" role="list">
          {items.map((a) => (
            <div class="aa-row" role="listitem"><b class="df-mono">{a.episode}</b><span class="grow">{a.what}</span><span class="df-caption">{a.who}</span></div>
          ))}
        </div>
        <div class="row end">
          <button class="df-btn" type="button" autoFocus onClick={close}>Cancel</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!items.length} onClick={ok}>Approve all {items.length}</button>
        </div>
      </section>
    </div>
  );
}

/** Apply the template to open episodes…: which episodes, the options. */
function ApplyDialog({ rows, tmplEp, close }: { rows: EpisodeRow[]; tmplEp?: string; close: () => void }) {
  const s = useStore();
  const [force, setForce] = useState(false);
  const [fp, setFp] = useState(false);
  const done = (r: EpisodeRow) => ['rendered', 'muxed'].includes(r.status);
  const cand = rows.filter((r) => r.id !== tmplEp && !s.seasonJobs[r.id]);
  const shown = cand.filter((r) => force || !done(r));
  const [off, setOff] = useState<string[]>([]);
  const pick = shown.filter((r) => !off.includes(r.id)).map((r) => r.id);
  const go_ = async () => { close(); await applyTemplate(pick, force, fp); };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="ap2-title" onKeyDown={(e) => e.key === 'Escape' && close()}>
      <section class="df-dialog dialog-560">
        <h2 class="df-dialog__title" id="ap2-title">Apply template v{s.season?.template?.version} to {pick.length} {pick.length === 1 ? 'episode' : 'episodes'}?</h2>
        <p class="m0">Each runs as a task: its files are added, its tracks laid out as in the template, then synced and checked on their own. Rendered episodes are left alone unless you tick them in.</p>
        <div class="panel aa-list">
          {shown.map((r) => {
            const on = !off.includes(r.id);
            return <label class="aa-row"><input type="checkbox" checked={on} aria-label={`Apply to ${r.id}`} onChange={() => setOff(on ? [...off, r.id] : off.filter((x) => x !== r.id))} /><b class="df-mono">{r.id}</b><span class="grow df-caption">{stepWords(r).text}{done(r) ? ' · rendered: applying again redoes it' : ''}</span></label>;
          })}
          {!shown.length && <div class="aa-row"><span class="df-caption">Every episode is rendered or applying. Tick "Redo rendered episodes too" to apply again.</span></div>}
        </div>
        <label class="row g4"><input type="checkbox" checked={force} onChange={(e) => setForce((e.target as HTMLInputElement).checked)} /> <span>Redo rendered episodes too</span></label>
        <label class="row g4"><input type="checkbox" checked={fp} onChange={(e) => setFp((e.target as HTMLInputElement).checked)} /> <span>Ads: known promos by fingerprint only (faster; no speech recognition)</span></label>
        <div class="row end">
          <button class="df-btn" type="button" autoFocus onClick={close}>Cancel</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!pick.length} onClick={go_}>Apply to {pick.length}</button>
        </div>
      </section>
    </div>
  );
}

function TemplateCard() {
  const s = useStore();
  const info = s.season!.info;
  const t = s.season!.template;
  const eps = info.episodes.map((e) => e.id);
  const [from, setFrom] = useState(t?.from_episode ?? eps[0] ?? '');
  const [making, setMaking] = useState(false);
  const make = async () => {
    setMaking(false);
    const r = await safe(() => call('template_create', { from_ep: from }));
    if (r) toast(`Template made from ${from} — apply it to the open episodes when ready`);
    loadSeason();
  };
  const carries = templateCarries(t);
  return (
    <section class="season-card" aria-label="Season template">
      <div class="row"><b class="h-heading">{t ? `Template · from ${t.from_episode}` : 'Template · none yet'}</b>{t && <span class="df-caption"> · v{t.version}</span>}<span class="sp"></span>
        <button class="df-btn btn-xs" type="button" aria-expanded={making} title="Make the template again from an episode (finished episodes keep theirs)" onClick={() => setMaking(!making)}>{t ? 'Edit' : 'Make…'}</button></div>
      {making && (
        <div class="row g6">
          <label class="row g4"><span class="df-caption">From episode</span>
            <select class="input input--sm" value={from} onChange={(e) => setFrom((e.target as HTMLSelectElement).value)}>{eps.map((e) => <option value={e}>{e}</option>)}</select></label>
          <button class="df-btn df-btn--primary btn-xs" type="button" disabled={!from} onClick={make}>{t ? 'Make a new version' : 'Make the template'}</button>
        </div>
      )}
      {t ? (
        <>
          <span class="df-muted">Carries:</span>
          {carries.map((c) => <span>· {c}</span>)}
          <span class="df-muted mt4">Measured again in every episode:</span>
          {MEASURED_AGAIN.map((m) => <span class="df-muted">· {m}</span>)}
        </>
      ) : <span class="df-caption">Finish one episode by hand (usually S01E01: roles, sync, Check, render), then make the template from it.</span>}
    </section>
  );
}

function AssignRow({ path, name, group }: { path: string; name: string; group: string | null }) {
  const s = useStore();
  const [open, setOpen] = useState(false);
  const eps = s.season!.info.episodes.map((e) => e.id);
  const [ep, setEp] = useState(eps[0] ?? '');
  const assign = async () => {
    setOpen(false);
    const r = await safe(() => call('episode_assign', { file: path, ep, ...(group ? { group } : {}) }));
    if (r) toast(`${name} → ${ep}`);
    await refresh();
    loadSeason();
  };
  return (
    <span class="col g2">
      <span class="row g6"><span class="grow ell warn" title={path}>! {name}</span>
        <button class="df-btn btn-xs" type="button" aria-expanded={open} onClick={() => setOpen(!open)}>Assign…</button></span>
      {open && (
        <span class="row g6"><span class="df-caption">to</span>
          <select class="input input--sm" aria-label={`Episode for ${name}`} value={ep} onChange={(e) => setEp((e.target as HTMLSelectElement).value)}>{eps.map((e) => <option value={e}>{e}</option>)}</select>
          <span class="df-caption">{group ? `as ${group}` : ''}</span>
          <button class="df-btn df-btn--primary btn-xs" type="button" disabled={!ep} onClick={assign}>Assign</button></span>
      )}
    </span>
  );
}

function Groups() {
  const s = useStore();
  const info = s.season!.info;
  const unplaced = unplacedRows(info);
  return (
    <section class="season-card" aria-label="Groups">
      <b class="h-heading">Groups — where each episode's files come from</b>
      {info.groups.map((g) => {
        const c = groupCount(g, info);
        return <span class="season-group"><span class="ell" title={g.dir ?? ''}>{g.role === 'base' ? `Base · ${g.dir?.split(/[\\/]/).filter(Boolean).pop() ?? g.name}` : g.name}</span><span class={c.ok ? 'ok' : 'warn'}>{c.text}</span></span>;
      })}
      {unplaced.map((u) => <AssignRow {...u} />)}
      <span class="df-faint">Episode numbers are read from file names; a file that can't be placed shows here with "Assign…".</span>
      <span class="row"><span class="sp"></span><button class="df-btn df-btn--quiet btn-xs" type="button" onClick={async () => { await safe(() => call('episode_match', {})); await refresh(); loadSeason(); }}>Match again</button></span>
    </section>
  );
}

/** Add a group of files…: a name and a folder, then a match. */
function AddGroupDialog({ close }: { close: () => void }) {
  const [name, setName] = useState('Ukrainian subtitles');
  const [dir, setDir] = useState('');
  const add = async () => {
    close();
    await safe(() => call('episode_match', { groups: [{ name: name || 'extra', role: 'extra', dir }] }));
    await refresh();
    loadSeason();
  };
  return (
    <div class="scrim" role="dialog" aria-modal="true" aria-labelledby="ag-title" onKeyDown={(e) => e.key === 'Escape' && close()}>
      <section class="df-dialog dialog-460">
        <h2 class="df-dialog__title" id="ag-title">Add a group of files</h2>
        <p class="m0">A folder of one kind of file for every episode (a dub, subtitles, another release). Its files are matched to episodes by their numbers.</p>
        <label class="field"><span>Name</span><input class="input" value={name} onInput={(e) => setName((e.target as HTMLInputElement).value)} /></label>
        <label class="field"><span>Folder</span><span class="row g6"><input class="input input--mono grow" value={dir} placeholder="Choose the folder…" onInput={(e) => setDir((e.target as HTMLInputElement).value)} />
          <button class="df-btn btn-sm" type="button" onClick={async () => { const [p] = await pickPath('folder', `${name} folder`); if (p) setDir(p); }}>Browse…</button></span></label>
        <div class="row end">
          <button class="df-btn" type="button" autoFocus onClick={close}>Cancel</button>
          <button class="df-btn df-btn--primary" type="button" disabled={!dir} onClick={add}>Add and match</button>
        </div>
      </section>
    </div>
  );
}

export function SeasonScreen() {
  const s = useStore();
  const [dlg, setDlg] = useState<'approve' | 'apply' | 'group' | null>(null);
  if (!s.info?.season || !s.season) return <CreateSeason />;
  const st = s.season.status;
  const rows: EpisodeRow[] = st?.episodes ?? [];
  const pending = s.approvals.filter((a) => a.state === 'pending');
  const tmplEp = s.season.template?.from_episode;
  const name = st?.season ?? s.season.info.name;
  return (
    <main class="content season-v3">
      <div class="season-v3__head">
        <div class="col g2 grow">
          <h1 class="h-title-lg m0">{name} — {rows.length} {rows.length === 1 ? 'episode' : 'episodes'}</h1>
          <span class="df-muted">{tmplEp ? `${tmplEp} is the hand-made case` : 'Episode 1 is usually the hand-made case'}; its choices become the template the others start from. Each episode is still measured on its own.</span>
        </div>
        <button class="df-btn" type="button" onClick={() => setDlg('group')}>Add a group of files…</button>
        <button class="df-btn" type="button" disabled={!s.season.template} title={s.season.template ? '' : 'Make the template first'} onClick={() => setDlg('apply')}>Apply the template to open episodes…</button>
        <button class="df-btn df-btn--primary" type="button" disabled={!pending.length} onClick={() => setDlg('approve')}>Approve all pending ({pending.length})…</button>
      </div>
      <div class="season-v3__body">
        <div class="panel season-v3__table" role="table" aria-label="Episodes">
          <div class="srow srow--head df-caption" role="row"><span>Episode</span><span>Step</span><span>Exceptions</span><span>Open in Check</span><span>Re-encoded</span><span>Final sync</span><span>QC · MediaInfo</span><span></span></div>
          {rows.length === 0 && <div class="empty">No episodes matched yet: add the base videos and the dubs as groups, then Match again.</div>}
          {rows.map((r) => {
            const job = s.seasonJobs[r.id];
            const st = stepWords(r, job);
            const x = exceptionCell(r);
            const q = qcMiWords(r);
            const cur = !!s.project && r.project === s.project;
            return (
              <div class={cur ? 'srow srow--cur' : 'srow'} role="row">
                <b class="df-mono">{r.id}{r.id === tmplEp && <span class="df-caption"> · tmpl</span>}</b>
                <span class={`col g2 ${st.cls}`}><span>{st.text}</span>{job && <div class="df-bar" title={job.stage}><i style={{ width: `${Math.round(job.progress * 100)}%` }}></i></div>}</span>
                <span class={`ell ${x.cls}`} title={r.exception_list.map((e) => e.message).join('\n')}>{x.text}{x.more > 0 && <span class="df-caption"> +{x.more}</span>}</span>
                <span class="df-mono">{openWords(r)}</span>
                <span class={`df-mono ${r.reencoded_secs || r.reencoded_whole ? 'warn' : 'df-muted'}`}>{reencodedWords(r)}</span>
                <span class={`df-mono ${r.final_sync_ms == null ? 'df-muted' : ''}`}>{syncWords(r.final_sync_ms)}</span>
                <span class={q.cls}>{q.mediainfo ? <a class="acc" href="#" title="MediaInfo of the muxed file" onClick={(e) => { e.preventDefault(); set({ mediainfoView: { ep: r.id, title: r.id } }); }}>{q.text}</a> : q.text}</span>
                <button class="df-btn btn-xs" type="button" onClick={() => openEpisode(r.id)}>Open</button>
              </div>
            );
          })}
        </div>
        <aside class="season-v3__side">
          <TemplateCard />
          <Groups />
          <span class="df-faint">Switch episodes from the top bar ({s.season.info.name} · S01E01 ▾) without coming back here.</span>
          <span class="row"><button class="df-btn df-btn--quiet btn-xs" type="button" onClick={async () => { await run('app_season_close'); go('home'); }}>Close the season</button></span>
        </aside>
      </div>
      {dlg === 'approve' && <ApproveAllDialog list={pending} rows={rows} close={() => setDlg(null)} />}
      {dlg === 'apply' && <ApplyDialog rows={rows} tmplEp={tmplEp} close={() => setDlg(null)} />}
      {dlg === 'group' && <AddGroupDialog close={() => setDlg(null)} />}
    </main>
  );
}

/** The season switcher in the top bar: the season, the open episode and
 * the dashboard. */
export function SeasonSwitch() {
  const s = useStore();
  if (!s.season) return null;
  const eps = s.season.info.episodes;
  const cur = eps.find((e) => s.project && e.project === s.project)?.id ?? (s.project ? eps.find((e) => s.project!.endsWith(`${e.id}.dubfit`))?.id : undefined);
  return (
    <span class="row g4 season-switch">
      <button class={s.route === 'season' ? 'ind on' : 'ind'} type="button" onClick={() => go('season')} title="The season dashboard">{s.season.info.name}</button>
      {cur && <span class="df-muted">·</span>}
      {eps.length > 0 && (
        <select class="input input--sm" aria-label="Switch episode" value={cur ?? ''} onChange={(e) => { const v = (e.target as HTMLSelectElement).value; if (v) openEpisode(v); }}>
          {!cur && <option value="">Episode…</option>}
          {eps.map((e) => <option value={e.id}>{e.id}</option>)}
        </select>
      )}
    </span>
  );
}
