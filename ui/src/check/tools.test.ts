import { describe, expect, it } from 'vitest';
import { EDIT_BUTTONS, toolState, tabKey } from './tools';
import { byId, showKey } from '../keys';

describe('the Check toolbar', () => {
  it('has nine edit tools with their keys and tooltips', () => {
    expect(EDIT_BUTTONS.map((b) => b.name)).toEqual(['Delete', 'Silence', 'From base', 'Base bed', 'As delivered', 'Speed…', 'Move…', 'Split', 'Marker']);
    expect(EDIT_BUTTONS.map((b) => showKey(b.key))).toEqual(['X', 'G', 'F', 'U', 'K', 'T', 'M', 'S', 'B']);
    for (const b of EDIT_BUTTONS) {
      expect(b.tip.length).toBeGreaterThan(10);
      expect(byId(b.key)).toBeDefined();
    }
    // Play 4 + Edit 9 = 13 default tools.
    expect(4 + EDIT_BUTTONS.length).toBe(13);
  });

  it('is off without a selection, except Marker', () => {
    for (const b of EDIT_BUTTONS) expect(toolState(b.id, false).off).toBe(b.id !== 'marker');
  });

  it('shows the cost from edit_preview, or why not', () => {
    expect(toolState('silence', true, { allowed: true, cost: '+0 s' })).toEqual({ off: false, cost: '0 s', why: '' });
    expect(toolState('fill', true, { allowed: true, cost: '+0.19 s' }).cost).toBe('+0.19 s');
    expect(toolState('restore', true, { allowed: true, cost: '−5.00 s' }).cost).toBe('−5.00 s');
    const d = toolState('delete', true, { allowed: false, reason: 'over the picture' });
    expect(d).toEqual({ off: false, cost: 'not over picture', why: 'over the picture' });
    expect(toolState('split', true).cost).toBe('');
  });
});

describe('the bottom panel tabs', () => {
  it('C opens the Cues tab from any tab and closes it when open', () => {
    expect(tabKey(null, 'cues')).toBe('cues');
    expect(tabKey('match', 'cues')).toBe('cues');
    expect(tabKey('cues', 'cues')).toBeNull();
  });
});
