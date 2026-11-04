import { describe, expect, it } from 'vitest';
import { messageTime } from './Activity';

describe('messageTime', () => {
  it('shows the hour and, for an answer, how long it took', () => {
    const at = new Date(2026, 10, 4, 14, 32, 5).toISOString();
    expect(messageTime(at)).toBe('14:32');
    expect(messageTime(at, null)).toBe('14:32');
    expect(messageTime(at, 12_400)).toBe('14:32 · 12 s');
    expect(messageTime(at, 75_000)).toBe('14:32 · 1 min 15 s');
    expect(messageTime('não é data')).toBeNull();
  });
});
