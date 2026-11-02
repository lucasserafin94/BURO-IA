import { describe, expect, it } from 'vitest';
import { amountLabel, contextLabel, formatUsd, isCloudRef, resetLabel, shortPrice, sizeLabel } from './cloud';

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

describe('usage popover', () => {
  it('says when a limit resets', () => {
    const now = new Date('2026-11-01T12:00:00Z');
    expect(resetLabel(null, now)).toBeNull();
    expect(resetLabel('2026-11-02T03:00:00Z', now)).toMatch(/^reinicia \S+ \d\d:\d\d$/);
    expect(resetLabel('2026-12-01T00:00:00Z', now)).toMatch(/^reinicia \d\d\/\d\d$/);
  });

  it('shows amounts with and without a limit', () => {
    const bar = { label: 'x', used: 2.5, limit: 10, unit: 'usd' as const, resetsAt: null };
    expect(amountLabel(bar)).toBe('US$ 2,50 de US$ 10,00');
    expect(amountLabel({ ...bar, limit: null })).toBe('US$ 2,50');
    expect(amountLabel({ ...bar, unit: 'percent', used: 25, limit: 100 })).toBe('25% usado');
    expect(amountLabel({ ...bar, unit: 'requests', used: 12, limit: 50 })).toBe('12 de 50 pedidos');
  });
});
