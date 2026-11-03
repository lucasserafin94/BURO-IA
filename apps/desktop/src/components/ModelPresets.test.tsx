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
import { ModelPresets } from './ModelPresets';

const empty = {
  temperature: null,
  instructions: null,
  sampling: { topP: null, topK: null, minP: null, repeatPenalty: null, maxTokens: null, seed: null },
};

describe('ModelPresets', () => {
  it('saves the settings typed for the chosen model', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'list_installed_models')
        return [
          { name: 'llamacpp:qwen3-8b/q4_k_m', displayName: 'Qwen3 8B', runtime: 'llamaCpp', capabilities: ['CHAT'] },
        ];
      if (cmd === 'get_model_preset') return empty;
      if (cmd === 'set_model_preset') return (args as { preset: unknown }).preset;
      return null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ModelPresets />
      </QueryClientProvider>,
    );
    const temp = await screen.findByLabelText('Temperatura');
    await userEvent.type(temp, '0.2');
    await userEvent.type(screen.getByLabelText('Instruções para este modelo'), 'Seja breve.');
    await userEvent.click(screen.getByText('Salvar ajustes'));
    expect(invoke).toHaveBeenCalledWith('set_model_preset', {
      model: 'llamacpp:qwen3-8b/q4_k_m',
      preset: { ...empty, temperature: 0.2, instructions: 'Seja breve.' },
    });
    vi.mocked(invoke).mockReset();
  });
});
