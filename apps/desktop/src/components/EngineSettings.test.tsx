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
import type { EngineView } from '@buro/shared-types';
import { EngineSettings, progressText } from './EngineSettings';

const view: EngineView = {
  installed: true,
  tag: 'b12007',
  pinnedTag: 'b12007',
  variant: 'win-cuda13',
  previous: null,
  variants: [
    { id: 'win-cuda13', label: 'CUDA 13', help: 'NVIDIA', size: 590e6, current: true, recommended: true },
    { id: 'win-vulkan', label: 'Vulkan', help: 'qualquer placa', size: 37e6, current: false, recommended: false },
  ],
};

function show() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <EngineSettings runtime={undefined} />
    </QueryClientProvider>,
  );
}

describe('EngineSettings', () => {
  it('finds a newer engine and updates the variant in use', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'engine_status') return view;
      if (cmd === 'check_engine_update') return { current: 'b12007', latest: 'b12668', newer: true, size: 650e6 };
      if (cmd === 'install_engine') return { ...view, tag: 'b12668', previous: 'b12007 (win-cuda13)' };
      return null;
    });
    show();
    expect(await screen.findByText(/Instalado · b12007 \(CUDA 13\)/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Procurar versão nova do motor' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Atualizar o motor para b12668' }));
    expect(invoke).toHaveBeenCalledWith('install_engine', { variantId: 'win-cuda13', latest: true });
    expect(await screen.findByRole('button', { name: 'Voltar para a versão anterior' })).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('switches to another variant of the same version', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'engine_status' ? view : view));
    show();
    const trocar = await screen.findByRole('button', { name: 'Trocar' });
    expect(trocar).toBeDisabled();
    await userEvent.selectOptions(screen.getByLabelText('Tipo do motor'), 'win-vulkan');
    expect(screen.getByText(/qualquer placa · download de/)).toBeInTheDocument();
    await userEvent.click(trocar);
    expect(invoke).toHaveBeenCalledWith('install_engine', { variantId: 'win-vulkan', latest: false });
    vi.mocked(invoke).mockReset();
  });

  it('says when it is already the newest and shows download progress', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === 'check_engine_update' ? { current: 'b12668', latest: 'b12668', newer: false, size: 0 } : view,
    );
    show();
    await userEvent.click(await screen.findByRole('button', { name: 'Procurar versão nova do motor' }));
    expect(await screen.findByText(/já é o mais novo \(b12668\)/)).toBeInTheDocument();
    expect(progressText({ done: 50, total: 100 })).toMatch(/50%/);
    expect(progressText({ done: 100, total: 100 })).toMatch(/testando/);
    vi.mocked(invoke).mockReset();
  });
});
