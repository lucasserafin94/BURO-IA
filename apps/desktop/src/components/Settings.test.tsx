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
import type { InstalledModelView } from '@buro/shared-types';
import { InstalledList } from './Settings';

const mocked = vi.mocked(invoke);

const qwen: InstalledModelView = {
  name: 'qwen3-14b-q4_k_m',
  runtime: 'llamaCpp',
  size: 9e9,
  displayName: 'Qwen3 14B',
  modelId: 'qwen3-14b',
  description: null,
  capabilities: ['CHAT'],
  quantization: 'Q4_K_M',
  parameterSize: '14B',
  curated: true,
  linked: false,
};

describe('InstalledList', () => {
  it('removes a llama.cpp model after the confirmation', async () => {
    mocked.mockImplementation(async (cmd: string) => (cmd === 'list_installed_models' ? [qwen] : null));
    render(
      <QueryClientProvider client={new QueryClient()}>
        <InstalledList />
      </QueryClientProvider>,
    );
    const remove = await screen.findByRole('button', { name: /Remover/ });
    expect(remove).toBeEnabled();
    await userEvent.click(remove);
    await userEvent.click(screen.getByRole('button', { name: 'Remover' }));
    expect(mocked).toHaveBeenCalledWith('delete_model', { runtime: 'llamaCpp', name: 'qwen3-14b-q4_k_m' });
  });
});
