// Mux · Cover · Chapters · Tags · Attachments: the second tab of the Mux
// step, four sections in a 2×2 grid. Every change is one history node and shows in the
// rule check on Naming and tracks.

import { useEffect, useState } from 'preact/hooks';
import { call, pickPath } from '../bridge';
import { go as goRoute, run, toast } from '../actions';
import type { ChapterLine, CoverLine, OutputPreview, TagLine } from '../model';
import { fontRow, junkWords, otherChapterSources } from '../muxextras';
import { ed, load as loadEditor, seek as seekEditor, setEd } from '../editor/state';
import { findingChapter, sceneShort, snapAllWords } from '../chapterframes';
import { showOnTimeline } from './check';
import { TimeInput } from '../components/timeinput';
import { ctxOf } from '../timefield';

const playhead = () => ed().player.pos ?? 0;
/** The time field's context: video frames when the timeline knows the base video's rate. */
const timeCtx = () => ctxOf({ rate: 48000, fps: ed().tl?.video?.fps ?? null, frameSecs: ed().tl?.frame_secs || null });
const noNeg = (t: number) => (t < 0 ? 'A time here cannot be before 0' : null);

/** "Go to chapter": Check at the chapter, its mark selected (the frame strip opens). */
async function goToChapter(n: number, t: number) {
  await loadEditor();
  showOnTimeline(undefined, t, t);
  setEd({ chapter: n });
  await seekEditor(t);
  goRoute('check');
}

async function snapAll() {
  const r = await run<any>('mux_chapters_edit', { op: 'snap_all' });
  if (r) toast(snapAllWords(r.done));
}

// ------------------------------------------------------------ chapters

type Snap = 'auto' | 'keyframe' | 'none';

function ChapterRow({ c, snap }: { c: ChapterLine; snap: Snap }) {
  const setAt = (t: number) => {
    if (Math.abs(t - c.start) < 0.0005) return;
    run('mux_chapters_edit', { op: 'set', n: c.n, at: t, snap });
  };
  const w = sceneShort(c.scene);
  return (
    <div class="chrow">
      <span class="df-muted">{c.n}</span>
      <TimeInput name={`Chapter ${c.n} time`} value={c.start} ctx={timeCtx()} check={noNeg} onSet={setAt} />
      <input class="cell-input" value={c.name} placeholder="name" aria-label={`Chapter ${c.n} name`}
        onChange={(e) => run('mux_chapters_edit', { op: 'set', n: c.n, name: (e.target as HTMLInputElement).value })} />
      <input class="cell-input" value={c.name_uk ?? ''} placeholder="optional" aria-label={`Chapter ${c.n} Ukrainian name`}
        onChange={(e) => run('mux_chapters_edit', { op: 'set', n: c.n, name_uk: (e.target as HTMLInputElement).value })} />
      <span class="df-caption chrow__scene" title={[c.scene?.words, c.note].filter(Boolean).join(' · ')}>
        {w ? <a class={w.ok ? 'ok' : 'warn'} href="#" title="Its frames in Check" onClick={(e) => { e.preventDefault(); goToChapter(c.n, c.start); }}>{w.ok ? '✓' : '!'} {w.text}</a> : <span class="df-faint">{c.note ?? '—'}</span>}
      </span>
      <button class="df-btn df-btn--quiet btn-xs" type="button" title={`Remove chapter ${c.n}`} aria-label={`Remove chapter ${c.n}`} onClick={() => run('mux_chapters_edit', { op: 'remove', n: c.n }, `Chapter ${c.n} removed`)}>×</button>
    </div>
  );
}

