// Check → Subtitles: the chosen subtitle tracks side by side
// around the playhead, each cell with its offset to the first column; a
// click seeks and selects the cue, a double-click (or F2) edits its text
// and start in place, cells of one column shift together. Several
// subtitles never stack on the video: comparing them is this table.

import { useState } from 'preact/hooks';
import { run, toast } from '../actions';
import { TimeInput } from '../components/timeinput';
import { moveCellReq, offsetWords, shiftCellsReq, subRows, tableLaneIds, type SubCell, type SubCol } from '../check/subtable';
import { laneCtx } from '../editor/grid';
import { seek, select, setEd, useEd } from '../editor/state';
import { openCueText, closeCueText, deleteCues, trackOf } from '../editor/subs';
import { isDeleteKey } from '../editor/cuedelete';
import { wasWords } from '../editor/cuetext';
import { CueTextEditor, EditedMark } from './cuetext';
import { tc } from '../editor/timemap';

export function SubsTable() {
  const s = useEd();
  const lanes = (s.tl?.lanes ?? []).filter((l) => l.kind === 'subtitles');
  const ids = tableLaneIds(lanes, s.subsCols);
  const cols: SubCol[] = ids.map((id) => lanes.find((l) => l.id === id)!).map((l) => ({ lane: l.id, name: l.name, cues: l.cues ?? [] }));
  const rows = subRows(cols, s.player.pos);
  const [sel, setSel] = useState<SubCell[]>([]);
  const [delta, setDelta] = useState(0);
  const [pick, setPick] = useState(false);
  const ctx = laneCtx(undefined, s.tl?.video?.fps ?? null);
  if (!lanes.length) return <div class="text-panel"><p class="df-caption m0">No subtitle tracks in this project.</p></div>;

  const toggle = (id: string) => {
    const next = ids.includes(id) ? ids.filter((x) => x !== id) : [...ids, id];
    setEd({ subsCols: next.length ? next : [id] });
  };
  const click = (c: SubCell, e: MouseEvent) => {
    const add = e.ctrlKey || e.metaKey || e.shiftKey;
    setSel(add ? (sel.some((x) => x.lane === c.lane && x.n === c.n) ? sel.filter((x) => !(x.lane === c.lane && x.n === c.n)) : [...sel, c]) : [c]);
    if (!add) {
      void seek(c.s);
      select({ a: c.s, b: c.e, lane: c.lane });
    }
  };
  const kept = (lane: string) => !!lanes.find((l) => l.id === lane)?.subs?.kept;
  const send = async (lane: string, req: Record<string, unknown>, done: string) => {
    if (kept(lane)) return toast('Kept as is from the base: give it the Sync role to edit its timing', true);
    await run('subtitle_edit', { track: trackOf(lane), ...req }, done);
  };
  const shift = () => {
    const r = shiftCellsReq(sel, delta);
    if (r.why) return toast(r.why, true);
    void send(sel[0].lane, r.req!, `Moved ${sel.length} ${sel.length === 1 ? 'cue' : 'cues'} ${offsetWords(delta)}`);
  };
  // Delete: the selected cells of one column, else this cell.
  const del = (c: SubCell) => {
    const same = sel.filter((x) => x.lane === c.lane);
    const ns = same.some((x) => x.n === c.n) ? same.map((x) => x.n) : [c.n];
    setSel([]);
    void deleteCues(c.lane, ns);
  };
  return (
    <div class="text-panel">
      <div class="row g8 text-panel__bar">
        <button class="df-btn btn-xs" type="button" aria-expanded={pick} onClick={() => setPick(!pick)}>Tracks · {ids.length} ▾</button>
        {pick && <span class="row g6 wrap">{lanes.map((l) => <label class="row g4 df-caption"><input type="checkbox" checked={ids.includes(l.id)} onChange={() => toggle(l.id)} />{l.name}</label>)}</span>}
        <span class="sp"></span>
        <span class="df-caption">{sel.length ? `${sel.length} selected` : 'Click a cue to go there · Ctrl+click more in one column · double-click or F2 to edit its text and start'}</span>
        <TimeInput label="Shift by" name="Shift the selected cues by" value={-delta} ctx={ctx} offset kind="offset" disabled={!sel.length} onSet={(d) => { setDelta(-d); }} />
        <button class="df-btn btn-xs" type="button" disabled={!sel.length || !delta} onClick={shift}>Shift</button>
        <button class="df-btn btn-xs" type="button" disabled={!sel.length || new Set(sel.map((x) => x.lane)).size > 1} title="Leave the selected cues out of the release (Delete key; one history node, kept after a re-sync)" onClick={() => sel.length && del(sel[0])}>Delete</button>
      </div>
      <div class="text-panel__list">
        <table class="subs-table">
          <thead><tr><th class="df-mono">time</th>{cols.map((c, i) => <th title={c.name}>{c.name}{i === 0 ? ' · offsets to this' : ''}</th>)}</tr></thead>
          <tbody>
            {rows.map((r) => (
              <tr class={r.now ? 'is-now' : ''}>
                <td class="df-mono df-muted">{tc(r.t)}</td>
                {r.cells.map((c) => (
                  <td class={c && sel.some((x) => x.lane === c.lane && x.n === c.n) ? 'is-sel' : ''}>
                    {c && (s.subs.editing?.where === 'table' && s.subs.editing.lane === c.lane && s.subs.editing.n === c.n ? (
                      c.t ? (
                        <CueTextEditor lane={c.lane} cue={c}>
                          {!kept(c.lane) && <TimeInput label={`#${c.n} starts`} name={`Cue ${c.n} start`} value={c.s} ctx={ctx}
                            onSet={(t) => { closeCueText(); return send(c.lane, moveCellReq(c, t), `Cue ${c.n} now starts at ${tc(t)}`); }} />}
                        </CueTextEditor>
                      ) : (
                        <TimeInput label={`#${c.n} starts`} name={`Cue ${c.n} start`} value={c.s} ctx={ctx}
                          onSet={(t) => { closeCueText(); return send(c.lane, moveCellReq(c, t), `Cue ${c.n} now starts at ${tc(t)}`); }} />
                      )
                    ) : (
                      <div class="subs-cell" tabIndex={0} onClick={(e) => click(c, e as unknown as MouseEvent)} onDblClick={() => openCueText(c.lane, c.n, 'table')}
                        onKeyDown={(e) => { if (e.key === 'F2') { e.preventDefault(); e.stopPropagation(); openCueText(c.lane, c.n, 'table'); } else if (isDeleteKey(e) && c.t) { e.preventDefault(); e.stopPropagation(); del(c); } }}
                        title={`#${c.n} ${tc(c.s)}–${tc(c.e)}${c.flags?.length ? ` · ${c.flags.join(', ')}` : ''}${c.o != null ? `\n✎ ${wasWords(c)}` : ''}\nDouble-click or F2: edit its text and start · Delete: leave it out`}>
                        <span class="subs-cell__t" lang="uk"><EditedMark cue={c} />{c.t || <span class="df-muted">(image subtitle)</span>}</span>
                        <span class={c.offset != null && Math.abs(c.offset) >= 0.1 ? 'df-mono warn' : 'df-mono df-muted'}>{offsetWords(c.offset)}</span>
                      </div>
                    ))}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
