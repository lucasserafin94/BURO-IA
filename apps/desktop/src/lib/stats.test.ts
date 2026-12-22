import { describe, expect, it } from 'vitest';
import type { Execution } from '@buro/shared-types';
import { answerSpeed, speedText, wasCut } from './stats';

const execution = (over: Partial<Execution>): Execution => ({
  id: 'e',
  messageId: 'm',
  plan: { intent: 'conversation' },
  model: 'llamacpp:a/q4',
  runtime: 'llamaCpp',
  locality: 'LOCAL',
  promptTokens: 4000,
  completionTokens: 100,
  latencyMs: 12_000,
  firstTokenMs: 2_000,
  error: null,
  createdAt: '',
  costUsd: null,
  ...over,
});

const timings = {
  promptTokens: 2000,
  promptUs: 1_600_000,
  generatedTokens: 100,
  generationUs: 2_363_000,
  cachedTokens: 2000,
};

describe('answerSpeed', () => {
  it("uses the engine's own timings", () => {
    const e = execution({ plan: { timings } });
    expect(answerSpeed(e).writing).toBeCloseTo(42.32, 1);
    expect(speedText(e)).toBe('42,3 tokens/s · leitura a 1.250 tokens/s · 2.000 tokens reaproveitados');
  });

  it('an old answer divides by the time after its first token, not by the whole wait', () => {
    const e = execution({});
    expect(answerSpeed(e)).toEqual({ writing: 10, reading: null, reused: null });
    expect(speedText(e)).toBe('10 tokens/s');
  });

  it('shows nothing when neither exists', () => {
    expect(speedText(execution({ firstTokenMs: null }))).toBeNull();
    expect(speedText(execution({ completionTokens: null }))).toBeNull();
    expect(speedText(execution({ firstTokenMs: 12_000 }))).toBeNull();
    expect(speedText(execution({ plan: null, completionTokens: null }))).toBeNull();
    expect(
      speedText(execution({ plan: { timings: { ...timings, promptUs: 0, generationUs: 0, cachedTokens: 0 } } })),
    ).toBeNull();
  });
});

describe('wasCut', () => {
  it('only when the size limit ended the answer', () => {
    expect(wasCut(execution({ plan: { stopReason: 'length' } }))).toBe(true);
    expect(wasCut(execution({}))).toBe(false);
    expect(wasCut(execution({ plan: null }))).toBe(false);
    expect(wasCut(null)).toBe(false);
  });
});
