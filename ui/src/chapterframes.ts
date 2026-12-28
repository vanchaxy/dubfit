// Frames and scene starts for chapter work: the
// frame step over a list of the base video's real timestamps, the words
// of the video box, the frame strip and the scene check. The data comes
// from `video_frames` and `output_preview` / `mux_extras`.

import { fmtTime } from './muxextras';
import type { Finding } from './model';

export interface VFrame { t: number; n: number; offset?: number; time?: string; score?: number | null; scene_start?: boolean; src?: string | null }
export interface SceneLine { on_start: boolean; frames_off: number; start?: number | null; words: string }

/** The frame `vt` falls in: the last one whose timestamp is at most vt + 0.5 ms; -1 before the first. */
export function frameIndex(frames: VFrame[], vt: number): number {
  let i = -1;
  for (let k = 0; k < frames.length && frames[k].t <= vt + 0.0005; k++) i = k;
  return i;
}

/**
 * One frame back (-1) or forward (+1) from video time `vt`: the frame to go
 * to, or null when the list doesn't reach it (ask for frames around vt).
 * A time between frames steps back to the frame it falls in.
 */
export function stepFrame(frames: VFrame[], vt: number, dir: -1 | 1): VFrame | null {
  const i = frameIndex(frames, vt);
  if (i < 0) return null;
  const between = vt > frames[i].t + 0.0005;
  const j = dir < 0 ? (between ? i : i - 1) : i + 1;
  if (j < 0 || j >= frames.length) return null;
  return frames[j];
}

/** "frame 702 · 0:00:29.279" (the frame's own number and time when known, else from the frame rate). */
export function frameWords(vt: number, fps: number | null | undefined, frame?: VFrame | null): string {
  const n = frame ? frame.n : fps ? Math.floor(vt * fps + 0.02) : null;
  const t = frame ? frame.t : vt;
  return `${n !== null ? `frame ${n.toLocaleString('en').replace(/,/g, ' ')} · ` : ''}${fmtTime(t)}`;
}

/** The thumbnail's caption: its offset in frames from the chapter's frame and its time. */
export function thumbCaption(f: VFrame): string {
  const o = f.offset ?? 0;
  return `${o > 0 ? `+${o}` : o === 0 ? '0' : `−${-o}`} · ${f.time ?? fmtTime(f.t)}`;
}

/** A chapter row's scene words: "on a scene start", "6 frames early", "1 frame late", "mid-scene". */
export function sceneShort(s: SceneLine | null | undefined): { text: string; ok: boolean } | null {
  if (!s) return null;
  if (s.on_start) return { text: 'on a scene start', ok: true };
  if (s.start === null || s.start === undefined) return { text: 'mid-scene', ok: false };
  const n = Math.abs(s.frames_off);
  return { text: `${n} ${n === 1 ? 'frame' : 'frames'} ${s.frames_off > 0 ? 'early' : 'late'}`, ok: false };
}

/** The chapter a `chapter_scene` finding is about ("chapter 2 'Opening' at …"), or null. */
export function findingChapter(f: Finding): number | null {
  if (f.rule !== 'chapter_scene') return null;
  const m = /^chapter (\d+)\b/i.exec(f.text);
  return m ? Number(m[1]) : null;
}

/** The toast after "Snap all to scene starts". */
export function snapAllWords(done: string | undefined): string {
  return done ?? 'Chapters snapped to scene starts';
}