function Chapters({ pv }: { pv: OutputPreview }) {
  const list = pv.chapter_list ?? [];
  const from = pv.chapters_from ?? 'base';
  const others = otherChapterSources(pv.chapter_sources);
  const [snap, setSnap] = useState<Snap>('auto');
  const [adding, setAdding] = useState<number | null>(null);
  const choose = (v: string) => {
    if (!v) return;
    run('layout_chapters', { from: v }).then(() => pv.chapters_edited && run('mux_chapters_edit', { op: 'reset' }));
  };
  const value = from === 'none' ? 'none' : from === 'base' ? 'base' : others.chosen ?? from;
  const imp = async () => {
    const [p] = await pickPath('chapters', 'Import chapters (OGM or Matroska XML)');
    if (p) run('mux_chapters_edit', { op: 'import', path: p }, 'Chapters imported');
  };
  const exp = async () => {
    const [p] = await pickPath('save_chapters', 'Export chapters', 'chapters.txt');
    if (!p) return;
    try {
      const r = await call<any>('mux_chapters_edit', { op: 'export', path: p, overwrite: true });
      toast(`Exported ${r.chapters} chapters (${r.format === 'xml' ? 'XML' : 'OGM'})`);
    } catch (e: any) { toast(String(e.message ?? e), true); }
  };
  const add = async (t: number) => {
    const r = await run<any>('mux_chapters_edit', { op: 'add', at: t, snap });
    if (r) toast(r.done ?? 'Chapter added');
    setAdding(null);
  };
  const off = list.some((c) => c.scene && !c.scene.on_start && c.scene.start != null);
  return (
    <section class="panel mx-sec" aria-label="Chapters">
      <div class="mx-sec__head"><b>Chapters</b><span class="df-muted">from</span>
        <select class="input input--xs" aria-label="Chapters from" value={value} onChange={(e) => choose((e.target as HTMLSelectElement).value)}>
          <option value="base">the base{pv.chapters_edited && from === 'base' ? ' (edited)' : ''}</option>
          {others.options.map((o) => <option value={o.from}>{o.label}{pv.chapters_edited && value === o.from ? ' (edited)' : ''}</option>)}
          {!others.options.length && <option value="" disabled>another source… (no other file has chapters)</option>}
          <option value="none">none</option>
        </select>
        <span class="sp"></span>
        <button class="df-btn btn-xs" type="button" onClick={imp}>Import…</button>
        <button class="df-btn btn-xs" type="button" disabled={!list.length} onClick={exp}>Export…</button>
        <button class="df-btn btn-xs" type="button" disabled={!pv.chapters_edited} title={pv.chapters_edited ? 'Drop your edits' : 'Not edited'} onClick={() => run('mux_chapters_edit', { op: 'reset' }, "Back to the source's chapters")}>Back to the {from === 'base' ? "base's" : "source's"}</button>
      </div>
      <div class="chrow chrow--head df-caption"><span>#</span><span>Time</span><span>Name</span><span>Ukrainian name</span><span>Scene</span><span></span></div>
      <div class="mx-sec__scroll">
        {list.map((c) => <ChapterRow key={`${c.n}-${c.start}`} c={c} snap={snap} />)}
        {!list.length && <div class="rline"><span class="df-faint">○</span><span class="grow df-muted">No chapters{from === 'none' ? ' (none chosen)' : ` ${pv.chapters_from_words ?? ''}`}. Add one or import a file.</span></div>}
      </div>
      <div class="mx-sec__foot">
        {adding == null
          ? <button class="df-btn btn-xs" type="button" title="Ctrl+M in Check adds one at the playhead" onClick={() => setAdding(playhead())}>+ Add at…</button>
          : <span class="row g4"><TimeInput name="New chapter at" value={adding} ctx={timeCtx()} check={noNeg} onSet={(t) => setAdding(t)} />
            <button class="df-btn df-btn--primary btn-xs" type="button" onClick={() => add(adding)}>Add</button>
            <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => setAdding(null)}>Cancel</button></span>}
        <button class="df-btn btn-xs" type="button" disabled={!off} title={off ? 'Each chapter with a scene start within 2 s moves there; one undo step' : 'Every chapter is on a scene start'} onClick={snapAll}>Snap all to scene starts</button>
        <span class="df-muted">Snap new times</span>
        <select class="input input--xs" aria-label="Snap new times" value={snap} onChange={(e) => setSnap((e.target as HTMLSelectElement).value as Snap)}>
          <option value="auto">scene start, else I-frame</option><option value="keyframe">I-frame</option><option value="none">exact</option>
        </select>
        <span class="df-muted">Scene threshold</span>
        <input class="cell-input input--mono w56" type="number" min="0.05" max="0.95" step="0.05" value={(pv.scene_threshold ?? 0.3).toFixed(2)} aria-label="Scene threshold (0.05–0.95)"
          title="How different a frame must be from the one before to start a scene (0.30 default; lower it when a fade gives no clear cut). Re-checks without decoding again."
          onChange={(e) => { const x = Number((e.target as HTMLInputElement).value); if (x >= 0.05 && x <= 0.95) run('mux_chapters_edit', { op: 'threshold', threshold: x }); else toast('The scene threshold is 0.05–0.95', true); }} />
      </div>
      <div class="df-caption mx-sec__note">Frame-by-frame placement: a chapter on the ruler in Check opens the frame strip under the video. Ukrainian names are typed by you, never machine-written.</div>
    </section>
  );
}

// ------------------------------------------------------------ cover

