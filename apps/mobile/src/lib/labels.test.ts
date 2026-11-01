import { describe, expect, it } from 'vitest';
import { elapsed } from './labels';

describe('elapsed', () => {
  it('shows seconds, then minutes, then hours', () => {
    expect(elapsed(45)).toBe('45 s');
    expect(elapsed(60)).toBe('1 min');
    expect(elapsed(130)).toBe('2 min 10 s');
    expect(elapsed(3900)).toBe('1 h 5 min');
  });
});
