import { describe, expect, it, vi } from 'vitest';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { relayReach } from './Connections';

describe('relayReach', () => {
  it('says outgoing only for an internet relay', () => {
    expect(relayReach('wss://relay.example.com')).toBe('Este computador só faz conexões de saída.');
  });

  it('names the local port the home relay opened', () => {
    expect(relayReach('ws://192.168.0.10:8787')).toBe(
      'O BURO abriu a porta 8787 só na rede local deste computador para o celular se conectar.',
    );
  });
});
