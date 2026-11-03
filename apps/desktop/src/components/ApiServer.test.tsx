import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiServerSettings } from './ApiServer';

const off = {
  enabled: false,
  running: false,
  port: 11434,
  url: null,
  requireKey: false,
  key: null,
  error: null,
};

describe('ApiServerSettings', () => {
  it('turns the server on and shows the addresses and models', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'api_server_status') return off;
      if (cmd === 'list_installed_models')
        return [{ name: 'llamacpp:gemma3-12b/q4_k_m', runtime: 'llamaCpp', capabilities: ['CHAT'] }];
      if (cmd === 'set_api_server')
        return { ...off, ...(args as object), running: true, url: 'http://127.0.0.1:11434' };
      return null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('Desligado')).toBeInTheDocument();
    expect(await screen.findByText('gemma3-12b/q4_k_m')).toBeInTheDocument();
    await userEvent.click(screen.getByLabelText('Ligar o servidor local'));
    expect(invoke).toHaveBeenCalledWith('set_api_server', { enabled: true, port: 11434, requireKey: false });
    expect(await screen.findByText('Ligado em http://127.0.0.1:11434')).toBeInTheDocument();
    expect(screen.getByText('http://127.0.0.1:11434/v1')).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('explains when the port is taken', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === 'api_server_status'
        ? { ...off, enabled: true, error: 'A porta 11434 já está em uso (o Ollama ou o LM Studio estão abertos?).' }
        : [],
    );
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText(/já está em uso/)).toBeInTheDocument();
    expect(screen.getByText('Não iniciou')).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });
});
