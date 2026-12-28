// Step 2 — Track roles: the grouped table
// (Video / Audio / Subtitles / Not in the release) with Role, Synced to,
// the live title and the flags; the inspector of the selected row with
// every field; reorder by drag or Alt+↑/↓, Arrange per utp, Confirm all
// guesses, warnings with their fixes (the chapters are chosen on Mux);
// "Sync N dubs…" confirms the guesses and starts step 3.

import { askConfirm } from '../ask';
import { useEffect, useRef, useState } from 'preact/hooks';
import { chooseBase, go, run, runAction } from '../actions';
import {
  bestMark, followers, inspectorFields, syncButton, syncedToArgs, syncedToOptions, syncedToValue, syncedToWord,
} from '../intake';
import type { Role, Row, TrackRoles } from '../model';
import {
  LANGS, ROLE_HELP, ROLE_LABEL, SUB_KINDS, VO_TYPES, dropOnRow, langName, roleClass, stepInSection, suggestionSummary, titleGaps, titlePreview, typeSections, withEdit,
  type Section,
} from '../roles';
import { startSync } from '../syncrun';
import { get, set, useStore } from '../store';

const props = (track: string, p: Record<string, unknown>) => run('layout_props', { track, props: p });
const setRole = (track: string, role: Role, reference?: string) => run('track_role_set', { track, role, reference });
export const confirmAll = () => run('suggestions_confirm', {}, 'Guesses confirmed');
const confirmTrack = (track: string) => run('suggestions_confirm', { tracks: [track] });

const ORDER_RULES = 'Order and flags per utp (DUB → MVO → DVO → SVO, Forced → Full → SDH …)';

function poolRows(r: TrackRoles | null): Row[] {
  return r ? r.groups.flatMap((g) => g.rows) : [];
}

/** Every row in the order the table shows them. */
function allRows(r: TrackRoles | null): Row[] {
  return typeSections(poolRows(r)).flatMap((x) => x.rows);
}

/** File name of every track, and whether it is the base's. */
function fileOf(r: TrackRoles): Map<string, { file: string; base: boolean }> {
  const m = new Map<string, { file: string; base: boolean }>();
  for (const g of r.groups) for (const x of g.rows) m.set(x.track, { file: g.file_name, base: g.base });
  return m;
}

export async function moveSelected(delta: number) {
  const s = get();
  if (!s.roles || !s.selected) return;
  const order = stepInSection(poolRows(s.roles), s.selected, delta);
  if (order) await run('layout_order', { tracks: order }, 'Reordered');
}

/** Drops the dragged track on another row of its section. */
async function dropOn(track: string, target: string) {
  const r = get().roles;
  const order = r ? dropOnRow(poolRows(r), track, target) : null;
  if (order) await run('layout_order', { tracks: order }, 'Reordered');
}

/** Confirms the open guesses (after their summary) and starts Sync. */
export async function syncFromRoles() {
  const r = get().roles;
  if (!r) return;
  if (!r.confirmed && r.counts.with_suggestions > 0) {
    const ok = await askConfirm({ title: 'Confirm the guesses and start Sync?', body: `${suggestionSummary(r.counts)}. They are confirmed as they are; Ctrl+Z undoes the confirmation.`, ok: 'Confirm and sync' });
    if (!ok) return;
    await run('suggestions_confirm', {});
  }
  go('sync');
  await startSync();
}

/** A value with its suggestion mark (dotted underline; hover: why). */
function Val({ row, field, children, need }: { row: Row; field: string; children: any; need?: boolean }) {
  const why = row.suggested[field];
  if (need && row.needs[field]) {
    return <span class="row g4" title={row.needs[field]}><span class="df-badge">?</span><span class="df-muted">Choose</span></span>;
  }
  return why ? <span class="df-suggested" title={why}>{children}</span> : <>{children}</>;
}

