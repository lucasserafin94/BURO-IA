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

/** About 100 tokens of answer. */
const text = { content: 'palavra '.repeat(50), meta: null };

describe('answerSpeed', () => {
  it("uses the engine's own timings", () => {
    const e = execution({ plan: { timings } });
    expect(answerSpeed(text, e).writing).toBeCloseTo(42.32, 1);
    expect(speedText(text, e)).toBe('42,3 tokens/s · leitura a 1.250 tokens/s · 2.000 tokens reaproveitados');
  });

  it('an old answer divides by the time after its first token, not by the whole wait', () => {
    const e = execution({});
    expect(answerSpeed(text, e)).toEqual({ writing: 10, reading: null, reused: null });
    expect(speedText(text, e)).toBe('10 tokens/s');
  });

  it('shows nothing when the count has reasoning that did not come with the text', () => {
    // 2,000 tokens thought out of sight, then 100 of answer in ten seconds.
    const e = execution({ locality: 'CLOUD', completionTokens: 2_100 });
    expect(speedText(text, e)).toBeNull();
    // The engine measures its own work: nothing to guess.
    expect(answerSpeed({ content: 'Sim.', meta: null }, execution({ plan: { timings } })).writing).toBeCloseTo(
      42.32,
      1,
    );
  });

  it('shows nothing for a turn that used tools without engine timings', () => {
    const agent = { ...text, meta: { type: 'agent' as const, status: 'done' as const, steps: [] } };
    expect(speedText(agent, execution({}))).toBeNull();
    expect(speedText(agent, execution({ plan: { timings } }))).toContain('42,3 tokens/s');
  });

  it('shows nothing when neither exists', () => {
    expect(speedText(text, execution({ firstTokenMs: null }))).toBeNull();
    expect(speedText(text, execution({ completionTokens: null }))).toBeNull();
    expect(speedText(text, execution({ firstTokenMs: 12_000 }))).toBeNull();
    expect(speedText(text, execution({ plan: null, completionTokens: null }))).toBeNull();
    expect(
      speedText(text, execution({ plan: { timings: { ...timings, promptUs: 0, generationUs: 0, cachedTokens: 0 } } })),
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
