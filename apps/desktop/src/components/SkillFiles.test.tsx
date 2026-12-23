import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { SkillFileView, SkillFilesView } from '@buro/shared-types';
import { SkillFiles } from './SkillFiles';

const skill = (over: Partial<SkillFileView>): SkillFileView => ({
  id: 's1',
  name: 'publicar',
  description: 'Publica o site.',
  origin: 'project',
  folder: 'C:\\site\\.claude\\skills\\publicar',
  enabled: false,
  changed: false,
  ...over,
});

function show(list: SkillFilesView, answers: Record<string, unknown> = {}) {
  vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'list_skill_files' ? list : answers[cmd]));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SkillFiles />
    </QueryClientProvider>,
  );
}

const calls = (cmd: string) => vi.mocked(invoke).mock.calls.filter(([c]) => c === cmd);

beforeEach(() => vi.mocked(invoke).mockReset());

describe('SkillFiles', () => {
  it('enables a skill only after showing its text and where it comes from', async () => {
    show(
      { skills: [skill({})], broken: [] },
      {
        read_skill_file: { hash: 'h1', text: 'Rode o deploy.', files: ['ref/a.md'] },
        set_skill_file_enabled: { skills: [skill({ enabled: true })], broken: [] },
      },
    );
    expect(await screen.findByText('de fora')).toBeInTheDocument();
    expect(screen.queryByText('ativa')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Ativar esta skill' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Ver publicar' }));
    expect(await screen.findByText('Rode o deploy.')).toBeInTheDocument();
    expect(screen.getByText('C:\\site\\.claude\\skills\\publicar')).toBeInTheDocument();
    expect(screen.getByText(/ref\/a\.md/)).toBeInTheDocument();
    expect(calls('set_skill_file_enabled')).toHaveLength(0);
    await userEvent.click(screen.getByRole('button', { name: 'Ativar esta skill' }));
    expect(await screen.findByText('ativa')).toBeInTheDocument();
    expect(calls('set_skill_file_enabled')[0]?.[1]).toEqual({
      id: 's1',
      enabled: true,
      hash: 'h1',
      conversationId: null,
    });
  });

  it('opens an imported skill for review, still off', async () => {
    const imported = skill({ id: 's2', name: 'contratos', origin: 'imported' });
    show(
      { skills: [], broken: [] },
      {
        import_skill: { id: 's2', list: { skills: [imported], broken: [] } },
        read_skill_file: { hash: 'h2', text: 'Leia as cláusulas.', files: [] },
      },
    );
    expect(await screen.findByText('Nenhuma encontrada neste computador.')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Importar de um .zip' }));
    expect(await screen.findByText('Leia as cláusulas.')).toBeInTheDocument();
    // The description goes to the AI too, so it is part of what is approved.
    expect(screen.getByText('Publica o site.')).toBeInTheDocument();
    expect(calls('import_skill')[0]?.[1]).toEqual({ zip: true, conversationId: null });
    expect(calls('set_skill_file_enabled')).toHaveLength(0);
  });

  it('says when an enabled text changed, and why a folder cannot be used', async () => {
    show({
      skills: [skill({ changed: true })],
      broken: [{ folder: 'C:\\x\\ruim', reason: 'falta "name" no cabeçalho do SKILL.md' }],
    });
    expect(await screen.findByText(/O texto mudou depois que você ativou/)).toBeInTheDocument();
    expect(screen.getByText(/falta "name"/)).toBeInTheDocument();
    // Another program's or the project's skill is not BURO's to delete.
    expect(screen.queryByRole('button', { name: /Apagar/ })).toBeNull();
  });

  it('deletes only an imported skill, after asking', async () => {
    show(
      { skills: [skill({ origin: 'imported', enabled: true })], broken: [] },
      { delete_imported_skill: { skills: [], broken: [] } },
    );
    await userEvent.click(await screen.findByRole('button', { name: 'Apagar publicar' }));
    expect(calls('delete_imported_skill')).toHaveLength(0);
    await userEvent.click(screen.getByRole('button', { name: 'Apagar a cópia do BURO' }));
    expect(await screen.findByText('Nenhuma encontrada neste computador.')).toBeInTheDocument();
  });
});
