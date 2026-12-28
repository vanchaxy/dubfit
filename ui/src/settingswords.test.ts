import { describe, expect, it } from 'vitest';
import { appleWords, badges, deeWords, escClosesSettings, SECTIONS, tabOf, toolGlyph, usedFor, whereWords } from './settingswords';
import { packageRows, type ToolsStatus } from './words4';

const tools = (over: Record<string, string> = {}): ToolsStatus => {
  const T = (tool: string, pkg: string, req: string, status = 'ok', path: string | null = `C:\\DF\\tools\\${pkg}\\${tool}.exe`) =>
    ({ tool, package: pkg, requirement: req, status: over[pkg] ?? status, origin: 'bundled', path, version: '7.1', caveats: [] as [string, string][] });
  return {
    tools_dir: 'C:\\DF\\tools',
    tools: [T('ffmpeg', 'ffmpeg', 'required'), T('ffprobe', 'ffmpeg', 'required'), T('mkvmerge', 'mkvtoolnix', 'required'), T('deew', 'deew', 'required'),
      T('dee', 'dee', 'optional', 'missing', null), T('mediainfo', 'mediainfo', 'optional'), T('qaac', 'qaac', 'optional')],
    packages: [], blocking: [],
  };
};

describe('Settings', () => {
  it('ten sections in order', () => {
    expect(SECTIONS.map((s) => s.title)).toEqual(['Tools', 'Defaults', 'Ad classifier', 'Ads corpus', 'Database IDs', 'Audio and video', 'Claude connection', 'This computer', 'Keyboard shortcuts', 'About']);
    expect(tabOf('ads')).toBe('corpus');
    expect(tabOf('keys')).toBe('keys');
    expect(tabOf(undefined)).toBe('tools');
  });
  it('badges: tools missing, classifier on, the project’s IDs, Claude on', () => {
    const b = badges({ tools: tools({ ffmpeg: 'missing', deew: 'broken' }), classifier: 'preset', project: true, mcp: 'running' });
    expect(b.tools).toEqual({ text: '2 missing', cls: 'warn' });
    expect(b.classifier?.text).toBe('on');
    expect(b.ids?.text).toBe('project');
    expect(b.claude?.text).toBe('on');
    const none = badges({ tools: tools(), classifier: 'off', project: false, mcp: 'off' });
    expect(none).toEqual({});
    expect(badges({ tools: tools({ qaac: 'partial' }), project: false }).tools).toEqual({ text: '1 to look at', cls: 'df-muted' });
    expect(badges({ tools: null, project: false, mcp: 'failed' }).claude?.text).toBe('not running');
  });
  it('Esc closes Settings unless a dialog, the sheet or its own menu is open', () => {
    expect(escClosesSettings({ settings: true, dialog: [], sheet: false }, false)).toBe(true);
    expect(escClosesSettings({ settings: true, dialog: [{}], sheet: false }, false)).toBe(false);
    expect(escClosesSettings({ settings: true, dialog: [], sheet: true }, false)).toBe(false);
    expect(escClosesSettings({ settings: true, dialog: [], sheet: false }, true)).toBe(false);
    expect(escClosesSettings({ settings: false, dialog: [], sheet: false }, false)).toBe(false);
  });
  it('the Tools table: glyph, used for or what it blocks, where', () => {
    const rows = packageRows(tools({ mediainfo: 'missing' }));
    const by = (p: string) => rows.find((r) => r.package === p)!;
    expect(toolGlyph(by('ffmpeg'))).toEqual({ g: '✓', cls: 'ok' });
    expect(whereWords(by('ffmpeg'), 'C:\\DF\\tools')).toBe('tools\\ffmpeg');
    expect(whereWords(by('mediainfo'), 'C:\\DF\\tools')).toBe('—');
    expect(whereWords({ ...by('ffmpeg'), override: 'D:\\ff' }, 'C:\\DF\\tools')).toBe('override: D:\\ff');
    expect(usedFor(by('ffmpeg'))).toEqual({ text: 'Reading, decoding and analysis', blocks: false });
    expect(usedFor(by('mediainfo'))).toEqual({ text: "blocks: after the mux's read-back and cross-check, and MediaInfo in the MKV check.", blocks: true });
    expect(deeWords(by('dee')).text).toBe('! not set: choose your DEE folder');
    expect(appleWords({ ...by('qaac'), status: 'partial' }).cls).toBe('warn');
    expect(appleWords(by('qaac')).text).toBe('✓ found');
  });
});