/** A native select laid over a styled value, so the mark stays visible. */
function Pick({ value, options, onPick, label, children, cls, disabled }: {
  value: string; options: ([string, string] | { value: string; label: string; disabled?: boolean })[]; onPick: (v: string) => void; label: string; children: any; cls?: string; disabled?: boolean;
}) {
  const opts = options.map((o) => (Array.isArray(o) ? { value: o[0], label: o[1], disabled: false } : o));
  return (
    <span class={`pick ${cls ?? ''}`} onClick={(e) => e.stopPropagation()}>
      {children}
      <select aria-label={label} value={value} disabled={disabled} onChange={(e) => onPick((e.target as HTMLSelectElement).value)}>
        {!opts.some((o) => o.value === value) && <option value={value}>—</option>}
        {opts.map((o) => <option value={o.value} disabled={o.disabled}>{o.label}</option>)}
      </select>
    </span>
  );
}

function RoleCell({ row }: { row: Row }) {
  const opts = row.role_options.map((r) => [r, ROLE_LABEL[r]] as [string, string]);
  return (
    <Pick value={row.role} options={opts} label={`Role of ${row.name}`} onPick={(v) => setRole(row.track, v as Role)} cls={roleClass(row.role)} disabled={opts.length < 2}>
      <Val row={row} field="role">{ROLE_LABEL[row.role]}</Val>
    </Pick>
  );
}

const typeOptions = (row: Row): string[] | null =>
  row.kind === 'subtitles' ? SUB_KINDS : row.kind === 'audio' && row.lang === 'ukr' && !row.commentary ? VO_TYPES : null;
const typeField = (row: Row) => (row.kind === 'subtitles' ? 'sub_kind' : 'vo_type');
const typeValue = (row: Row) => (row.kind === 'subtitles' ? row.sub_kind ?? (row.forced ? 'Forced' : '') : row.vo_type) ?? '';

/** Synced to: a fit's base track with the measured best match;
 * a subtitle track's method (never speech for a Forced one). */
function SyncedTo({ row, wide }: { row: Row; wide?: boolean }) {
  if (row.role === 'fit') {
    const b = bestMark(row);
    const measuring = !b && (get().roles?.reference_check_pending ?? []).includes(row.track);
    return (
      <span class="col g0 minw0">
        <Pick value={row.reference?.track ?? ''} options={row.reference_options.map((o) => [o.track, o.name.replace(/ \(base\)$/, '')])} label={`Synced to: the base track ${row.name} is matched against`}
          onPick={(v) => setRole(row.track, 'fit', v)} cls={wide ? 'input sel' : ''}>
          <Val row={row} field="reference">{row.reference?.name.replace(/ \(base\)$/, '').replace(/ audio$/, '') ?? 'Choose'}</Val>
        </Pick>
        {b && <span class={`syncmark ${b.use ? 'df-muted' : b.text === 'best match' ? 'ok' : 'df-muted'}`} title={(row.best_base?.scores ?? []).map((x) => `${x.name}: ${x.psr.toFixed(0)}`).join('\n')}>
          {b.text}{b.use && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); e.stopPropagation(); setRole(row.track, 'fit', b.use!); }}>use it</a></>}</span>}
        {measuring && <span class="syncmark df-muted" role="status">measuring the best match…</span>}
      </span>
    );
  }
  if (row.kind === 'subtitles' && row.role === 'sync') {
    const v = row.sub_sync;
    const why = v?.auto ? `The app's choice: ${syncedToWord(row)}. Order: follow the dub of the same file, else the base's subtitles, else speech (never for Forced signs), else keep.` : undefined;
    return (
      <span class="col g0 minw0">
        <Pick value={syncedToValue(row)} options={syncedToOptions(row)} label={`Synced to: how ${row.name} is synced`} cls={wide ? 'input sel' : ''}
          onPick={(x) => run('subsync_set', syncedToArgs(row.track, x))}>
          {why ? <span class="df-suggested ell" title={why}>{syncedToWord(row)}</span> : <span class="ell">{syncedToWord(row)}</span>}
        </Pick>
        {v?.forced && <span class="syncmark df-faint" title="Signs don't follow speech">signs: never speech</span>}
      </span>
    );
  }
  if (row.role === 'reference_keep' || row.role === 'reference') {
    return <span class="df-caption">{row.referenced_by === 1 ? '1 dub matched to it' : `${row.referenced_by} dubs matched to it`}</span>;
  }
  return <span class="df-muted">—</span>;
}