type CoverPick = 'keep' | 'file' | 'frame' | 'none' | 'default' | `base:${number}`;

function CoverSlot({ pv, slot }: { pv: OutputPreview; slot: 'portrait' | 'landscape' }) {
  const c: CoverLine | undefined = (pv.cover ?? []).find((x) => x.slot === slot);
  const [img, setImg] = useState<string | null>(null);
  const [frameAt, setFrameAt] = useState<number | null>(null);
  const key = c ? `${c.from_words}-${c.bytes}` : '';
  useEffect(() => {
    setImg(null);
    if (c) call<any>('mux_cover_image', { slot }).then((r) => setImg(r.data_url)).catch(() => setImg(null));
  }, [key]);
  const name = slot === 'portrait' ? 'cover.jpg' : 'cover_land.jpg';
  const setCover = (args: Record<string, unknown>, done: string) => run('mux_cover_set', { slot, ...args }, done);
  const imgs = pv.base_images ?? [];
  const pick = async (v: CoverPick) => {
    if (v === 'keep') return;
    if (v === 'file') {
      const [p] = await pickPath('image', `Choose the ${slot === 'portrait' ? 'cover' : 'landscape cover'} (JPEG or PNG)`);
      if (p) setCover({ from: 'file', path: p }, 'Cover set');
    } else if (v === 'frame') setFrameAt(playhead());
    else if (v === 'none') setCover({ from: 'none' }, 'Cover removed');
    else if (v === 'default') setCover({ from: 'default' }, "Back to the base's cover");
    else setCover({ from: 'base', attachment: Number(v.slice(5)) }, 'Cover set from the base');
  };
  const fromWords = c ? (c.auto ? 'from the base — kept by default' : c.from_words) : 'none';
  return (
    <div class="cover-slot">
      <div class={`cover-box cover-box--${slot}`}>{img ? <img src={img} alt={`${name} preview`} /> : <span class="df-caption">{c ? '…' : 'no cover'}</span>}</div>
      <div class="col g4 grow">
        <b>{slot === 'portrait' ? 'Portrait' : 'Landscape'} · {name}</b>
        <span class="df-muted">{fromWords}{c ? ` · ${c.width} × ${c.height} · ${Math.max(1, Math.round(c.bytes / 1024))} KB` : ''}</span>
        <select class="input input--xs" aria-label={`${slot === 'portrait' ? 'Portrait' : 'Landscape'} cover from`} value="keep" onChange={(e) => { const v = (e.target as HTMLSelectElement).value as CoverPick; (e.target as HTMLSelectElement).value = 'keep'; pick(v); }}>
          <option value="keep">{c ? `${c.from === 'frame' ? 'a video frame' : c.from === 'file' ? 'an image file' : 'a base attachment'} (now)` : 'none (now)'}</option>
          <option value="file">an image file…</option>
          {imgs.map((i) => <option value={`base:${i.id}`}>a base attachment: {i.name}</option>)}
          {!imgs.length && <option value="" disabled>a base attachment… (the base has none)</option>}
          <option value="frame">a video frame at…</option>
          {c && <option value="none">none</option>}
          {imgs.length > 0 && !c?.auto && <option value="default">back to the base's</option>}
        </select>
        {frameAt != null && (
          <span class="row g4 wrap"><TimeInput name="Frame" value={frameAt} ctx={timeCtx()} check={noNeg} onSet={(t) => setFrameAt(t)} />
            <button class="df-btn df-btn--primary btn-xs" type="button" onClick={() => { setCover({ from: 'frame', at: frameAt }, 'Frame grabbed'); setFrameAt(null); }}>Grab</button>
            <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => setFrameAt(null)}>Cancel</button></span>
        )}
      </div>
    </div>
  );
}

function Cover({ pv }: { pv: OutputPreview }) {
  return (
    <section class="panel mx-sec" aria-label="Cover">
      <div class="mx-sec__head"><b>Cover</b><span class="df-muted">Matroska attachments cover.jpg / cover_land.jpg</span></div>
      <div class="mx-covers"><CoverSlot pv={pv} slot="portrait" /><CoverSlot pv={pv} slot="landscape" /></div>
      <div class="df-caption mx-sec__note">JPEG or PNG, checked by header. A cover the base has is kept unless you change it.</div>
    </section>
  );
}

// ------------------------------------------------------------ tags

