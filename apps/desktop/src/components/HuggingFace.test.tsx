import { describe, expect, it, vi } from 'vitest';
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
import { HuggingFaceBrowser } from './HuggingFace';

const mocked = vi.mocked(invoke);

describe('HuggingFaceBrowser', () => {
  it('searches, opens a repository and shows its files with how they fit', async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === 'hf_search') return [{ id: 'unsloth/Qwen3-0.6B-GGUF', downloads: 1234, likes: 5 }];
      if (cmd === 'hf_repo_files')
        return [
          {
            path: 'Qwen3-0.6B-Q4_K_M.gguf',
            size: 400e6,
            sha256: 'a'.repeat(64),
            quantization: 'Q4_K_M',
            mmproj: false,
            fit: 'gpu',
          },
          {
            path: 'Qwen3-0.6B-BF16.gguf',
            size: 90e9,
            sha256: 'b'.repeat(64),
            quantization: 'BF16',
            mmproj: false,
            fit: 'too_big',
          },
        ];
      return null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <HuggingFaceBrowser />
      </QueryClientProvider>,
    );
    await userEvent.type(screen.getByLabelText('Buscar modelos no Hugging Face'), 'qwen{Enter}');
    expect(mocked).toHaveBeenCalledWith('hf_search', { query: 'qwen' });
    await userEvent.click(await screen.findByText('unsloth/Qwen3-0.6B-GGUF'));
    expect(await screen.findByText('Qwen3-0.6B-Q4_K_M.gguf')).toBeInTheDocument();
    expect(screen.getByText(/Cabe na placa de vídeo/)).toBeInTheDocument();
    // Too big for this PC: no install.
    const buttons = screen.getAllByRole('button', { name: 'Instalar' });
    expect(buttons[0]).toBeEnabled();
    expect(buttons[1]).toBeDisabled();
  });

  it('refreshes the installed list (and so the chat picker) after importing a .gguf', async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === 'hf_search') return [];
      if (cmd === 'import_local_gguf') return { modelId: 'custom/meu', name: 'meu.gguf' };
      return null;
    });
    const qc = new QueryClient();
    const invalidate = vi.spyOn(qc, 'invalidateQueries');
    render(
      <QueryClientProvider client={qc}>
        <HuggingFaceBrowser />
      </QueryClientProvider>,
    );
    await userEvent.click(screen.getByRole('button', { name: /Importar .gguf do PC/ }));
    expect(await screen.findByText(/foi importado/)).toBeInTheDocument();
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ['installed-models'] });
  });
});
