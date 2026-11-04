import { afterEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { AppSettings, CloudStatus } from '@buro/shared-types';
import { CloudSettings } from './CloudSettings';

const mocked = vi.mocked(invoke);

const settings = {
  internet: 'full',
  cloud: {
    enabled: false,
    useInAuto: false,
    dailyLimitCents: 100,
    conversationLimitCents: 50,
    customUrl: null,
    pinned: [],
    imageModel: null,
  },
} as unknown as AppSettings;

function cloudStatus(hasKey: boolean): CloudStatus {
  return {
    available: false,
    reason: null,
    providers: [
      {
        id: 'openrouter',
        label: 'OpenRouter',
        hasKey,
        requiresKey: true,
        baseUrl: 'https://openrouter.ai/api/v1',
        keysUrl: 'https://openrouter.ai/keys',
        modelCount: 0,
        fetchedAt: null,
      },
    ],
    spentTodayUsd: 0,
    spentConversationUsd: 0,
    dailyLimitUsd: 1,
    conversationLimitUsd: 0.5,
  };
}

function renderIt() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <CloudSettings settings={settings} />
    </QueryClientProvider>,
  );
}

afterEach(() => mocked.mockReset());

describe('Conectar com OpenRouter', () => {
  it('waits for the browser, can cancel, and keeps manual entry', async () => {
    let fail: (e: unknown) => void = () => undefined;
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === 'cloud_status') return cloudStatus(false);
      if (cmd === 'list_cloud_models') return { available: false, reason: null, models: [] };
      if (cmd === 'openrouter_connect')
        return new Promise((_resolve, reject) => {
          fail = reject;
        });
      return null;
    });
    renderIt();
    await userEvent.click(await screen.findByRole('button', { name: 'Conectar com OpenRouter' }));
    expect(mocked).toHaveBeenCalledWith('openrouter_connect', { enableCloud: true });
    expect(await screen.findByText('Aguardando autorização no navegador…')).toBeInTheDocument();
    expect(screen.getByPlaceholderText('Ou cole uma chave da API')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Cancelar' }));
    expect(mocked).toHaveBeenCalledWith('openrouter_connect_cancel');
    fail({ code: 'cancelled', message: 'A conexão com o OpenRouter foi cancelada.' });
    expect(await screen.findByRole('button', { name: 'Conectar com OpenRouter' })).toBeInTheDocument();
    expect(screen.queryByText('A conexão com o OpenRouter foi cancelada.')).not.toBeInTheDocument();
  });

  it('shows Conectado and Desconectar once a key exists', async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === 'cloud_status') return cloudStatus(true);
      if (cmd === 'list_cloud_models') return { available: false, reason: null, models: [] };
      if (cmd === 'set_cloud_key') return cloudStatus(false);
      return null;
    });
    renderIt();
    expect(await screen.findByText('Conectado')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Conectar com OpenRouter' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Desconectar' }));
    expect(mocked).toHaveBeenCalledWith('set_cloud_key', { provider: 'openrouter', key: null });
  });

  it('shows the refusal message', async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === 'cloud_status') return cloudStatus(false);
      if (cmd === 'list_cloud_models') return { available: false, reason: null, models: [] };
      if (cmd === 'openrouter_connect')
        throw { code: 'internet_off', message: 'A internet está desligada. Ligue no botão do globo.' };
      return null;
    });
    renderIt();
    await userEvent.click(await screen.findByRole('button', { name: 'Conectar com OpenRouter' }));
    expect(await screen.findByText('A internet está desligada. Ligue no botão do globo.')).toBeInTheDocument();
  });
});
