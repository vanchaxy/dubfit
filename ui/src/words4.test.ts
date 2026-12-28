import { beforeEach, describe, expect, it } from 'vitest';
import {
  trackLabel, downloadable, episodeState, exceptionWords, packageRows, qcWords, reencodedWords, seasonLine, syncWords,
  taskFailure, templateCarries, timeLeft, toolStatusWords, type EpisodeRow, type SeasonInfo, type ToolsStatus,
  installNow, toolAction, toolSecondary, appleGetLabel, ACTION_WORD, firstRunPlan, updatesReady, failedWords, verifyWords, mb, type ToolPackage,
  stepWords, openWords, exceptionCell, qcMiWords, groupCount, unplacedRows, approveAllRows, approvalWhat, MEASURED_AGAIN,
} from './words4';
import type { Approval } from './model';
import { canonical, conflict, keyOf, rebind, setUserKeys, showKey } from './keys';

const ep = (o: Partial<EpisodeRow>): EpisodeRow => ({
  id: 'S01E02', project: 'p', status: 'ready', files: {}, exceptions: 0, exception_list: [], review_open: 0, ambiguities: [], ...o,
});

describe('short track names', () => {
  it('drops the file name down to what tells the track apart', () => {
    expect(trackLabel('Ukrainian MVO (Example S01E02 ukr MVO StudioA.mkv)', "Example's Big Show S01E02 BDRip 1080p.mkv")).toBe('Ukrainian MVO (StudioA)');
    expect(trackLabel('Japanese audio (jap.aac)')).toBe('Japanese audio');
    expect(trackLabel('Ukrainian MVO (StudioA)')).toBe('Ukrainian MVO (StudioA)');
    expect(trackLabel('Video')).toBe('Video');
  });
});

describe('season dashboard words', () => {
  it('episode status with glyph and words, applying while its job runs', () => {
    expect(episodeState(ep({ status: 'muxed' }))).toMatchObject({ glyph: '✓', words: 'Muxed' });
    expect(episodeState(ep({ status: 'review' })).state).toBe('attn');
    expect(episodeState(ep({ status: 'ready' }), null, true).words).toBe('Ready · waits for approval');
    expect(episodeState(ep({ status: 'matched' }), { progress: 0.4 }).words).toBe('Applying template · 40%');
    expect(episodeState(ep({ status: 'matched' })).words).toBe('Matched · not started');
  });
  it('exceptions without review ids, with what to do', () => {
    expect(exceptionWords({ kind: 'review', message: '#3 end: the reference runs 7.1 s longer' })).toBe('End: the reference runs 7.1 s longer — decide');
    expect(exceptionWords({ kind: 'review', message: '#1 outro: reference runs 7.083 s past the last match [Ask]' })).toBe('Outro: reference runs 7.083 s past the last match — decide');
    expect(exceptionWords({ kind: 'files', message: 'no file for group dvo' })).toBe('No file for group dvo — add it or drop the track');
  });
  it('columns in words', () => {
    expect(reencodedWords(ep({ reencoded_secs: 0.277, budget_pct: 0.019 }))).toBe('0.28 s (0.02 %)');
    expect(reencodedWords(ep({ reencoded_secs: 0 }))).toBe('nothing');
    // A retime / variable-speed fit re-encodes the whole track once.
    expect(reencodedWords(ep({ reencoded_whole: true }))).toBe('whole track (speed change)');
    expect(reencodedWords(ep({}))).toBe('—');
    expect(qcWords('pass')).toEqual({ text: '✓ pass', cls: 'ok' });
    expect(qcWords('INFO').cls).toBe('ok');
    expect(syncWords(4.165)).toBe('+4.2 ms');
    expect(seasonLine(['muxed', 'attn', 'not', 'not'])).toBe('1 muxed · 1 need attention · 2 not started');
  });
  it('what a template carries (a reference, not a replay)', () => {
    const c = templateCarries({ layout: [{ sub_method: 'follow' }, {}], encode: { encoder: 'qaac' }, naming: {}, decisions: [{}], thresholds: { min_psr: 16.2 } });
    expect(c[0]).toBe('Track layout and roles (2 tracks)');
    expect(c.join(' · ')).toContain('encode settings (qaac)');
    expect(c.join(' · ')).not.toMatch(/offset|gain|position/);
  });
});

