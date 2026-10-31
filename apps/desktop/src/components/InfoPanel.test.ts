import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { contextSegments } from './InfoPanel';

describe('contextSegments', () => {
  it('splits the window into proportional segments that add up to 100%', () => {
    const segs = contextSegments({
      model: 'qwen3:8b',
      modelName: 'Qwen3 8B',
      runtime: 'llamaCpp',
      contextWindow: 8192,
      modelMaxContext: 40960,
      systemTokens: 100,
      messageTokens: 3000,
      reservedTokens: 1024,
      freeTokens: 4068,
      messagesIncluded: 10,
      messagesTotal: 10,
      lastMeasuredPromptTokens: null,
      estimated: true,
    });
    expect(segs.map((s) => s.key)).toEqual(['messages', 'system', 'reserved', 'free']);
    const total = segs.reduce((a, s) => a + s.pct, 0);
    expect(total).toBeCloseTo(100, 5);
    expect(segs[0]?.tokens).toBe(3000);
  });
});