function TitleCell({ row }: { row: Row }) {
  if (!row.in_output) return <span class="df-title-preview">not in the release</span>;
  if (row.kind === 'video') return <span class="df-title-preview">—</span>;
  const t = titlePreview(row) ?? row.title_preview ?? '';
  const gaps = titleGaps(row);
  return (
    <div class="col g2 minw0">
      <span class="df-title-preview uk ell" lang="uk" title={t}>{t}{gaps.map((g) => <> | <span class="warn">{g}</span></>)}</span>
      {row.hints.map((h) => (
        <span class="df-rulehint">! {h.text} — {h.actions.map((a, i) => <>{i > 0 && ' or '}<a class="acc" href="#" onClick={(e) => { e.preventDefault(); e.stopPropagation(); runAction(a); }}>{a.label}</a></>)}</span>
      ))}
    </div>
  );
}

function Flags({ row }: { row: Row }) {
  if (!row.in_output) return <span class="df-muted">—</span>;
  // Both flags always show: a set one is a solid chip, an unset one a
  // faint dashed chip; a click toggles it.
  const chip = (on: boolean, label: string, key: 'default' | 'forced') => (
    <button class={on ? 'df-chip df-chip--flag chipbtn' : 'df-chip chipbtn chip-off'} type="button" aria-pressed={on}
      title={`${label} — click to ${on ? 'clear' : 'set'}`} onClick={(e) => { e.stopPropagation(); props(row.track, { [key]: !on }); }}>{label}</button>
  );
  return <span class="row g4">{chip(row.default, 'Default', 'default')}{chip(row.forced, 'Forced', 'forced')}</span>;
}

interface Drag { track: string; over: string | null; below: boolean }