describe('tools in words', () => {
  const st: ToolsStatus = {
    tools_dir: 't', blocking: ['dee'],
    tools: [
      { tool: 'ffmpeg', package: 'ffmpeg', requirement: 'required', status: 'ok', version: '8.1.1', caveats: [] },
      { tool: 'ffprobe', package: 'ffmpeg', requirement: 'required', status: 'missing', caveats: [] },
      { tool: 'dee', package: 'dee', requirement: 'required', status: 'missing', caveats: [] },
      { tool: 'truehdd', package: 'truehdd', requirement: 'optional', status: 'missing', caveats: [['info', 'x']] },
    ],
    packages: [
      { name: 'truehdd', version: '0.6.3', url: 'u', homepage: '', size: 3_000_000, license: 'MIT', sha256: 'ab', installable: true, optional: true },
      { name: 'dee', version: '6.7', url: '', homepage: '', license: 'Dolby', sha256: '', installable: false, not_installable: 'user supplied', optional: false },
    ],
  };
  it('one row per package, worst status, what it blocks', () => {
    const rows = packageRows(st);
    expect(rows.map((r) => r.name)).toEqual(['ffmpeg, ffprobe', 'Dolby encoder (DEE)', 'truehdd']);
    expect(rows[0].status).toBe('missing');
    expect(rows[0].folder).toBe(true);
    expect(toolStatusWords(rows[1]).text).toBe('× Missing');
    expect(toolStatusWords(rows[2]).text).toBe('○ Not installed');
    expect(rows[1].blocks).toContain('AC-3');
    expect(downloadable(rows).map((r) => r.package)).toEqual(['truehdd']);
  });
});

