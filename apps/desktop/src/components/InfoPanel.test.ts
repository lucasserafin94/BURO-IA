import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { contextSegments } from './InfoPanel';

const noCompaction = {
  member: 'main',
  summaryTokens: 0,
  compaction: null,
  uncompactedTokens: 0,
  autoCompactAt: 6553,
  autoPaused: false,
  canCompact: false,
};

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
      ...noCompaction,
    });
    expect(segs.map((s) => s.key)).toEqual(['messages', 'system', 'reserved', 'free']);
    const total = segs.reduce((a, s) => a + s.pct, 0);
    expect(total).toBeCloseTo(100, 5);
    expect(segs[0]?.tokens).toBe(3000);
  });

  it('shows the summary of compacted messages as its own segment', () => {
    const segs = contextSegments({
      model: 'llama3.2:3b',
      modelName: 'Llama 3.2 3B',
      runtime: 'llamaCpp',
      contextWindow: 8192,
      modelMaxContext: 131072,
      systemTokens: 800,
      messageTokens: 1500,
      reservedTokens: 1024,
      freeTokens: 3668,
      messagesIncluded: 4,
      messagesTotal: 40,
      lastMeasuredPromptTokens: 6900,
      estimated: true,
      ...noCompaction,
      summaryTokens: 1200,
      uncompactedTokens: 9800,
      canCompact: true,
    });
    expect(segs.map((s) => s.key)).toEqual(['messages', 'summary', 'system', 'reserved', 'free']);
    expect(segs.reduce((a, s) => a + s.pct, 0)).toBeCloseTo(100, 5);
  });
});