function TableRow({ row, sel, file, drag, setDrag }: {
  row: Row; sel: boolean; file?: { file: string; base: boolean }; drag: Drag | null; setDrag: (d: Drag | null) => void;
}) {
  const ref = useRef<HTMLTableRowElement>(null);
  useEffect(() => {
    if (sel) ref.current?.scrollIntoView({ block: 'nearest' });
  }, [sel]);
  const movable = row.in_output && !!row.position;
  const cls = [
    row.in_output ? '' : 'df-row--drop', sel ? 'row-sel' : '',
    drag?.track === row.track ? 'row-dragging' : '', drag && drag.over === row.track && drag.track !== row.track ? (drag.below ? 'row-dropto row-dropto--below' : 'row-dropto') : '',
  ].join(' ');
  // Pointer drag on the handle: HTML5 drag and drop never reaches the page
  // in the desktop app (its file drop takes the drag), so rows move by
  // pointer events.
  const down = (e: PointerEvent) => {
    if (!movable || e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const h = e.currentTarget as HTMLElement;
    h.setPointerCapture(e.pointerId);
    let cur: Drag = { track: row.track, over: null, below: false };
    setDrag(cur);
    const move = (m: PointerEvent) => {
      const tr = document.elementFromPoint(m.clientX, m.clientY)?.closest<HTMLElement>('tr[data-track]');
      const ok = tr && tr.dataset.kind === row.kind && tr.dataset.pos;
      const over = ok ? tr.dataset.track ?? null : null;
      const below = ok ? Number(tr.dataset.pos) > (row.position ?? 0) : false;
      if (over !== cur.over) { cur = { ...cur, over, below }; setDrag(cur); }
    };
    const up = () => {
      h.removeEventListener('pointermove', move);
      h.removeEventListener('pointerup', up);
      h.removeEventListener('pointercancel', up);
      setDrag(null);
      if (cur.over && cur.over !== row.track) void dropOn(row.track, cur.over);
    };
    h.addEventListener('pointermove', move);
    h.addEventListener('pointerup', up);
    h.addEventListener('pointercancel', up);
  };
  const orig = [row.pool_title ? `“${row.pool_title}”` : '', file ? `${file.base ? 'base · ' : ''}${file.file}` : ''].filter(Boolean).join(' · ');
  return (
    <tr ref={ref} class={cls} aria-selected={sel} onClick={() => set({ selected: row.track })}
      data-track={row.track} data-kind={row.kind} data-pos={movable ? row.position ?? undefined : undefined}>
      <td class="c-handle">{movable ? <span class="df-muted handle" title="Drag to reorder inside its section (Alt+↑ / Alt+↓)" onPointerDown={down}>⠿</span> : null}</td>
      <td><div class="col g0 minw0"><span class="h-heading ell" title={row.name}>{row.name}</span>
        <span class="df-caption ell" title={[orig, row.caption].filter(Boolean).join('\n')}>{orig || row.caption}</span></div></td>
      <td><RoleCell row={row} /></td>
      <td><SyncedTo row={row} /></td>
      <td class="titlecol"><TitleCell row={row} /></td>
      <td><Flags row={row} /></td>
    </tr>
  );
}

const SECTION_HEAD: Record<Section['key'], string> = { video: 'VIDEO', audio: 'AUDIO', subtitles: 'SUBTITLES', dropped: 'NOT IN THE RELEASE' };

function SectionRows({ sec, selected, files, drag, setDrag }: {
  sec: Section; selected: string | null; files: Map<string, { file: string; base: boolean }>; drag: Drag | null; setDrag: (d: Drag | null) => void;
}) {
  return (
    <>
      <tr class="df-group rgroup"><td colSpan={6}><span class="section-label">{SECTION_HEAD[sec.key]}{sec.key === 'video' ? '' : ` · ${sec.rows.length}`}</span></td></tr>
      {sec.rows.map((r) => <TableRow row={r} sel={selected === r.track} file={files.get(r.track)} drag={drag} setDrag={setDrag} />)}
    </>
  );
}

/** One labelled field of the inspector. */
function F({ label, children, off }: { label: string; children: any; off?: string }) {
  return (
    <div class="field">
      <span>{label}</span>
      {off ? <span class="df-faint small">— {off}</span> : children}
    </div>
  );
}

function Inspector({ row, rows }: { row: Row | null; rows: Row[] }) {
  const s = useStore();
  const [draft, setDraft] = useState<Record<string, string>>({});
  const focusRef = useRef<HTMLDivElement>(null);
  useEffect(() => setDraft({}), [row?.track]);
  useEffect(() => {
    if (s.focusField && focusRef.current) {
      const f = s.focusField === 'reference' ? 'synced' : s.focusField;
      focusRef.current.querySelector<HTMLElement>(`[data-field="${f}"] select, [data-field="${f}"]`)?.focus();
      set({ focusField: null });
    }
  }, [s.focusField, row?.track]);
  if (!s.inspectorOpen) {
    return (
      <aside class="inspector inspector--rail" aria-label="Inspector, collapsed">
        <button class="tbtn" type="button" aria-label="Show inspector" onClick={() => set({ inspectorOpen: true })}>◂</button>
        <span class="section-label vertical">Inspector{row ? ` · ${row.name}` : ''}</span>
      </aside>
    );
  }
  const r = s.roles!;
  const head = (
    <span class="row"><span class="section-label">Inspector · track</span><span class="sp"></span>
      {s.compact && <button class="tbtn" type="button" aria-label="Hide inspector" onClick={() => set({ inspectorOpen: false })}>▸</button>}</span>
  );
  const warnings = (
    <>
      <span class="section-label">Warnings</span>
      {r.warnings.length === 0 && r.order.follows_rules && <span class="ok">✓ None.</span>}
      {r.warnings.map((w) => (
        <div class="iwarn">
          <span class={`glyph ${w.severity === 'blocked' ? 'err' : w.severity === 'warning' ? 'warn' : 'acc'}`}>{w.severity === 'blocked' ? '■' : w.severity === 'warning' ? '!' : 'i'}</span>
          <span class="col g4 grow minw0">
            <span>{w.severity === 'blocked' && <b>Blocked: </b>}{w.text}
              {w.track && <> · <a class="acc" href="#" onClick={(e) => { e.preventDefault(); set({ selected: w.track! }); }}>{rows.find((x) => x.track === w.track)?.name ?? 'the track'}</a></>}</span>
            {w.actions.length > 0 && <span class="row wrap g4">{w.actions.map((a, i) => <button class={i === 0 ? 'df-btn btn-xs' : 'df-btn df-btn--quiet btn-xs'} type="button" onClick={() => runAction(a)}>{a.label}</button>)}</span>}
          </span>
        </div>
      ))}
      {/* The order warning comes from the core with its Arrange button (`track_roles` warnings). */}
      <span class="df-faint small">Chapters (from the base, another source or none) are chosen and edited on <a class="acc" href="#" onClick={(e) => { e.preventDefault(); go('mux'); }}>Mux → Chapters</a>.</span>
    </>
  );
  if (!row) {
    return (
      <aside class="inspector inspector--roles" aria-label="Inspector" ref={focusRef}>
        <div class="inspector__head">{head}<span class="df-caption">Select a track to see and change its fields.</span></div>
        <div class="inspector__body inspector__scroll">{warnings}</div>
      </aside>
    );
  }
  let live = row;
  for (const [k, v] of Object.entries(draft)) live = withEdit(live, k, v);
  const title = titlePreview(live);
  const gaps = titleGaps(live);
  const types = typeOptions(row);
  const fields = Object.fromEntries(inspectorFields(row).map((f) => [f.key, f]));
  const off = (k: string) => (fields[k].applies ? undefined : fields[k].why ?? 'not for this track');
  const commit = (field: string) => {
    if (draft[field] !== undefined && draft[field] !== ((row as any)[field] ?? '')) props(row.track, { [field]: draft[field] });
  };
  const reasons = Object.entries(row.suggested);
  const needs = Object.entries(row.needs);
  const fieldWord: Record<string, string> = { role: 'Role', reference: 'Synced to', lang: 'Language', vo_type: 'Type', sub_kind: 'Type', source_label: 'Source', studio: 'Studio' };
  const valueOf = (f: string) => f === 'role' ? ROLE_LABEL[row.role] : f === 'reference' ? row.reference?.name : f === 'lang' ? langName(row.lang) : (row as any)[f];
  const file = r.groups.find((g) => g.rows.some((x) => x.track === row.track));
  const compat = rows.find((x) => x.role === 'compatibility' && x.track.startsWith(`${row.track}#`));
  const follow = followers(rows, row.track);
  return (
    <aside class="inspector inspector--roles" aria-label="Inspector" ref={focusRef}>
      <div class="inspector__head">
        {head}
        <span class="h-title ell" title={row.name}>{row.name}</span>
        <span class="df-caption ell" title={file?.file_name}>{row.pool_title ? `“${row.pool_title}” in ` : ''}{file?.file_name}{row.caption ? ` · ${row.caption}` : ''}</span>
      </div>
      <div class="inspector__body inspector__scroll">
        <F label="Role" off={off('role')}>
          <span data-field="role"><Pick value={row.role} options={row.role_options.map((x) => [x, ROLE_LABEL[x]])} label="Role" onPick={(v) => setRole(row.track, v as Role)} cls="input sel">
            <span title={ROLE_HELP[row.role]}><Val row={row} field="role">{ROLE_LABEL[row.role]}</Val></span>
          </Pick></span>
        </F>
        <F label="Synced to" off={off('synced')}><span data-field="synced" class="minw0"><SyncedTo row={row} wide /></span></F>
        <F label="Language" off={off('lang')}>
          <span data-field="lang"><Pick value={row.lang} options={LANGS} label="Language" onPick={(v) => props(row.track, { lang: v })} cls="input sel">
            <Val row={row} field="lang" need>{langName(row.lang)}</Val>
          </Pick></span>
        </F>
        <F label="Type" off={off('type')}>
          {types && <span class="seg" role="radiogroup" aria-label="Type" data-field={typeField(row)}>
            {types.map((t) => (
              <button type="button" role="radio" aria-checked={typeValue(live) === t}
                class={typeValue(live) === t ? 'on' : ''} onClick={() => props(row.track, { [typeField(row)]: t })}>{t}</button>
            ))}
          </span>}
        </F>
        {(['studio', 'source_label'] as const).map((f) => (
          <F label={f === 'studio' ? 'Studio' : 'Source'} off={off(f)}>
            <input class="input" data-field={f} value={draft[f] ?? row[f] ?? ''} placeholder={f === 'studio' ? 'Студія «…»' : 'TV, Web, a disc…'}
              onInput={(e) => setDraft({ ...draft, [f]: (e.target as HTMLInputElement).value })}
              onBlur={() => commit(f)} onKeyDown={(e) => { if (e.key === 'Enter') commit(f); }} />
          </F>
        ))}
        <F label="Commentary" off={off('commentary')}>
          <label class="row g6"><input type="checkbox" checked={row.commentary} onChange={() => props(row.track, { commentary: !row.commentary })} /> {row.commentary ? 'yes — a commentary track' : 'no'}</label>
        </F>
        <F label="Title" off={off('title')}>
          <input class="input uk" lang="uk" data-field="title" value={draft.title ?? row.title ?? ''} placeholder="automatic"
            title={`Empty: the automatic title — ${title ?? ''}`}
            onInput={(e) => setDraft({ ...draft, title: (e.target as HTMLInputElement).value })}
            onBlur={() => commit('title')} onKeyDown={(e) => { if (e.key === 'Enter') commit('title'); }} />
        </F>
        <F label="Compatibility copy" off={off('compat')}>
          <span>{compat ? `yes — ${compat.name}` : 'none — the warnings say when one is needed'}</span>
        </F>
        <F label="Subtitles that follow it" off={off('followers')}>
          <span class="minw0">{follow.length ? follow.map((x) => <a class="acc blk ell" href="#" onClick={(e) => { e.preventDefault(); set({ selected: x.track }); }}>⛓ {x.name}</a>)
            : <span class="df-muted">0 — link one from a subtitle track's Synced to</span>}</span>
        </F>
        {row.in_output && row.kind !== 'video' && <>
          <span class="section-label">Title in the release (live)</span>
          <span class="df-filename title-live uk" lang="uk">{title}{gaps.map((g) => <> | <span class="warn">{g}</span></>)}</span>
        </>}
        {(reasons.length > 0 || needs.length > 0) && <>
          <span class="section-label">Why these were guessed</span>
          <div class="col g4">
            {reasons.map(([f, why]) => <span class="df-caption"><span class="df-suggested">{fieldWord[f] ?? f}</span>: {valueOf(f)} — {why}</span>)}
            {needs.map(([f, why]) => <span class="df-caption"><span class="df-badge">?</span> {fieldWord[f] ?? f} — {why}</span>)}
          </div>
          <div class="row"><button class="df-btn btn-sm" type="button" disabled={reasons.length === 0} onClick={() => confirmTrack(row.track)}>Confirm this track <span class="df-kbd">Enter</span></button></div>
        </>}
        <div class="divider"></div>
        {warnings}
      </div>
    </aside>
  );
}

/** Background jobs already started (tool + project + tracks), so a failed
 * or empty run isn't started again on every refresh. */
const started = new Set<string>();

/** Starts `tool` once for `tracks` (the reference check; missing
 * bitrates); results arrive with the next refresh. */
function useAutoJob(tool: string, tracks: string[] | undefined) {
  const s = useStore();
  const t = tracks ?? [];
  const key = `${tool}|${s.project ?? ''}|${t.join(',')}`;
  useEffect(() => {
    if (!t.length || started.has(key)) return;
    started.add(key);
    void run(tool, {});
  }, [key]);
}

export function TrackRolesScreen() {
  const s = useStore();
  const r = s.roles;
  const [drag, setDrag] = useState<Drag | null>(null);
  useAutoJob('reference_check', r?.reference_check_pending);
  useAutoJob('bitrates_measure', r?.bitrate_missing);
  const rows = allRows(r);
  const row = rows.find((x) => x.track === s.selected) ?? null;
  if (!r || r.groups.length === 0) {
    return (
      <main class="content">
        <div class="screenhead"><h1 class="h-title-lg">Track roles</h1></div>
        <div class="screenbody"><div class="panel empty-panel"><div class="empty">
          <span class="h-title ink">Add a base first.</span>
          <span>The base is the release whose video you'll keep — usually the Blu-ray, English or original-language release.</span>
          <div class="row"><button class="df-btn df-btn--primary" type="button" onClick={() => { go('intake'); chooseBase(); }}>Choose the base… <span class="df-kbd">Ctrl+1</span></button></div>
        </div></div></div>
      </main>
    );
  }
  const open = !r.confirmed && r.counts.with_suggestions > 0;
  return (
    <>
      <main class="content">
        <div class="screenhead">
          <div class="col g2 minw0">
            <h1 class="h-title-lg">Track roles — what goes into the release, in this order</h1>
            <span class="df-muted ell">Dotted = the app's guess (hover: why). Drag ⠿ or Alt+↑/↓ inside a section. Flags: solid = set, dashed = unset, click toggles.</span>
          </div>
          <span class="sp"></span>
          <button class="df-btn" type="button" title={ORDER_RULES} onClick={() => run('layout_auto_arrange', {}, 'Arranged per utp')}>Arrange per utp</button>
          <button class="df-btn" type="button" disabled={!open} title={open ? suggestionSummary(r.counts) : 'Every guess is confirmed'} onClick={confirmAll}>Confirm all guesses <span class="df-kbd">Ctrl+Enter</span></button>
          <button class="df-btn df-btn--primary" type="button" onClick={syncFromRoles}>{syncButton(rows, open)}</button>
        </div>
        <div class="screenbody roles-body">
          <div class="panel tblbox">
            <table class="df-table rtable2" aria-label="Track roles">
              <thead><tr>
                <th class="c-handle"><span class="sr-only">Order</span></th><th class="c-track">Track</th><th class="c-role">Role</th><th class="c-ref">Synced to</th>
                <th>Title in the release</th><th class="c-flags">Flags</th>
              </tr></thead>
              <tbody>{typeSections(poolRows(r)).map((x) => <SectionRows sec={x} selected={s.selected} files={fileOf(r)} drag={drag} setDrag={setDrag} />)}</tbody>
            </table>
          </div>
        </div>
      </main>
      <Inspector row={row} rows={rows} />
    </>
  );
}

export function selectedRow(): Row | null {
  const s = get();
  return allRows(s.roles).find((x) => x.track === s.selected) ?? null;
}

export function moveSelection(delta: number) {
  const s = get();
  const rows = allRows(s.roles);
  if (!rows.length) return;
  const i = rows.findIndex((x) => x.track === s.selected);
  const n = Math.max(0, Math.min(rows.length - 1, (i < 0 ? -1 : i) + delta));
  set({ selected: rows[n].track });
}

export function confirmSelected() {
  const r = selectedRow();
  if (r && Object.keys(r.suggested).length) confirmTrack(r.track);
}
