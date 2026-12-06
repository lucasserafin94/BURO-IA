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
import type { ReactNode } from 'react';
import type { AppSettings, ModelsFolderView } from '@buro/shared-types';
import { ModelsFolder, RoleModelsSettings } from './ModelsFolder';

const standard: ModelsFolderView = {
  folder: 'C:\\dados\\models',
  defaultFolder: 'C:\\dados\\models',
  isDefault: true,
  available: true,
  freeBytes: 10e9,
  found: 0,
  skipped: [],
};
const show = (ui: ReactNode) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

afterEach(() => vi.mocked(invoke).mockReset());

describe('ModelsFolder', () => {
  it('chooses a folder and shows what was found and what cannot be used', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'get_models_folder') return standard;
      if (cmd === 'choose_models_folder')
        return {
          ...standard,
          folder: 'G:\\modelos',
          isDefault: false,
          found: 4,
          skipped: [{ file: 'a/b-00002-of-00002.gguf', reason: 'incompleto: 1 de 2 partes baixadas' }],
        };
      return [];
    });
    show(<ModelsFolder />);
    expect(await screen.findByText('(padrão)')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Usar a pasta padrão' })).not.toBeInTheDocument();
    await userEvent.click(await screen.findByRole('button', { name: 'Escolher pasta…' }));
    expect(await screen.findByText('G:\\modelos')).toBeInTheDocument();
    expect(screen.getByText('4 modelo(s) de outros programas em uso.')).toBeInTheDocument();
    expect(screen.getByText(/incompleto: 1 de 2 partes/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Usar a pasta padrão' })).toBeInTheDocument();
  });

  it('says when the disk is not there', async () => {
    vi.mocked(invoke).mockResolvedValue({ ...standard, isDefault: false, available: false });
    show(<ModelsFolder />);
    expect(await screen.findByText(/O disco está conectado/)).toBeInTheDocument();
  });
});

describe('RoleModelsSettings', () => {
  it('saves a model for one kind of work, offering only the ones that can do it', async () => {
    const settings = {
      autoMode: true,
      chatModel: null,
      roleModels: { vision: null, coding: null, reasoning: null, agent: null, subagent: null },
    } as unknown as AppSettings;
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'list_installed_models')
        return [
          { name: 'llamacpp:v/gguf', displayName: 'Vê', runtime: 'llamaCpp', capabilities: ['CHAT', 'VISION'] },
          { name: 'llamacpp:t/gguf', displayName: 'Só texto', runtime: 'llamaCpp', capabilities: ['CHAT'] },
        ];
      if (cmd === 'update_settings') return (args as { settings: AppSettings }).settings;
      return null;
    });
    show(<RoleModelsSettings settings={settings} />);
    const vision = await screen.findByLabelText('Modelo de Visão');
    await screen.findAllByRole('option', { name: 'Só texto' });
    expect(vision).toHaveTextContent('Vê');
    expect(vision).not.toHaveTextContent('Só texto');
    await userEvent.selectOptions(vision, 'llamacpp:v/gguf');
    expect(invoke).toHaveBeenCalledWith('update_settings', {
      settings: { ...settings, roleModels: { ...settings.roleModels, vision: 'llamacpp:v/gguf' } },
    });
  });
});