describe('Settings → Tools rows', () => {
  const pkg = (o: Partial<ToolPackage>): ToolPackage => ({ name: 'x', version: '1.0', url: 'https://h/x.zip', homepage: 'https://h/', license: 'MIT', sha256: 'ab', installable: true, optional: true, verification: 'sha256', ...o });
  const status = (tools: ToolsStatus['tools'], packages: ToolPackage[]): ToolsStatus => ({ tools_dir: 't', blocking: [], tools, packages });
  const st = status([
    { tool: 'ffmpeg', package: 'ffmpeg', requirement: 'required', status: 'missing', caveats: [] },
    { tool: 'ffprobe', package: 'ffmpeg', requirement: 'required', status: 'missing', caveats: [] },
    { tool: 'mkvmerge', package: 'mkvtoolnix', requirement: 'required', status: 'ok', version: '98.0', caveats: [] },
    { tool: 'eac3to', package: 'eac3to', requirement: 'required', status: 'outdated', version: '3.61', caveats: [['warning', 'eac3to below 4.03']] },
    { tool: 'dee', package: 'dee', requirement: 'required', status: 'missing', caveats: [] },
    { tool: 'qaac', package: 'qaac', requirement: 'optional', status: 'partial', version: '3.07', caveats: [] },
    { tool: 'mediainfo', package: 'mediainfo', requirement: 'optional', status: 'missing', caveats: [] },
    { tool: 'sox', package: 'sox', requirement: 'optional', status: 'missing', caveats: [] },
    { tool: 'whisper', package: 'whisper', requirement: 'optional', status: 'missing', caveats: [] },
  ], [
    pkg({ name: 'ffmpeg', version: '8.1.1', size: 162_766_175, license: 'GPL-3.0-or-later' }),
    pkg({ name: 'mkvtoolnix', version: '98.0', update: { current: '98.0', latest: '99.0', newer: true, installable: true, notes: 'tag fixes' } }),
    pkg({ name: 'eac3to', version: '4.03', url: '', installable: false, verification: null, download_page: 'https://www.rationalqm.us/eac3to/', instructions: 'Download the zip, then Install from a file…' }),
    pkg({ name: 'dee', version: '6.7', url: '', installable: false, verification: null, download_page: 'https://professional.dolby.com/', instructions: 'Choose its folder.' }),
    pkg({ name: 'qaac', version: '3.07', download_page: 'https://www.apple.com/itunes/download/win64' }),
    pkg({ name: 'mediainfo', version: '26.01', verification: 'size', last: { state: 'mismatch', message: 'size mismatch', ts: 1 } }),
    pkg({ name: 'sox', version: '14.4.2', verification: 'sha1', last: { state: 'network', message: 'the connection was cut: got 62 of 100 bytes from u', ts: 1 } }),
    pkg({ name: 'whisper', version: 'r245.4', size: 1_424_256_246, verification: 'size' }),
  ]);
  const rows = packageRows(st);
  const r = (p: string) => rows.find((x) => x.package === p)!;
  it('a running install shows its stage and percent, and Cancel', () => {
    const jobs = [{ id: 7, kind: 'tools_install', state: 'running', label: 'Get tools: ffmpeg, sox', message: 'ffmpeg: downloading', progress: 0.45 }];
    const now = installNow(jobs, 'ffmpeg');
    expect(now).toEqual({ job: 7, stage: 'downloading', percent: 45 });
    expect(toolStatusWords(r('ffmpeg'), now)).toMatchObject({ text: '↓ Downloading · 45 %', bar: 45 });
    expect(toolAction(r('ffmpeg'), now)).toBe('cancel');
    expect(installNow(jobs, 'sox')?.stage).toBe('queued');
    expect(toolStatusWords(r('sox'), installNow(jobs, 'sox')).text).toBe('○ Waiting to download');
    expect(installNow(jobs, 'mkvtoolnix')).toBeNull();
    expect(toolStatusWords(r('ffmpeg'), { job: 7, stage: 'verifying', percent: 100 }).text).toBe('Verifying checksum…');
  });
  it('states and the one action that fixes each row', () => {
    expect(toolAction(r('ffmpeg'))).toBe('get');
    expect(toolAction(r('mkvtoolnix'))).toBe('update');
    expect(toolAction(r('eac3to'))).toBe('from-file');
    expect(toolAction(r('dee'))).toBe('dee');
    expect(toolStatusWords(r('qaac')).text).toBe('! Partly installed');
    expect(toolAction(r('qaac'))).toBe('apple');
    expect(toolStatusWords(r('mediainfo'))).toMatchObject({ text: '■ Blocked', cls: 'err' });
    expect(toolAction(r('mediainfo'))).toBe('redownload');
    expect(toolStatusWords(r('sox'))).toMatchObject({ text: '× Failed', sub: 'connection lost at 62 %' });
    expect(toolAction(r('sox'))).toBe('retry');
    expect(failedWords({ state: 'network', message: 'fetching u: http status: 404', ts: 0 })).toMatch(/404/);
    expect(updatesReady(rows).map((x) => x.package)).toEqual(['mkvtoolnix']);
  });
  it('first run: one list with sizes and licences, whisper unticked, the manual steps', () => {
    const plan = firstRunPlan(rows);
    expect(plan.downloads.map((d) => [d.row.package, d.checked])).toEqual([
      ['ffmpeg', true], ['mediainfo', true], ['sox', true], ['whisper', false],
    ]);
    expect(plan.manual.map((m) => m.package)).toEqual(['dee', 'qaac', 'eac3to']);
    expect(plan.apple).toBeNull();
    expect(plan.manual[0].link).toBe('https://professional.dolby.com/');
    expect(plan.bytes).toBe(162_766_175);
    expect(mb(1_424_256_246)).toBe('1.33 GB');
    expect(verifyWords(r('sox').pkg!)).toMatch(/SHA-1/);
    expect(verifyWords(r('whisper').pkg!)).toMatch(/exact size/);
  });
  it('qaac: Get Apple DLLs (one click from Apple) with the folder way beside it', () => {
    const apple = { url: 'https://www.apple.com/itunes/download/win64', host: 'apple.com' };
    const st2 = status([{ tool: 'qaac', package: 'qaac', requirement: 'optional', status: 'partial', version: '3.07', caveats: [] }], [pkg({ name: 'qaac', version: '3.07', apple_dlls: apple })]);
    const q = packageRows(st2)[0];
    expect(toolAction(q)).toBe('apple-get');
    expect(appleGetLabel(apple)).toBe('Get Apple DLLs (about 200 MB download)');
    expect(toolSecondary(q, 'apple-get')).toEqual(['apple']);
    expect(ACTION_WORD.apple).toBe('Add Apple DLLs from a folder…');
    // Without an installer in the table: the folder way is the action.
    expect(toolAction(r('qaac'))).toBe('apple');
    // The job "Get Apple DLLs for qaac" drives the qaac row.
    const jobs = [{ id: 9, kind: 'tools_install', state: 'running', label: 'Get Apple DLLs for qaac', message: 'qaac: extracting', progress: 1 }];
    expect(installNow(jobs, 'qaac')).toEqual({ job: 9, stage: 'extracting', percent: 100 });
    expect(installNow(jobs, 'sox')).toBeNull();
    // A failed Get Apple DLLs: the reason, and the same action again.
    const bad = packageRows(status(st2.tools, [pkg({ name: 'qaac', apple_dlls: apple, last: { state: 'failed', message: "extracting `Apple's installer`: not Apple's iTunes installer (no MZ header)", ts: 1 } })]))[0];
    expect(toolStatusWords(bad).text).toBe('× Failed');
    expect(toolAction(bad)).toBe('apple-get');
    // First run: Apple's DLLs are a download in the same approval, not a manual step.
    const fr = firstRunPlan(packageRows(st2));
    expect(fr.apple).toEqual(apple);
    expect(fr.manual.find((m) => m.package === 'qaac')).toBeUndefined();
  });
  it('a refused download (VideoHelp "Hi bot"): Retry, with Install from a file… beside it', () => {
    const refused = { state: 'refused', message: 'videohelp.com refused the download for now (it sent a web page instead of the file) — try again later, or download it in your browser and use Install from a file…', ts: 1 };
    const st3 = status([{ tool: 'eac3to', package: 'eac3to', requirement: 'required', status: 'missing', caveats: [] }], [pkg({ name: 'eac3to', version: '4.03', sha256_source: 'computed from the file VideoHelp served on 2026-11-28 (no published checksum)', last: refused })]);
    const e = packageRows(st3)[0];
    expect(toolStatusWords(e)).toMatchObject({ text: '× Failed', sub: 'VideoHelp refused the download for now — try again later, or Install from a file…' });
    expect(toolAction(e)).toBe('retry');
    expect(toolSecondary(e, 'retry')).toEqual(['from-file']);
    expect(verifyWords(e.pkg!)).toBe('SHA-256 pinned in the app — computed from the file VideoHelp served on 2026-11-28 (no published checksum)');
    expect(taskFailure('tools_install', `eac3to: ${refused.message}`, 'failed').text).toMatch(/turned the app away/);
  });
  it('install task failures in words', () => {
    expect(taskFailure('tools_install', 'sox: checksum mismatch for `sox` (SHA-1)', 'failed').text).toMatch(/pinned file/);
    expect(taskFailure('tools_install', 'sox: the connection was cut: got 1 of 2 bytes', 'failed').action?.route).toBe('settings');
  });
});

