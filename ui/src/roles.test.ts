import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import type { Row } from './model';
import {
  audioTitle, dropOnRow, langName, moveInSection, reorder, stepInSection, typeSections, subTitle, suggestionSummary, titleGaps, titlePreview, withEdit, ROLE_LABEL, roleClass,
} from './roles';
import { generate, OUT, TOKENS } from '../scripts/tokens.mjs';

const row = (o: Partial<Row>): Row => ({
  track: '2:0', kind: 'audio', name: 'Ukrainian audio (ukr.aac)', caption: '', role: 'fit', role_label: 'Fit to reference',
  role_options: ['fit', 'drop'], in_output: true, position: 3, reference: null, reference_options: [], referenced_by: 0,
  lang: 'ukr', lang_name: 'Ukrainian', vo_type: null, source_label: null, studio: null, sub_kind: null, translator: null,
  default: false, forced: false, commentary: false, title: null, title_preview: null, own_title: null,
  facts: { format: 'AAC', channels: '2.0', bitrate_kbps: 192 }, suggested: {}, needs: {}, hints: [], original: false, base: false,
  ...o,
});

describe('title preview (same rules as the core)', () => {
  it('builds the pages/40 audio title from the fields and the stream', () => {
    // These strings are asserted by crates/core/src/roles.rs tests too.
    expect(titlePreview(row({}))).toBe('Ukrainian | AAC | 2.0 | 192 kbps');
    expect(titlePreview(row({ vo_type: 'DVO' }))).toBe('Ukrainian | AAC | 2.0 | 192 kbps | DVO');
    expect(audioTitle(row({ vo_type: 'MVO', source_label: 'StudioA', studio: 'Студія «Х»' }))).toBe(
      'Ukrainian | AAC | 2.0 | 192 kbps | MVO | StudioA | Студія «Х»',
    );
    expect(titlePreview(row({ lang: 'jpn' }))).toBe('Japanese | AAC | 2.0 | 192 kbps');
  });
  it('keeps a valid own title on kept audio until a field contradicts it', () => {
    const own = 'Ukrainian | AAC | 2.0 | 212 kbps | MVO | StudioA';
    const kept = row({ role: 'keep', base: true, vo_type: 'MVO', own_title: own, facts: { format: 'AAC', channels: '2.0', bitrate_kbps: 212 } });
    expect(titlePreview(kept)).toBe(own);
    expect(titlePreview(withEdit(kept, 'vo_type', 'DUB'))).toBe('Ukrainian | AAC | 2.0 | 212 kbps | DUB');
    // A fitted track gets the automatic title.
    expect(titlePreview({ ...kept, role: 'fit' })).toBe('Ukrainian | AAC | 2.0 | 212 kbps | MVO');
  });
  it('explicit titles win; dropped tracks have none', () => {
    expect(titlePreview(row({ title: 'Custom' }))).toBe('Custom');
    expect(titlePreview(row({ in_output: false, role: 'drop' }))).toBeNull();
  });
  it('subtitles: kind, else the forced flag, else Full', () => {
    const s = row({ kind: 'subtitles', facts: null, lang: 'ukr' });
    expect(subTitle({ ...s, sub_kind: 'Forced' })).toBe('Ukrainian | Forced');
    expect(subTitle({ ...s, forced: true })).toBe('Ukrainian | Forced');
    expect(titlePreview(s)).toBe('Ukrainian | Full');
    expect(subTitle({ ...s, translator: 'Хтось' })).toBe('Ukrainian | Full | Переклад: Хтось');
  });
  it('a live edit removes the suggestion and the need, and updates the title', () => {
    const r = row({ needs: { vo_type: 'Listen and choose.' }, suggested: { lang: 'Language from the file name “ukr.aac”' } });
    expect(titleGaps(r)).toEqual(['type?']);
    const e = withEdit(r, 'vo_type', 'SVO');
    expect(e.needs.vo_type).toBeUndefined();
    expect(e.suggested.lang).toBeDefined();
    expect(e.title_preview).toBe('Ukrainian | AAC | 2.0 | 192 kbps | SVO');
    expect(titleGaps(e)).toEqual([]);
  });
});

describe('role logic', () => {
  it('names roles in releaser words and colours references and fits', () => {
    expect(ROLE_LABEL.reference_keep).toBe('Reference + Keep');
    expect(ROLE_LABEL.fit).toBe('Fit to reference');
    expect(roleClass('reference')).toContain('df-role--ref');
    expect(roleClass('fit')).toContain('df-role--fit');
    expect(roleClass('drop')).toBe('df-role');
  });
  it('shows languages by name, never a code', () => {
    expect(langName('jpn')).toBe('Japanese');
    expect(langName('ja')).toBe('Japanese');
    expect(langName('und')).toBe('Unknown — choose');
    expect(langName('xyz')).toBe('Other language');
  });
  it('groups the table by type in output order, dropped last', () => {
    const rows = [
      row({ track: '0:0', kind: 'video', position: 1 }),
      row({ track: '0:3', kind: 'subtitles', position: 4 }),
      row({ track: '0:1', kind: 'audio', position: 3 }),
      row({ track: '1:1', kind: 'audio', position: 2 }),
      row({ track: '1:0', kind: 'video', in_output: false, position: null, role: 'drop' }),
    ];
    const s = typeSections(rows);
    expect(s.map((x) => [x.key, x.rows.map((r) => r.track)])).toEqual([
      ['video', ['0:0']], ['audio', ['1:1', '0:1']], ['subtitles', ['0:3']], ['dropped', ['1:0']],
    ]);
    expect(stepInSection(rows, '0:1', -1)).toEqual(['0:0', '0:1', '1:1', '0:3']);
    expect(stepInSection(rows, '1:1', -1)).toBeNull();
    expect(dropOnRow(rows, '0:1', '1:1')).toEqual(['0:0', '0:1', '1:1', '0:3']);
    expect(dropOnRow(rows, '0:1', '0:3')).toBeNull();
    expect(dropOnRow(rows, '1:0', '0:0')).toBeNull();
    // An interleaved order is written back with the kinds contiguous.
    const mixed = [
      row({ track: '0:0', kind: 'video', position: 1 }), row({ track: '0:3', kind: 'subtitles', position: 2 }),
      row({ track: '0:1', kind: 'audio', position: 3 }), row({ track: '1:1', kind: 'audio', position: 4 }),
    ];
    expect(moveInSection(mixed, '1:1', 0)).toEqual(['0:0', '1:1', '0:1', '0:3']);
  });

  it('reorders for drag and drop', () => {
    expect(reorder(['a', 'b', 'c', 'd'], 'd', 1)).toEqual(['a', 'd', 'b', 'c']);
    expect(reorder(['a', 'b', 'c'], 'a', 9)).toEqual(['b', 'c', 'a']);
  });
  it('summarises suggestions', () => {
    expect(suggestionSummary({ with_suggestions: 4, suggested_values: 9 })).toBe('4 tracks have suggestions · 9 guessed values');
    expect(suggestionSummary({ with_suggestions: 0, suggested_values: 0 })).toBe('Roles confirmed');
  });
});

describe('design tokens', () => {
  it('tokens.css is generated from the current tokens.json', () => {
    expect(readFileSync(OUT, 'utf8')).toBe(generate(JSON.parse(readFileSync(TOKENS, 'utf8'))));
  });
});
