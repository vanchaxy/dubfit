import { describe, expect, it } from 'vitest';
import { SHORTCUTS, byId, conflict, showKey } from './keys';

describe('keys: Split', () => {
  it('Shift+E is bound to Split, next to Together on E', () => {
    expect(byId('split_listen')?.key).toBe('Shift+E');
    expect(showKey('split_listen')).toBe('Shift+E');
    expect(byId('together')?.key).toBe('e');
  });
  it('no other shortcut uses Shift+E and E stays free of conflicts', () => {
    expect(SHORTCUTS.filter((s) => s.key === 'Shift+E')).toHaveLength(1);
    expect(conflict('together', 'e')).toBeNull();
    expect(SHORTCUTS.filter((s) => s.key === 'e').map((s) => s.id)).toEqual(['together']);
  });
});