describe('tasks', () => {
  it('failures say what to do next', () => {
    expect(taskFailure('analyze', 'ffprobe not found in tools\\ffmpeg', 'failed').action?.route).toBe('settings');
    expect(taskFailure('render', null, 'cancelled').text).toMatch(/^Cancelled/);
    // A tool's refusal names what is missing (deew's config keys) and links Settings → Tools.
    const deew = taskFailure('retime', 'retime: The Dolby encoder (deew) refused its settings file: it needs the settings default_bitrates, summary_sections that this Dub Fitter does not write. (Settings → Tools).\n`deew.exe -i x` failed (exit code: 1):\nERROR: …', 'failed');
    expect(deew.text).toMatch(/^The Dolby encoder \(deew\).*default_bitrates, summary_sections/);
    expect(deew.action?.route).toBe('settings');
    expect(taskFailure('render', 'render refused: 1 suggestion not confirmed', 'failed').action?.route).toBe('check');
    expect(taskFailure('mux', 'weird', 'failed').action?.route).toBe('mux');
  });
  it('time left only once it can be told', () => {
    expect(timeLeft(0.01, 30)).toBeNull();
    expect(timeLeft(0.5, 30)).toBe('about 30 s left');
    expect(timeLeft(0.25, 120)).toBe('about 6 min left');
  });
});