function TagRow({ t }: { t: TagLine }) {
  const [edit, setEdit] = useState<string | null>(null);
  const base = t.base_value != null;
  const act = (op: string, value?: string) => run('mux_tags_edit', { op, target: t.target, name: t.name, value });
  const opt = (label: string, on: boolean, f: () => void) => <button type="button" class={`df-option${on ? ' df-option--on' : ''}`} onClick={f}>{label}</button>;
  return (
    <div class={`tagrow${t.state === 'stripped' ? ' tagrow--off' : ''}`}>
      <span class="df-muted ell" title={t.target_words}>{t.target === 'global' ? `global${t.level ? ` · ${t.level}` : ''}` : t.target_words}</span>
      <span class="df-mono ell" title={t.name}>{t.name}</span>
      <span class="ell">{edit != null
        ? <input class="cell-input" value={edit} aria-label={`${t.name} value`} onInput={(e) => setEdit((e.target as HTMLInputElement).value)}
          onKeyDown={(e) => { if (e.key === 'Enter' && edit.trim()) { act(base ? 'edit' : 'add', edit); setEdit(null); } if (e.key === 'Escape') setEdit(null); }} />
        : <span class="df-mono df-muted" title={t.value}>{t.state === 'edited' ? 'yours: ' : t.state === 'added' ? 'added: ' : ''}{t.value}{t.junk ? <span class="warn"> · ! {t.junk}</span> : null}</span>}</span>
      <span class="row g0">{base
        ? <>{opt('Leave out', t.state === 'stripped', () => act('strip'))}{opt('Keep', t.state === 'kept', () => act('keep'))}{opt('Edit', t.state === 'edited' || edit != null, () => setEdit(t.value))}</>
        : <>{opt('Edit', edit != null, () => setEdit(t.value))}{opt('Remove', false, () => act('remove'))}</>}</span>
    </div>
  );
}

function Tags({ pv }: { pv: OutputPreview }) {
  const [junkOpen, setJunkOpen] = useState(false);
  const [adding, setAdding] = useState<{ target: string; name: string; value: string } | null>(null);
  // The database IDs are on Naming; every other tag is here.
  const tags = (pv.tags ?? []).filter((t) => t.state !== 'app');
  const junk = junkWords(pv.junk ?? []);
  const targets = [{ target: 'global', words: 'Global' }, ...pv.tracks.filter((t) => t.track).map((t) => ({ target: t.track!, words: t.name ?? `Track ${t.n}` }))];
  return (
    <section class="panel mx-sec" aria-label="Tags">
      <div class="mx-sec__head"><b>Tags</b><span class="df-muted ell">the base's global and per-track tags · nothing reaches the output unless kept</span><span class="sp"></span>
        <button class="df-btn btn-xs" type="button" aria-expanded={junkOpen} onClick={() => setJunkOpen(!junkOpen)}>Strip junk… (preview)</button>
        <button class="df-btn btn-xs" type="button" onClick={() => setAdding({ target: 'global', name: '', value: '' })}>+ Add tag</button></div>
      {junkOpen && (
        <div class="rline mx-junk"><span class="warn">!</span><div class="col grow g2">
          <b>{junk.title}</b>
          {junk.lines.map((l) => <span class="df-caption">{l}</span>)}
          {!junk.lines.length && <span class="df-caption">No tag with a link or promo words, no attachment that is not a font or a cover.</span>}
        </div>
          {junk.count > 0 && <button class="df-btn df-btn--primary btn-xs" type="button" onClick={() => { run('mux_tags_edit', { op: 'strip_junk' }, `${junk.title} — Undo brings them back`); setJunkOpen(false); }}>Strip</button>}
          <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => setJunkOpen(false)}>Close</button></div>
      )}
      {adding && (
        <div class="row wrap g4 mx-add">
          <select class="input input--xs" value={adding.target} aria-label="Tag target" onChange={(e) => setAdding({ ...adding, target: (e.target as HTMLSelectElement).value })}>
            {targets.map((t) => <option value={t.target}>{t.words}</option>)}
          </select>
          <input class="cell-input input--mono w130" placeholder="NAME" aria-label="Tag name" value={adding.name} onInput={(e) => setAdding({ ...adding, name: (e.target as HTMLInputElement).value.toUpperCase() })} />
          <input class="cell-input grow" placeholder="value" aria-label="Tag value" value={adding.value} onInput={(e) => setAdding({ ...adding, value: (e.target as HTMLInputElement).value })} />
          <button class="df-btn df-btn--primary btn-xs" type="button" disabled={!adding.name.trim() || !adding.value.trim()} onClick={() => { run('mux_tags_edit', { op: 'add', ...adding }, 'Tag added'); setAdding(null); }}>Add</button>
          <button class="df-btn df-btn--quiet btn-xs" type="button" onClick={() => setAdding(null)}>Cancel</button></div>
      )}
      <div class="mx-sec__scroll">
        {tags.map((t) => <TagRow t={t} />)}
        {!tags.length && <div class="rline"><span class="df-faint">○</span><span class="grow df-muted">{pv.partial ?? 'The base has no tags.'}</span></div>}
        <div class="df-caption mx-sec__note">Statistics tags (BPS, DURATION…) are written after every mux · the database IDs are on Naming</div>
      </div>
    </section>
  );
}

