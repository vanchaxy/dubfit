// Settings' words: the ten sections with their
// badges, and the Tools table's columns (state, used for or what it
// blocks, where). Pure, tested in settingswords.test.ts.

import type { PackageRow, ToolsStatus } from './words4';
import { packageRows } from './words4';

/** Esc closes Settings unless a dialog, the shortcut sheet or one
 * of its own menus or dialogs (`inner`) is open. */
export function escClosesSettings(s: { settings: boolean; dialog: unknown[]; sheet: boolean }, inner: boolean): boolean {
  return s.settings && !s.dialog.length && !s.sheet && !inner;
}

export type SettingsTab = 'tools' | 'defaults' | 'classifier' | 'corpus' | 'ids' | 'audio' | 'claude' | 'computer' | 'keys' | 'about';

/** The ten sections in order. */
export const SECTIONS: { id: SettingsTab; title: string }[] = [
  { id: 'tools', title: 'Tools' },
  { id: 'defaults', title: 'Defaults' },
  { id: 'classifier', title: 'Ad classifier' },
  { id: 'corpus', title: 'Ads corpus' },
  { id: 'ids', title: 'Database IDs' },
  { id: 'audio', title: 'Audio and video' },
  { id: 'claude', title: 'Claude connection' },
  { id: 'computer', title: 'This computer' },
  { id: 'keys', title: 'Keyboard shortcuts' },
  { id: 'about', title: 'About' },
];

/** Old section names (and the smoke test's) open their section. */
export function tabOf(x: string | null | undefined): SettingsTab {
  if (x === 'ads') return 'corpus';
  return SECTIONS.find((s) => s.id === x)?.id ?? 'tools';
}

export interface BadgeFacts { tools: ToolsStatus | null; classifier?: string | null; project: boolean; mcp?: string | null }
export interface Badge { text: string; cls: 'warn' | 'err' | 'df-muted' | 'ok' }

/** Tools: a required tool missing or not working. */
export function missingRequired(rows: PackageRow[]): PackageRow[] {
  return rows.filter((r) => r.required && (r.status === 'missing' || r.status === 'broken'));
}

/** What needs a look but blocks nothing (outdated, partly installed,
 * an optional tool that doesn't work). */
export function toLookAt(rows: PackageRow[]): PackageRow[] {
  return rows.filter((r) => !missingRequired([r]).length && (r.status === 'outdated' || r.status === 'partial' || r.status === 'broken'));
}

/** The badge per section: Tools "2 missing", Ad classifier "on",
 * Database IDs "project", Claude connection "on". */
export function badges(f: BadgeFacts): Partial<Record<SettingsTab, Badge>> {
  const out: Partial<Record<SettingsTab, Badge>> = {};
  if (f.tools) {
    const rows = packageRows(f.tools);
    const miss = missingRequired(rows).length;
    const look = toLookAt(rows).length;
    if (miss) out.tools = { text: `${miss} missing`, cls: 'warn' };
    else if (look) out.tools = { text: `${look} to look at`, cls: 'df-muted' };
  }
  if (f.classifier && f.classifier !== 'off') out.classifier = { text: 'on', cls: 'df-muted' };
  if (f.project) out.ids = { text: 'project', cls: 'df-muted' };
  if (f.mcp === 'running') out.claude = { text: 'on', cls: 'df-muted' };
  else if (f.mcp === 'failed') out.claude = { text: 'not running', cls: 'warn' };
  return out;
}

// ------------------------------------------------------------ the Tools table

/** "✓ / ! / ×" with its class. */
export function toolGlyph(r: PackageRow): { g: string; cls: 'ok' | 'warn' | 'err' | 'df-muted' } {
  if (r.status === 'ok') return { g: '✓', cls: 'ok' };
  if (r.status === 'outdated' || r.status === 'partial') return { g: '!', cls: 'warn' };
  if (r.status === 'broken') return { g: '×', cls: 'err' };
  return r.required ? { g: '!', cls: 'warn' } : { g: '○', cls: 'df-muted' };
}

/** "Used for": what it's for, or what its absence blocks. */
export function usedFor(r: PackageRow): { text: string; blocks: boolean } {
  if (r.status === 'ok' || !r.blocks) return { text: r.what, blocks: false };
  const b = r.blocks.replace(/^Blocks:\s*/i, '');
  return { text: /^blocks:/i.test(r.blocks) ? `blocks: ${b.charAt(0).toLowerCase()}${b.slice(1)}` : r.blocks, blocks: true };
}

/** "Where": the bundled folder (`tools\ffmpeg`), "override: <path>", or
 * "—" when it isn't there. */
export function whereWords(r: PackageRow, toolsDir: string): string {
  if (r.override) return `override: ${r.override}`;
  if (r.status === 'missing' || !r.path) return '—';
  const sep = toolsDir.includes('\\') ? '\\' : '/';
  const norm = (p: string) => p.replace(/[\\/]+/g, '/').toLowerCase();
  const dir = norm(toolsDir).replace(/\/$/, '');
  const p = norm(r.path);
  if (dir && p.startsWith(`${dir}/`)) {
    const rest = r.path.slice(toolsDir.replace(/[\\/]$/, '').length + 1).split(/[\\/]/)[0];
    return `tools${sep}${rest}`;
  }
  return r.path;
}

/** The DEE card: its state in words. */
export function deeWords(r: PackageRow | undefined): { text: string; cls: 'ok' | 'warn' } {
  if (!r) return { text: 'not in this build', cls: 'warn' };
  if (r.status === 'ok') return { text: `✓ found${r.version ? ` · ${r.version}` : ''}`, cls: 'ok' };
  return { text: r.override ? "! not found in that folder: choose the folder with DEE's program" : '! not set: choose your DEE folder', cls: 'warn' };
}

/** The qaac card: Apple's DLLs found or not. */
export function appleWords(r: PackageRow | undefined): { text: string; cls: 'ok' | 'warn' | 'df-muted' } {
  if (!r || r.status === 'missing') return { text: 'qaac first', cls: 'df-muted' };
  if (r.status === 'partial') return { text: "! missing: qaac can't encode without them", cls: 'warn' };
  return { text: '✓ found', cls: 'ok' };
}
