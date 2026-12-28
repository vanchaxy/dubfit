// The sync tolerance field: one number for the predicted sync,
// QC and the small-drift plan, as a time field in milliseconds
// or video frames with its own remembered unit, its range and the note
// below half an audio frame. Used on Sync's What runs panel (the project's
// value, saved at once) and in Settings → Defaults (new projects).

import { TimeInput } from './timeinput';
import { ctxOf } from '../timefield';
import { ed } from '../editor/state';
import { TOLERANCE_CAPTION, toleranceError, toleranceNote } from '../syncwords';

export function ToleranceField({ ms, onSet, frameMs, disabled, label = 'Sync tolerance' }: {
  ms: number | null;
  onSet: (ms: number) => void;
  frameMs: number;
  disabled?: boolean;
  label?: string;
}) {
  const ctx = ctxOf({ rate: 48000, fps: ed().tl?.video?.fps ?? 24000 / 1001, frameSamples: 1024 });
  const note = ms == null ? null : toleranceNote(ms, frameMs);
  return (
    <span class="col g2">
      <span class="row g6 wrap">
        <span class="df-muted">{label}</span>
        <TimeInput name={label} value={ms == null ? null : ms / 1000} ctx={ctx} kind="tolerance" units={['ms', 'vframes']} disabled={disabled}
          check={(secs) => toleranceError(secs * 1000)}
          onSet={(secs) => onSet(Math.round(secs * 1000 * 10) / 10)} />
      </span>
      <span class="df-caption">{TOLERANCE_CAPTION}</span>
      {note && <span class="df-caption warn" role="note">{note}</span>}
    </span>
  );
}
