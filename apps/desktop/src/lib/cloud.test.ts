import { describe, expect, it } from 'vitest';
import { contextLabel, formatUsd, isCloudRef, shortPrice, sizeLabel } from './cloud';

describe('cloud formatting', () => {
  it('recognizes cloud references', () => {
    expect(isCloudRef('cloud:openrouter/deepseek/deepseek-v4-pro')).toBe(true);
    expect(isCloudRef('llamacpp:qwen3-8b/q4_k_m')).toBe(false);
    expect(isCloudRef(null)).toBe(false);
  });

  it('formats dollars the Brazilian way', () => {
    expect(formatUsd(1.2)).toBe('US$ 1,20');
    expect(formatUsd(0.00042)).toBe('US$ 0,0004');
    expect(formatUsd(0)).toBe('US$ 0,00');
  });

  it('shows the answer price in the picker', () => {
    expect(shortPrice({ pricing: { inputPerMillion: 1.6, outputPerMillion: 3.2 } })).toBe('~US$ 3,20/1M saída');
    expect(shortPrice({ pricing: null })).toBe('plano do provedor');
    expect(shortPrice({ pricing: { inputPerMillion: 0, outputPerMillion: 0 } })).toBe('grátis');
  });

  it('labels sizes and contexts', () => {
    expect(sizeLabel(1600)).toBe('1,6 tri');
    expect(sizeLabel(117)).toBe('117 bi');
    expect(sizeLabel(null)).toBeNull();
    expect(contextLabel(1_048_576)).toBe('1M');
    expect(contextLabel(262_144)).toBe('262 mil');
  });
});
