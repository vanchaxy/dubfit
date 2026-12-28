import { describe, expect, it, vi } from 'vitest';
import type { Lane, Timeline } from './model';

// The player's calls, recorded (the app's bridge, mocked).
const calls: { tool: string; args: any }[] = [];
let timeline: Timeline;
vi.mock('../bridge', () => ({
  inApp: true,
  CallError: class extends Error {},
  call: async (tool: string, args: any = {}) => {
    calls.push({ tool, args });
    if (tool === 'editor_timeline') return timeline;
    if (tool === 'review_items') return { items: [] };
    return {};
  },
  listen: async () => () => {},
}));

const { load, setEd } = await import('./state');

const lane = (id: string, kind: Lane['kind'], fit?: string, audio: Lane['audio'] = 'ready'): Lane =>
  ({ id, group: id, kind, name: id, role: '', caption: '', audio, collapsed: false, fit });
const tl = (head: number, preparing: boolean, lanes: Lane[]) =>
  ({ head, duration_secs: 60, frame_secs: 0.032, video: null, regions: [], open: 0, states: {}, budgets: [], markers: [], preparing, lanes }) as unknown as Timeline;
const loads = () => calls.filter((c) => c.tool === 'app_player' && c.args.cmd === 'load').length;
const lastMix = () => calls.filter((c) => c.tool === 'app_player' && (c.args.cmd === 'mix' || c.args.cmd === 'load')).map((c) => (c.args.cmd === 'load' ? c.args.mix : c.args)).at(-1);

describe('the player follows Check', () => {
  it('reloads when a lane becomes ready, also while others prepare and after an edit made meanwhile', async () => {
    const ref = lane('ref:0:3', 'reference');
    const res1 = lane('res:1:1', 'result', '1:1');
    timeline = tl(7, true, [ref, res1, lane('res:2:1', 'result', '2:1', 'preparing')]);
    await load(true);
    expect(loads()).toBe(1);
    // An edit while the second dub is still being prepared.
    timeline = tl(8, true, [ref, res1, lane('res:2:1', 'result', '2:1', 'preparing')]);
    await load();
    expect(loads()).toBe(2);
    // The second dub's audio is ready: the player gets its lane.
    timeline = tl(8, false, [ref, res1, lane('res:2:1', 'result', '2:1')]);
    await load();
    expect(loads()).toBe(3);
    // Nothing changed: no reload.
    await load();
    expect(loads()).toBe(3);
  });
  it('a selection in another dub moves what plays at once, words and player alike', async () => {
    setEd({ mute: new Set(), solo: new Set(), chosen: false, sel: null, region: null, show: null });
    const heard = () => (lastMix().lanes as { id: string; solo: boolean }[]).filter((l) => l.solo).map((l) => l.id);
    expect(heard()).toEqual(['res:1:1']);
    setEd({ sel: { lane: 'res:2:1', a: 1, b: 2 } as never });
    expect(heard()).toEqual(['res:2:1']);
    expect(lastMix().only).toBe(true);
    const n = calls.length;
    setEd({ player: { pos: 3, playing: true, meters: [0, 0], device: true } as never });
    expect(calls.length).toBe(n);
  });
});
