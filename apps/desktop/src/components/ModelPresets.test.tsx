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
  load: { contextLength: null, gpuLayers: null, kvCache: null, flashAttention: null, chatTemplate: null },
};

const info = { maxContext: 32_768, layers: 36, templates: ['chatml', 'llama3'], warning: null as string | null };

async function mockBackend(loadInfo = info) {
  const { invoke } = await import('@tauri-apps/api/core');
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
    if (cmd === 'list_installed_models')
      return [
        { name: 'llamacpp:qwen3-8b/q4_k_m', displayName: 'Qwen3 8B', runtime: 'llamaCpp', capabilities: ['CHAT'] },
      ];
    if (cmd === 'get_model_preset') return empty;
    if (cmd === 'get_model_load_info') return loadInfo;
    if (cmd === 'set_model_preset') return (args as { preset: unknown }).preset;
    return null;
  });
  return invoke;
}

function show() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ModelPresets />
    </QueryClientProvider>,
  );
}

describe('ModelPresets', () => {
  it('saves the settings typed for the chosen model', async () => {
    const invoke = await mockBackend();
    show();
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

  it('saves the load settings and blocks an invalid context', async () => {
    const invoke = await mockBackend();
    show();
    const ctx = await screen.findByLabelText('Contexto (tokens)');
    await userEvent.type(ctx, '100');
    expect(screen.getByText(/O contexto vai de/)).toBeTruthy();
    expect((screen.getByText('Salvar ajustes') as HTMLButtonElement).disabled).toBe(true);
    await userEvent.clear(ctx);
    await userEvent.type(ctx, '16384');
    await userEvent.selectOptions(screen.getByLabelText('Camadas na placa de vídeo'), 'all');
    await userEvent.selectOptions(screen.getByLabelText('Memória do contexto'), 'q8_0');
    await userEvent.selectOptions(screen.getByLabelText('Flash attention'), 'off');
    // The 8-bit cache needs flash attention: blocked with the reason.
    expect(screen.getByText(/8 bits precisa do flash attention/)).toBeTruthy();
    expect((screen.getByText('Salvar ajustes') as HTMLButtonElement).disabled).toBe(true);
    await userEvent.selectOptions(screen.getByLabelText('Flash attention'), 'on');
    await screen.findByRole('option', { name: 'chatml' });
    await userEvent.selectOptions(screen.getByLabelText('Modelo de conversa'), 'chatml');
    await userEvent.click(screen.getByText('Salvar ajustes'));
    expect(invoke).toHaveBeenCalledWith('set_model_preset', {
      model: 'llamacpp:qwen3-8b/q4_k_m',
      preset: {
        ...empty,
        load: {
          contextLength: 16384,
          gpuLayers: 'all',
          kvCache: 'q8_0',
          flashAttention: true,
          chatTemplate: 'chatml',
        },
      },
    });
    vi.mocked(invoke).mockReset();
  });

  it('shows the memory warning of the saved load settings', async () => {
    const invoke = await mockBackend({ ...info, warning: 'provavelmente não cabem na placa de vídeo' });
    show();
    expect(await screen.findByText(/provavelmente não cabem/)).toBeTruthy();
    vi.mocked(invoke).mockReset();
  });
});
