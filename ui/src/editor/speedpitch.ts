// The Speed / tempo dialog's pitch measurement: what it preselects
// and the line it shows.
// Pure: tested in speedpitch.test.ts.

/** The dialog’s ratio (output / dub duration, as `edit_range` speed takes it) from its values. */
export function dialogRatio(v: { how?: string; ratio?: number; from?: string; to?: string }): number | null {
  const fps = (x?: string) => (x === '23.976' ? 24000 / 1001 : x === '29.97' ? 30000 / 1001 : Number(x));
  const r = v.how === 'ratio' ? Number(v.ratio) : fps(v.from) / fps(v.to);
  return Number.isFinite(r) && r > 0 ? r : null;
}

/** The base and the selection's dub three ways on one grid
 * (base64 bytes as `editor_spectrogram` sends them). */
export interface PitchPicture { start: number; end: number; columns: number; bins: number; base: string; speed: string; tempo: string; as_is: string }

export interface PitchAnswer {
  suggest: 'speed' | 'tempo' | 'uncertain'; measured_semitones: number | null; expected_semitones: number; confidence: number; frames_used: number; words: string;
  /** What the core preselects after the spectral second opinion
   * (absent from older answers: the pitch's own `suggest` then). */
  preselect?: 'speed' | 'tempo' | null;
  spectral?: { speed: number; tempo: number; winner: 'speed' | 'tempo' | null; closer: number } | null;
  spectral_words?: string | null;
  picture?: PitchPicture | null;
}

/** The choice to preselect: tempo for a corrected pitch, speed for one
 * that moved; with the spectral second opinion its winner when the pitch
 * is uncertain and nothing when they disagree; nothing when
 * uncertain (the dialog keeps what it has). */
export function preselect(a: PitchAnswer | null | undefined): { tempo: boolean } | null {
  if (!a) return null;
  if (a.preselect !== undefined) return a.preselect ? { tempo: a.preselect === 'tempo' } : null;
  if (a.suggest === 'uncertain') return null;
  return { tempo: a.suggest === 'tempo' };
}

/** The spectral second opinion's line, if it ran. */
export function spectralLine(a: PitchAnswer | null | undefined): { text: string; cls: string } | null {
  if (!a?.spectral_words) return null;
  const tells = !!a.spectral?.winner;
  const agrees = tells && (a.preselect ?? null) === a.spectral!.winner;
  return { text: a.spectral_words, cls: agrees ? 'ok' : 'warn' };
}

export type Way = 'speed' | 'tempo' | 'as_is';

/** The three-way switch above the options. */
export const WAYS: { id: Way; name: string }[] = [
  { id: 'speed', name: 'Speed change' },
  { id: 'tempo', name: 'Tempo change' },
  { id: 'as_is', name: 'As is' },
];

/** The way the picture shows: the option under the pointer, else the
 * switch's own choice, else the option chosen (the picked one stays). */
export function shownWay(hover: Way | null, view: Way | null, tempo: boolean): Way {
  return hover ?? view ?? (tempo ? 'tempo' : 'speed');
}

/** The picture's caption for the way shown. */
export function wayCaption(w: Way): string {
  return w === 'as_is'
    ? 'As is: the dub as the edit list plays it now, on the base'
    : `${w === 'speed' ? 'Speed change' : 'Tempo change'} laid on the base — grey harmonic lines: right; orange and blue lines spreading with frequency: wrong`;
}

/** The line under the choices: the measured value, the confidence, and
 * "uncertain" when there is too little shared bed or music. */
export function pitchLine(a: PitchAnswer | null | undefined, state: 'idle' | 'measuring' | 'failed', why = ''): { text: string; cls: string } {
  if (state === 'measuring') return { text: 'Measuring the pitch of the selection against the base…', cls: 'df-muted' };
  if (state === 'failed') return { text: `Pitch not measured: ${why}`, cls: 'df-muted' };
  if (!a) return { text: '', cls: '' };
  const conf = a.suggest === 'uncertain' ? '' : ` · ${Math.round(a.confidence * 100)} % sure`;
  return { text: `${a.words}${conf}`, cls: a.suggest === 'uncertain' ? 'warn' : 'ok' };
}

/** The option's badge: "measured" on the one the measurement picked. */
export const measuredBadge = (a: PitchAnswer | null | undefined, tempo: boolean) =>
  a && a.suggest !== 'uncertain' && (a.suggest === 'tempo') === tempo ? 'measured' : '';
