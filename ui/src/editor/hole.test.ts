import { describe, expect, it } from 'vitest';
import { holeBackground } from './hole';

describe('the video under the page', () => {
  it('paints the background around the video rectangle, not over it', () => {
    const bg = holeBackground('rgb(20, 24, 28)', { x: 1000, y: 100, w: 360, h: 600 }, { x: 1010, y: 110, w: 340, h: 191 })!;
    expect(bg['background-color']).toBe('transparent');
    expect(bg['background-image'].split('linear-gradient').length - 1).toBe(4);
    expect(bg['background-size']).toBe('360px 10px, 360px 399px, 10px 191px, 10px 191px');
    expect(bg['background-position']).toBe('0px 0px, 0px 201px, 0px 10px, 350px 10px');
    expect(bg['background-repeat']).toBe('no-repeat');
  });
  it('an element the video does not overlap keeps its background', () => {
    expect(holeBackground('red', { x: 0, y: 0, w: 100, h: 100 }, { x: 200, y: 0, w: 50, h: 50 })).toBeNull();
  });
  it('a hole larger than the element leaves no band', () => {
    const bg = holeBackground('red', { x: 10, y: 10, w: 20, h: 20 }, { x: 0, y: 0, w: 100, h: 100 })!;
    expect(bg['background-size']).toBe('20px 0px, 20px 0px, 0px 20px, 0px 20px');
  });
});
