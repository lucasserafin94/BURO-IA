import { describe, expect, it } from 'vitest';
import { progressLabel } from './Updates';

describe('update progress', () => {
  it('says how much was downloaded and what comes next', () => {
    expect(progressLabel({ done: 50, total: 200, status: 'downloading', error: null })).toMatch(/^Baixando… 25%/);
    expect(progressLabel({ done: 1, total: null, status: 'downloading', error: null })).toMatch(/^Baixando…/);
    expect(progressLabel({ done: 0, total: null, status: 'installing', error: null })).toContain('reiniciar');
    expect(progressLabel({ done: 0, total: null, status: 'failed', error: 'assinatura' })).toBe('assinatura');
  });
});
