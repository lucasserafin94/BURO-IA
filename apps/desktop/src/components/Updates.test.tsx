import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { AppSettings } from '@buro/shared-types';
import { UpdateSettings } from './Updates';

// Only the fields this screen reads matter.
const settings = { checkUpdates: true, installUpdates: false } as AppSettings;

function show(s: AppSettings = settings) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <UpdateSettings settings={s} />
    </QueryClientProvider>,
  );
}

describe('UpdateSettings', () => {
  it('updates now and says when this is already the latest version', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'get_app_info') return { version: '0.4.0' };
      if (cmd === 'update_now') return { currentVersion: '0.4.0', version: null, notes: null, date: null };
      return null;
    });
    show();
    expect(await screen.findByText('0.4.0')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Atualizar agora' }));
    expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === 'update_now')).toBe(true);
    expect(await screen.findByText(/já está na versão mais nova \(0\.4\.0\)/)).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('explains when nothing has been published yet', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'update_now')
        throw { code: 'update_unpublished', message: 'Ainda não há uma versão do BURO publicada para baixar.' };
      return { version: '0.4.0' };
    });
    show();
    await userEvent.click(screen.getByRole('button', { name: 'Atualizar agora' }));
    expect(await screen.findByText(/Ainda não há uma versão do BURO publicada/)).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('installing alone needs the check at launch, and is saved', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) =>
      cmd === 'update_settings' ? (args as { settings: AppSettings }).settings : { version: '0.4.0' },
    );
    show({ ...settings, checkUpdates: false });
    expect(screen.getByLabelText('Instalar atualizações sozinho')).toBeDisabled();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) =>
      cmd === 'update_settings' ? (args as { settings: AppSettings }).settings : { version: '0.4.0' },
    );
    document.body.innerHTML = '';
    show();
    await userEvent.click(screen.getByLabelText('Instalar atualizações sozinho'));
    expect(invoke).toHaveBeenCalledWith('update_settings', { settings: { ...settings, installUpdates: true } });
    vi.mocked(invoke).mockReset();
  });
});