describe('shortcuts', () => {
  beforeEach(() => setUserKeys({}));
  it('rebinds single keys; the handlers see the default key', () => {
    expect(showKey('delete')).toBe('X');
    rebind('delete', 'q');
    expect(keyOf('delete')).toBe('q');
    expect(canonical('q')).toBe('x');
    expect(canonical('x')).toBe('');
    expect(canonical('n')).toBe('n');
    expect(canonical('N')).toBe('N');
    rebind('next', 'j');
    expect(canonical('J')).toBe('N');
    rebind('delete', null);
    expect(canonical('x')).toBe('x');
  });
  it('refuses taken and fixed keys', () => {
    expect(conflict('delete', 'g')).toMatch(/Silence/);
    expect(conflict('delete', 'Enter')).toMatch(/single/);
    rebind('confirm', 'q');
    expect(keyOf('confirm')).toBe('Enter');
  });
  // M = Move…, B = Marker, K = As delivered.
  it('has the Check toolbar\'s keys', () => {
    expect(showKey('move')).toBe('M');
    expect(showKey('marker')).toBe('B');
    expect(showKey('restore')).toBe('K');
    expect(canonical('m')).toBe('m');
    expect(canonical('b')).toBe('b');
    expect(conflict('loop', 'm')).toMatch(/Move/);
    expect(conflict('loop', 'b')).toMatch(/Marker/);
  });
});

