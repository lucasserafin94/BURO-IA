import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import type { Conversation } from '@buro/shared-types';

vi.mock('../lib/chat', async (original) => ({
  ...(await original<typeof import('../lib/chat')>()),
  sendChat: vi.fn(async () => {}),
}));

import { api } from '../lib/ipc';
import { sendChat } from '../lib/chat';
import { useUi } from '../store/ui';
import { BranchDialog, conversationFamily } from './BranchDialog';

const main: Conversation = { id: 'main', title: 'Projeto', createdAt: '', updatedAt: '' };
const first: Conversation = { ...main, id: 'first', title: 'Revisão', parentId: main.id };
const second: Conversation = { ...main, id: 'second', title: 'Implementação', parentId: main.id };

it('submits separate tasks with the branch models after the principal proposes them', async () => {
  const plan = vi.spyOn(api, 'planBranchTasks').mockResolvedValue(['Revise a entrada', 'Implemente a saída']);
  const fork = vi.spyOn(api, 'forkConversation').mockResolvedValueOnce(first).mockResolvedValueOnce(second);
  const local = vi.spyOn(api, 'listInstalledModels').mockResolvedValue(
    ['llamacpp:principal', 'llamacpp:auxiliar'].map((name) => ({
      name,
      runtime: 'llamaCpp',
      size: 0,
      displayName: name,
      modelId: null,
      description: null,
      capabilities: ['CHAT'],
      quantization: null,
      parameterSize: null,
      curated: false,
      linked: false,
    })),
  );
  const cloud = vi.spyOn(api, 'listCloudModels').mockResolvedValue({ available: false, reason: null, models: [] });
  const user = userEvent.setup();
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  try {
    const view = (sourceBusy: boolean) => (
      <QueryClientProvider client={qc}>
        <BranchDialog
          conversation={main}
          family={[main]}
          anchor="anchor"
          model="llamacpp:principal"
          localOnly={false}
          sourceBusy={sourceBusy}
          onClose={() => {}}
        />
      </QueryClientProvider>
    );
    const { rerender } = render(view(false));
    await user.click(screen.getByRole('button', { name: 'Adicionar ramo' }));
    await user.type(screen.getByLabelText('Objetivo para dividir entre os ramos'), 'Melhorar a função');
    await user.click(screen.getByRole('button', { name: 'Dividir com o modelo principal' }));
    await waitFor(() => expect(screen.getByLabelText('Tarefa do ramo 2')).toHaveValue('Implemente a saída'));
    expect(plan).toHaveBeenCalledWith('main', 'anchor', 'llamacpp:principal', 'Melhorar a função', 2);
    expect(sendChat).not.toHaveBeenCalled();
    await user.selectOptions(screen.getByLabelText('Agente do ramo 2'), 'code');
    await user.selectOptions(screen.getByLabelText('Modelo do ramo 2'), 'llamacpp:auxiliar');
    rerender(view(true));
    await user.click(screen.getByRole('button', { name: 'Criar ramificações' }));
    await waitFor(() => expect(sendChat).toHaveBeenCalledTimes(2));
    expect(fork.mock.calls.map((args) => args.slice(0, 2))).toEqual([
      ['main', 'anchor'],
      ['main', 'anchor'],
    ]);
    expect(sendChat).toHaveBeenCalledWith(qc, 'first', 'Revise a entrada', 'llamacpp:principal', [], false, 'auto');
    expect(sendChat).toHaveBeenCalledWith(qc, 'second', 'Implemente a saída', 'llamacpp:auxiliar', [], false, 'code');
    const secondLink = screen.getAllByRole('button', { name: 'Abrir conversa' }).at(-1);
    if (!secondLink) throw new Error('ramo criado não apareceu');
    await user.click(secondLink);
    expect(useUi.getState().activeConversationId).toBe('second');
  } finally {
    plan.mockRestore();
    fork.mockRestore();
    local.mockRestore();
    cloud.mockRestore();
    useUi.setState({ activeConversationId: null });
  }
});

it('finds the same principal and related chats from a nested branch', () => {
  const nested: Conversation = { ...second, id: 'nested', parentId: first.id };
  expect(conversationFamily(nested, [nested, second, first, main]).map((c) => c.id)).toEqual([
    'main',
    'nested',
    'second',
    'first',
  ]);
});
