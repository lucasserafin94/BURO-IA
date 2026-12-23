import { beforeEach, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import type { Message } from '@buro/shared-types';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
const draws = vi.hoisted((): Record<string, number> => ({}));
vi.mock('./MessageItem', () => ({
  MessageItem: ({ message, liveText }: { message: Message; liveText?: string }) => {
    draws[message.id] = (draws[message.id] ?? 0) + 1;
    return <div>{liveText ?? message.content}</div>;
  },
}));
// Not memoised: it is drawn as often as the chat around the messages.
vi.mock('./Composer', () => ({
  stage: () => true,
  Composer: () => {
    draws.composer = (draws.composer ?? 0) + 1;
    return null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { qk } from '../lib/chat';
import { useChat, useUi } from '../store/ui';
import { ChatView } from './ChatView';

const message = (id: string, role: Message['role'], content: string, status: Message['status'] = 'complete') =>
  ({
    id,
    conversationId: 'a',
    role,
    content,
    status,
    createdAt: '2026-12-01T10:00:00Z',
    execution: null,
    meta: null,
  }) as Message;

const list = [
  message('u1', 'user', 'pergunta'),
  message('a1', 'assistant', 'resposta antiga'),
  message('u2', 'user', 'outra'),
  message('a2', 'assistant', '', 'streaming'),
];
const host: Record<string, unknown> = {
  get_settings: { internet: 'off', agentPermissions: 'ask', autoMode: true, chatModel: null },
  list_conversations: [{ id: 'a', title: 'Conversa', createdAt: '', updatedAt: '' }],
  get_messages: list,
  get_team: { members: [], candidates: [], localOnly: false },
  list_downloads: [],
  list_installed_models: [],
  list_project_changes: [],
};

beforeEach(() => {
  vi.mocked(invoke).mockImplementation(async (cmd: string) => host[cmd] ?? null);
  useUi.setState({ activeConversationId: 'a' });
  useChat.setState({ streams: {} });
});

it('a piece of an answer draws only that answer, and its end is said once', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ChatView />
    </QueryClientProvider>,
  );
  expect(await screen.findByText('resposta antiga')).toBeInTheDocument();
  act(() => {
    useChat.getState().begin('a', 'outra');
    useChat.getState().started('a', 'a2', 'llamacpp:qwen/q4', 'llamaCpp');
  });
  await waitFor(() => expect(client.isFetching()).toBe(0));
  await act(async () => {});

  const before = { ...draws };
  for (let i = 0; i < 20; i++) act(() => useChat.getState().delta('a', 'x'));
  expect(screen.getByText('x'.repeat(20))).toBeInTheDocument();
  expect(draws).toEqual({ ...before, a2: (before.a2 ?? 0) + 20 });
  expect(screen.queryByText('Resposta concluída')).toBeNull();

  act(() => {
    client.setQueryData(qk.messages('a'), [...list.slice(0, 3), message('a2', 'assistant', 'nova')]);
    useChat.getState().end('a');
  });
  const said = await screen.findByText('Resposta concluída');
  expect(said).toHaveAttribute('role', 'status');
});