describe('Season dashboard', () => {
  it('the Step column from season_status', () => {
    expect(stepWords(ep({ step: { current: 5, id: 'review' } }))).toEqual({ text: '4 Check', cls: 'chk' });
    expect(stepWords(ep({ step: { current: 4, id: 'analyze' } })).text).toBe('3 Sync');
    expect(stepWords(ep({ step: { current: 6, id: 'render' } })).text).toBe('5 Render + QC');
    expect(stepWords(ep({ step: null, status: 'matched' }))).toEqual({ text: 'waiting', cls: 'df-muted' });
    expect(stepWords(ep({ status: 'muxed', step: { current: 7, id: 'mux' } })).text).toBe('✓ 6 Mux');
    expect(stepWords(ep({}), { progress: 0.4 }).text).toBe('applying · 40 %');
  });
  it('open in Check, exceptions, QC · MediaInfo', () => {
    expect(openWords(ep({ review_open: 3, review_total: 11, step: { current: 5, id: 'review' } }))).toBe('3 of 11');
    expect(openWords(ep({ review_open: 0, review_total: 0, step: { current: 6, id: 'render' } }))).toBe('0');
    expect(openWords(ep({ step: null }))).toBe('—');
    expect(exceptionCell(ep({ exceptions: 2, exception_list: [{ kind: 'files', message: '1 dub missing' }, { kind: 'review', message: '#4 outro' }] }))).toEqual({ text: '1 dub missing — add it or drop the track', cls: 'warn', more: 1 });
    expect(exceptionCell(ep({}))).toEqual({ text: '—', cls: 'df-muted', more: 0 });
    expect(qcMiWords(ep({ status: 'muxed', qc: 'PASS' }))).toEqual({ text: '✓ pass · MediaInfo', cls: 'ok', mediainfo: true });
    expect(qcMiWords(ep({ status: 'rendered', qc: 'FAIL' })).text).toBe('× failed');
  });
  it('the template card: measured again in every episode', () => {
    expect(MEASURED_AGAIN).toContain('MediaInfo');
    expect(MEASURED_AGAIN[0]).toBe('Offsets, sections and cuts');
  });
  it('group counts and Assign… for a file no episode took', () => {
    const info: SeasonInfo = {
      path: 's', name: 'Example Show', templates: [], unmatched: ['D:\\shows\\studiod\\Example Show 09 StudioD.mka', 'D:\\elsewhere\\x.mka'],
      groups: [{ name: 'base', role: 'base', dir: 'D:\\shows\\bd', files: [] }, { name: 'Studio D', role: 'extra', dir: 'D:\\shows\\studiod\\', files: [] }],
      episodes: [
        { id: 'S01E01', files: { base: { path: 'a', matched_by: 'name' }, 'Studio D': { path: 'b', matched_by: 'name' } }, project: 'p1', project_exists: true, ambiguities: [] },
        { id: 'S01E02', files: { base: { path: 'c', matched_by: 'name' } }, project: 'p2', project_exists: false, ambiguities: [] },
      ],
    };
    expect(groupCount(info.groups[0], info)).toEqual({ text: '2 of 2', ok: true });
    expect(groupCount(info.groups[1], info)).toEqual({ text: '1 of 2', ok: false });
    expect(unplacedRows(info)).toEqual([
      { path: 'D:\\shows\\studiod\\Example Show 09 StudioD.mka', name: 'Example Show 09 StudioD.mka', group: 'Studio D' },
      { path: 'D:\\elsewhere\\x.mka', name: 'x.mka', group: null },
    ]);
  });
  it('Approve all pending (N)…: every request with its episode, what it does and who asked', () => {
    const A = (id: number, plain: any, actor = 'user', summary = ''): Approval => ({ id, op: 'render', kinds: ['render'], summary, plain, actor, state: 'pending' });
    const list = [
      A(7, { what: 'mux', file_name: 'Example.Show.S01E02.mkv' }, 'user', 'S01E02.dubfit'),
      A(3, { what: 'render_batch', renders: [{ plan: { reencoded_secs: 0.3 } }, { plan: { reencoded_secs: 0.1 } }] }, 'mcp', 'episodes/S01E01.dubfit'),
      { ...A(9, { what: 'mux' }), state: 'approved' },
    ];
    const rows = [{ id: 'S01E01', project: 'D:\\shows\\Example Show.episodes\\S01E01.dubfit' }, { id: 'S01E02', project: 'D:\\shows\\Example Show.episodes\\S01E02.dubfit' }];
    expect(approveAllRows(list, rows)).toEqual([
      { id: 3, episode: 'S01E01', what: 'Render 2 dubs · 0.4 s re-encoded', who: 'asked by Claude' },
      { id: 7, episode: 'S01E02', what: 'Mux Example.Show.S01E02.mkv', who: 'your request' },
    ]);
    expect(approvalWhat(A(1, { what: 'render', render: { name: 'StudioA', plan: { reencoded_secs: 0 } } }))).toBe('Render StudioA · nothing re-encoded');
  });
});
