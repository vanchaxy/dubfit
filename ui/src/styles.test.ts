import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';

// Layout facts of app.css that once broke Check: one
// screen's class reused by another with a different layout (Settings' tool
// table `.trow` turned the Tracks tab's rows into its six-column grid), and
// a fixed overlay class reused for a progress bar (`.busy` drew the Render
// bars across the status bar).

const CSS = readFileSync(new URL('./styles/app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

/** Top-level rules (outside @media) as [selector, body]. */
function rules(css: string): [string, string][] {
  const out: [string, string][] = [];
  let depth = 0, start = 0, sel = '';
  for (let i = 0; i < css.length; i++) {
    if (css[i] === '{') { if (depth === 0) { sel = css.slice(start, i).trim(); start = i + 1; } depth++; }
    else if (css[i] === '}') { depth--; if (depth === 0) { out.push([sel, css.slice(start, i)]); start = i + 1; } }
  }
  return out.filter(([s]) => !s.startsWith('@'));
}

const prop = (body: string, p: string) => new RegExp(`(?:^|;|\\s)${p}\\s*:\\s*([^;]+)`).exec(body)?.[1].trim();

describe('app.css layout rules', () => {
  const all = rules(CSS);
  it('no class gets two different layouts from two top-level rules', () => {
    const seen = new Map<string, string>();
    const clash: string[] = [];
    for (const [s, body] of all) {
      for (const one of s.split(',').map((x) => x.trim()).filter((x) => /^\.[\w-]+$/.test(x))) {
        for (const p of ['display', 'grid-template-columns', 'position']) {
          const v = prop(body, p);
          if (!v) continue;
          const k = `${one} ${p}`;
          if (seen.has(k) && seen.get(k) !== v) clash.push(`${k}: ${seen.get(k)} / ${v}`);
          seen.set(k, v);
        }
      }
    }
    expect(clash).toEqual([]);
  });
  it('a fixed overlay class is never the class of another element', () => {
    const fixed = all.filter(([s, b]) => prop(b, 'position') === 'fixed').flatMap(([s]) => s.split(',').map((x) => x.trim()).filter((x) => /^\.[\w-]+$/.test(x)));
    const reused: string[] = [];
    for (const [s] of all) {
      for (const one of s.split(',').map((x) => x.trim())) {
        const last = one.split(/\s+|>|\+|~/).filter(Boolean).pop() ?? '';
        for (const f of fixed) if (one !== f && new RegExp(`\\${f}(?![\\w-])`).test(last) && !last.startsWith(f)) reused.push(`${f} in ${one}`);
      }
    }
    expect(reused).toEqual([]);
  });
  it('the Tracks tab rows and the tool table rows are different classes', () => {
    const sels = all.map(([s]) => s);
    expect(sels.some((s) => s.includes('.trow--dub'))).toBe(true);
    expect(sels.filter((s) => /(^|,\s*)\.trow\s*$/.test(s))).toHaveLength(1);
    expect(sels.some((s) => s.startsWith('.toolrow'))).toBe(true);
  });
  it('the cue under the video is a small fixed box; the right column never scrolls as a whole', () => {
    const body = (sel: string) => all.filter(([s]) => s.split(',').map((x) => x.trim()).includes(sel)).map(([, b]) => b).join(';');
    expect(prop(body('.onesub__text'), 'max-height')).toBe('48px');
    expect(prop(body('.onesub__text'), 'overflow-y')).toBe('auto');
    expect(prop(body('.onesub__text'), 'font')).toMatch(/12px\/16px/);
    expect(prop(body('.check-right'), 'overflow')).toBe('hidden');
    expect(prop(body('.check-right .inspector__scroll'), 'min-height')).toBe('0');
  });
});
