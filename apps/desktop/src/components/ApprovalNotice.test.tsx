import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) =>
    cmd === 'list_conversations'
      ? [{ id: 'x', title: 'Relatório semanal', createdAt: '', updatedAt: '2026-11-03T10:00:00Z' }]
      : [],
  ),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApprovalNotice } from './ApprovalNotice';
import { Sidebar } from './Sidebar';
import { useChat, useUi } from '../store/ui';

function askInX() {
  useChat.getState().started('x', 'a1', 'qwen3', 'llamaCpp');
  useChat.getState().agent('x', {
    kind: 'approvalRequired',
    approvalId: 'p1',
    permission: 'filesystem.write',
    risk: 'WRITE',
    target: 'C:\\Users\\x\\nota.txt',
    summary: 'Criar nota.txt',
    canAllowConversation: true,
    origin: 'BURO',
    afterInjection: false,
  });
}

describe('a request for authorization off screen', () => {
  it('shows a notice that leads to the conversation waiting', async () => {
    useUi.setState({ activeConversationId: 'y', settingsOpen: true });
    askInX();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApprovalNotice />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('Relatório semanal')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Ver pedido' }));
    expect(useUi.getState().activeConversationId).toBe('x');
    expect(useUi.getState().settingsOpen).toBe(false);
    // Now on screen: the card in the chat is enough.
    expect(screen.queryByRole('alert')).toBeNull();
    useChat.getState().end('x');
  });

  it('marks the conversation in the sidebar', async () => {
    useUi.setState({ activeConversationId: 'y' });
    askInX();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Sidebar />
      </QueryClientProvider>,
    );
    expect(await screen.findByTitle('Aguardando sua autorização')).toBeInTheDocument();
    useChat.getState().end('x');
  });
});
