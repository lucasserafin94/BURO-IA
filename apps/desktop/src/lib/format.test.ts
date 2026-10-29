import { describe, expect, it } from 'vitest';
import { formatBytes, formatEta, formatMemory, formatParams, protectBareNumbers } from './format';

describe('format', () => {
  it('keeps a bare number answer visible', () => {
    expect(protectBareNumbers('21.')).toBe('21\\.');
    expect(protectBareNumbers('Total:\n391.')).toBe('Total:\n391\\.');
    expect(protectBareNumbers('1. primeiro\n2. segundo')).toBe('1. primeiro\n2. segundo');
    expect(protectBareNumbers('```\n1.\n```')).toBe('```\n1.\n```');
  });

  it('formats decimal sizes', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(5_200_000_000)).toBe('5,2 GB');
    expect(formatBytes(274_000_000)).toBe('274 MB');
    expect(formatBytes(null)).toBe('—');
  });

  it('formats memory with binary units', () => {
    expect(formatMemory(24 * 1024 ** 3)).toBe('24 GB');
    expect(formatMemory(512 * 1024 ** 2)).toBe('512 MB');
    expect(formatMemory(0)).toBe('—');
  });

  it('formats eta', () => {
    expect(formatEta(null)).toBe('');
    expect(formatEta(42)).toBe('42s restantes');
    expect(formatEta(600)).toBe('10 min restantes');
    expect(formatEta(3720)).toBe('1h 2min restantes');
  });

  it('formats parameter counts', () => {
    expect(formatParams(8_190_000_000)).toBe('8,2B');
    expect(formatParams(32_800_000_000)).toBe('33B');
    expect(formatParams(137_000_000)).toBe('137M');
  });
});
