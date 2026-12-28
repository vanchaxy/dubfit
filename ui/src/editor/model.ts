// Shapes of the editor's core replies (crates/core/src/api/editor.rs).

import type { Cue, SubsInfo } from './subwords';

export interface Lane {
  id: string;
  group: string;
  kind: 'reference' | 'source' | 'result' | 'reencoded' | 'kept' | 'subtitles' | 'qc';
  name: string;
  sub?: string | null;
  role: string;
  caption: string;
  audio: 'ready' | 'preparing' | 'none' | 'failed';
  collapsed: boolean;
  fit?: string;
  /** Subtitle cues with their text and checks. */
  cues?: Cue[];
  /** A subtitle lane: the fitted audio it follows. */
  follows?: string;
  /** A Result lane: how many subtitle tracks follow it. */
  followers?: number;
  /** A subtitle lane: method, hand edits, flagged cues. */
  subs?: SubsInfo | null;
  /** An audio lane's own grid: rate, codec frame (samples and
   * seconds; a fit's edits snap to it) and codec (ffprobe name). */
  rate?: number;
  frame_samples?: number;
  frame_secs?: number;
  codec?: string;
}

export interface Region {
  id: string;
  lane: string;
  kind: string;
  start: number;
  end: number;
  label: string;
  state?: string;
  key?: string;
  fit?: string;
  review?: number;
  badge?: number;
  editable: boolean;
  detail: any;
}

export interface Budget { track: string; name: string; reencoded_secs: number | null; percent: number | null; whole_track: boolean; text: string }

export interface Timeline {
  head: number;
  duration_secs: number;
  frame_secs: number;
  video: { path: string; delay_secs: number; fps?: number | null; name: string } | null;
  lanes: Lane[];
  regions: Region[];
  open: number;
  states: Record<string, number>;
  budgets: Budget[];
  markers: { id: number; at_secs: number; note: string }[];
  /** The output's chapters as they will be muxed. */
  chapters?: { start: number; name: string; name_uk?: string | null }[];
  preparing: boolean;
  /** Per fit: its Dub items on the output, Source-lane and file axes. */
  maps?: Record<string, MapPiece[]>;
  /** Per fit: strong sync anchors as [Source-lane s, output s]. */
  anchors?: Record<string, [number, number][]>;
}

export interface MapPiece { out_a: number; out_b: number; src_a: number; src_b: number; file_a: number; file_b: number }

export interface Preview {
  allowed: boolean;
  reason?: string;
  label?: string;
  cost?: string;
  delta_secs?: number | null;
  gain_db?: number | null;
  whole_track: boolean;
}
