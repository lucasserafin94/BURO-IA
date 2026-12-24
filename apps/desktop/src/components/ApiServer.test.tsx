import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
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
  lan: false,
  lanUrls: [] as string[],
  manage: false,
  parallel: 1,
  cli: null as string | null,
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
    expect((await screen.findAllByText('gemma3-12b/q4_k_m')).length).toBeGreaterThan(0);
    await userEvent.click(screen.getByLabelText('Ligar o servidor local'));
    expect(invoke).toHaveBeenCalledWith('set_api_server', { enabled: true, port: 11434, requireKey: false });
    expect(await screen.findByText('Ligado em http://127.0.0.1:11434')).toBeInTheDocument();
    expect(screen.getByText('http://127.0.0.1:11434/v1')).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('changes how many answers run at the same time', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'api_server_status') return off;
      if (cmd === 'set_api_server_parallel') return { ...off, ...(args as object) };
      return cmd === 'list_installed_models' ? [] : null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    const choice = screen.getByLabelText('Respostas ao mesmo tempo');
    await waitFor(() => expect(choice).toBeEnabled());
    expect(choice).toHaveValue('1');
    await userEvent.selectOptions(choice, '3');
    expect(invoke).toHaveBeenCalledWith('set_api_server_parallel', { parallel: 3 });
    await waitFor(() => expect(choice).toHaveValue('3'));
    vi.mocked(invoke).mockReset();
  });

  it('opens Claude Code, Codex and OpenCode on a local model', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const on = { ...off, enabled: true, running: true, url: 'http://127.0.0.1:11434' };
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'api_server_status') return on;
      if (cmd === 'list_installed_models')
        return [{ name: 'llamacpp:qwen3-coder/q4_k_m', runtime: 'llamaCpp', capabilities: ['CHAT'] }];
      if (cmd === 'list_coding_tools')
        return [
          {
            tool: 'claudeCode',
            label: 'Claude Code',
            installed: false,
            installCommand: 'npm install -g @anthropic-ai/claude-code',
          },
          { tool: 'codex', label: 'Codex', installed: true, installCommand: 'npm install -g @openai/codex' },
        ];
      if (cmd === 'launch_coding_tool') return true;
      return null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    // What is not installed shows how to install it, not a button.
    expect(await screen.findByText('npm install -g @anthropic-ai/claude-code')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: 'Abrir numa pasta…' })).toHaveLength(1);
    expect(screen.queryByText(/ainda não funciona/)).not.toBeInTheDocument();
    await screen.findByRole('option', { name: 'qwen3-coder/q4_k_m' });
    await userEvent.click(screen.getByRole('button', { name: 'Abrir numa pasta…' }));
    expect(invoke).toHaveBeenCalledWith('launch_coding_tool', { tool: 'codex', model: 'qwen3-coder/q4_k_m' });
    expect(await screen.findByText(/Codex aberto num terminal/)).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('lets other programs install and delete models only when turned on', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'api_server_status') return off;
      if (cmd === 'set_api_server_manage') return { ...off, manage: true, cli: '& "C:\\BURO AI\\buro.exe"' };
      return [];
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    await screen.findByText('Desligado');
    const box = screen.getByLabelText('Permitir instalar e apagar modelos');
    expect(box).not.toBeChecked();
    // Not installed next to the app: no command is shown.
    expect(screen.queryByText('Comando buro no terminal')).toBeNull();
    await userEvent.click(box);
    expect(invoke).toHaveBeenCalledWith('set_api_server_manage', { enabled: true });
    await waitFor(() => expect(box).toBeChecked());
    expect(screen.getByText('& "C:\\BURO AI\\buro.exe" --help')).toBeInTheDocument();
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

  it('opens to the local network with the key and shows the LAN addresses', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const on = { ...off, enabled: true, running: true, url: 'http://127.0.0.1:11434' };
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'api_server_status') return on;
      if (cmd === 'set_api_server_lan')
        return {
          ...on,
          lan: true,
          requireKey: true,
          key: 'buro-abc',
          lanUrls: ['http://192.168.0.10:11434', 'http://meu-pc:11434'],
        };
      return [];
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiServerSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText(/Só este computador acessa/)).toBeInTheDocument();
    await userEvent.click(screen.getByLabelText('Permitir acesso na rede local'));
    expect(invoke).toHaveBeenCalledWith('set_api_server_lan', { enabled: true });
    expect(await screen.findByText('http://192.168.0.10:11434')).toBeInTheDocument();
    expect(screen.getByText('http://meu-pc:11434')).toBeInTheDocument();
    expect(screen.getByText('buro-abc')).toBeInTheDocument();
    expect(screen.getByText(/aparelhos da sua rede local/)).toBeInTheDocument();
    // The key cannot be turned off while the network can reach the server.
    expect(screen.getByLabelText(/Exigir chave/)).toBeDisabled();
    vi.mocked(invoke).mockReset();
  });
});
