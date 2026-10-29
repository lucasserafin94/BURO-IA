import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { speedHint } from './MemorySplit';

describe('speedHint', () => {
  it('describes the GPU share honestly', () => {
    expect(speedHint(100)).toMatch(/máxima/);
    expect(speedHint(90)).toBe('Um pouco mais lento');
    expect(speedHint(70)).toBe('Mais lento');
    expect(speedHint(40)).toBe('Bem mais lento');
    expect(speedHint(10)).toMatch(/Muito lento/);
  });
});
