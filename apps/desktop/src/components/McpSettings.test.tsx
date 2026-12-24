import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import type { McpOverview, McpServerView } from '@buro/shared-types';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { McpSettings } from './McpSettings';

const server: McpServerView = {
  id: 'equipe',
  name: 'Equipe',
  description: 'Adicionado manualmente',
  fromCatalog: false,
  source: 'https://mcp.exemplo.com/mcp',
  needsInternet: true,
  enabled: true,
  allowReads: false,
  installed: true,
  status: { state: 'failed', message: 'este servidor pede que você entre', tools: 0, needsLogin: true },
  params: [],
  secrets: [{ key: 'token', label: 'Token de acesso (opcional)', helpUrl: '', set: false }],
  login: { signedIn: false },
  tools: [],
};

const overview = (s: McpServerView): McpOverview => ({ catalog: [], catalogError: null, servers: [s] });

const signedIn: McpServerView = {
  ...server,
  status: { state: 'running', message: null, tools: 3, needsLogin: false },
  login: { signedIn: true },
};

async function show(answers: Record<string, (args?: unknown) => unknown>) {
  const { invoke } = await import('@tauri-apps/api/core');
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => answers[cmd]?.(args) ?? null);
  render(
    <QueryClientProvider client={new QueryClient()}>
      <McpSettings />
    </QueryClientProvider>,
  );
  return vi.mocked(invoke);
}

afterEach(cleanup);

describe('McpSettings', () => {
  it('signs in by the browser, and signs out', async () => {
    const invoke = await show({
      mcp_overview: () => overview(server),
      mcp_login: () => overview(signedIn),
      mcp_logout: () => overview(server),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Entrar pelo navegador' }));
    expect(invoke).toHaveBeenCalledWith('mcp_login', { id: 'equipe' });
    expect(await screen.findByText(/Você entrou pelo navegador/)).toBeInTheDocument();
    // The token is only asked for without a login.
    expect(screen.queryByPlaceholderText('Cole o token aqui')).toBeNull();

    await userEvent.click(screen.getByRole('button', { name: 'Sair' }));
    expect(invoke).toHaveBeenCalledWith('mcp_logout', { id: 'equipe' });
    expect(await screen.findByRole('button', { name: 'Entrar pelo navegador' })).toBeInTheDocument();
    expect(screen.getByPlaceholderText('Cole o token aqui')).toBeInTheDocument();
  });

  it('can give up while the browser is open, and says why it stopped', async () => {
    let stop: (e: unknown) => void = () => {};
    const invoke = await show({
      mcp_overview: () => overview(server),
      mcp_login: () => new Promise((_, reject) => (stop = reject)),
      mcp_login_cancel: () => {
        stop({ code: 'cancelled', message: 'A conexão foi cancelada.' });
        return true;
      },
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Entrar pelo navegador' }));
    expect(await screen.findByText('Esperando você entrar no navegador…')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Cancelar' }));
    expect(invoke).toHaveBeenCalledWith('mcp_login_cancel');
    expect(await screen.findByRole('alert')).toHaveTextContent('A conexão foi cancelada.');
    expect(screen.getByRole('button', { name: 'Entrar pelo navegador' })).toBeInTheDocument();
  });

  it('does not offer it for a server that has none', async () => {
    await show({ mcp_overview: () => overview({ ...server, login: null }) });
    expect(await screen.findByText('Equipe')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Entrar pelo navegador' })).toBeNull();
  });
});
