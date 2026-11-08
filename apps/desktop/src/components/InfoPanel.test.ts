import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { contextSegments, contextTitle, fmtTokens } from './InfoPanel';

describe('fmtTokens', () => {
  it('shows thousands as k and millions as M, with a decimal comma', () => {
    expect(fmtTokens(950)).toBe('950');
    expect(fmtTokens(8192)).toBe('8,2k');
    expect(fmtTokens(200_000)).toBe('200k');
    expect(fmtTokens(131_072)).toBe('131,1k');
    expect(fmtTokens(1_000_000)).toBe('1M');
    expect(fmtTokens(1_048_576)).toBe('1M');
    expect(fmtTokens(1_200_000)).toBe('1,2M');
    expect(fmtTokens(2_000_000)).toBe('2M');
    expect(fmtTokens(999_949)).toBe('999,9k');
  });
});

const noCompaction = {
  contextAuto: false,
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

describe('contextTitle', () => {
  const u = {
    model: 'cloud:anthropic/claude-opus-4-7',
    modelName: null,
    runtime: 'cloud' as const,
    contextWindow: 795_600,
    modelMaxContext: 1_000_000,
    systemTokens: 0,
    messageTokens: 0,
    reservedTokens: 1024,
    freeTokens: 0,
    messagesIncluded: 0,
    messagesTotal: 0,
    lastMeasuredPromptTokens: null,
    estimated: true,
    ...noCompaction,
  };
  it('says the cloud uses the most the model takes', () => {
    expect(contextTitle({ ...u, contextAuto: true })).toContain('Na nuvem o BURO usa o máximo do modelo (1.000.000');
    expect(contextTitle({ ...u, contextAuto: true })).toContain('até o que o limite de gasto cobre');
    expect(contextTitle({ ...u, runtime: 'llamaCpp', contextAuto: true })).toContain('automática');
    expect(contextTitle(u)).toBeUndefined();
  });
});