// ------------------------------------------------------------ attachments

function Attachments({ pv }: { pv: OutputPreview }) {
  const fonts = pv.fonts_report ?? [];
  const others = (pv.attachments_list ?? []).filter((a) => a.kind === 'other' && a.id != null);
  const attach = async () => {
    const [p] = await pickPath('font', 'Attach a font (TTF, OTF, TTC)');
    if (p) run('mux_fonts', { op: 'add', path: p }, 'Font attached');
  };
  return (
    <section class="panel mx-sec" aria-label="Attachments">
      <div class="mx-sec__head"><b>Attachments</b><span class="df-muted">fonts the ASS subtitles use, and anything else</span><span class="sp"></span>
        <button class="df-btn btn-xs" type="button" onClick={attach}>Attach a font…</button></div>
      <div class="mx-sec__scroll">
        {fonts.map((f) => {
          const r = fontRow(f);
          return (
            <div class="atrow"><span class={r.cls}>{r.glyph}</span><span class="ell" title={r.name}>{r.name}</span>
              <span class="df-muted ell">{r.where}</span><span class="df-muted ell" title={r.used}>{r.used}</span>
              {f.status === 'missing' ? <button class="df-btn btn-xs" type="button" onClick={attach}>Attach…</button>
                : f.file ? <button class="df-btn btn-xs" type="button" onClick={() => run('mux_fonts', { op: 'remove', path: f.file }, 'Font removed')}>Remove</button>
                : <span class="df-faint">—</span>}
            </div>
          );
        })}
        {!fonts.length && <div class="rline"><span class="df-faint">○</span><span class="grow df-muted">{pv.partial ? pv.partial : 'No ASS/SSA subtitles in the output: no fonts needed.'}</span></div>}
        {others.map((a) => (
          <div class="atrow"><span class="df-faint">·</span><span class="ell" title={a.name}>{a.name}</span><span class="df-muted">from the base · not a font or cover</span>
            <span class={a.kept ? 'warn' : 'df-muted'}>{a.kept ? 'kept on purpose (the rule check warns)' : 'left out (junk)'}</span>
            <button class="df-btn btn-xs" type="button" onClick={() => run('mux_tags_edit', { op: a.kept ? 'strip_attachment' : 'keep_attachment', id: a.id })}>{a.kept ? 'Leave out' : 'Keep'}</button></div>
        ))}
      </div>
    </section>
  );
}

// ------------------------------------------------------------ rule check part

/** The rule check's chapter lines: "Snap all to scene starts" once
 * above the chapters off a scene start, each with Go to chapter. Shown on
 * Naming and tracks under the other rule lines. */
export function RuleCheckExtras({ pv }: { pv: OutputPreview }) {
  const all = [...pv.findings, ...pv.tracks.flatMap((t) => t.findings)];
  const scene = all.filter((f) => findingChapter(f) !== null);
  const list = pv.chapter_list ?? [];
  if (!list.length) return null;
  if (!scene.length) return <div class="rline"><span class="ok">✓</span><span class="grow">Every chapter starts on the first frame of a scene</span></div>;
  return (
    <>
      <div class="rline"><span class="warn">!</span><span class="grow">Chapters off the first frame of a scene: players start them a few frames early or late.</span>
        <button class="df-btn btn-xs" type="button" title="Each one with a scene start within 2 s moves there; one undo step" onClick={snapAll}>Snap all to scene starts</button></div>
      {scene.map((f) => {
        const n = findingChapter(f)!;
        const c = list[n - 1];
        return (
          <div class="rline"><span class="warn">!</span><span class="grow">{f.text}</span>
            {c && <a class="acc" href="#" onClick={(e) => { e.preventDefault(); goToChapter(c.n, c.start); }}>Go to chapter</a>}</div>
        );
      })}
    </>
  );
}

export function MuxExtras({ pv }: { pv: OutputPreview }) {
  return (
    <div class="mx4">
      <Chapters pv={pv} />
      <Cover pv={pv} />
      <Tags pv={pv} />
      <Attachments pv={pv} />
    </div>
  );
}

