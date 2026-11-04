import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => undefined),
}));

import { documentStatusLabel } from './DocumentsBar';

describe('documentStatusLabel', () => {
  it('describes indexing, including progress', () => {
    expect(documentStatusLabel('indexing')).toBe('Indexando…');
    expect(documentStatusLabel('indexing', 2, 8)).toBe('Indexando 2/8');
  });

  it('uses Portuguese labels for the other states', () => {
    expect(documentStatusLabel('ready')).toBe('Pronto');
    expect(documentStatusLabel('waiting_model')).toBe('Aguardando modelo');
    expect(documentStatusLabel('cancelled')).toBe('Cancelado');
    expect(documentStatusLabel('error')).toBe('Erro');
  });
});
