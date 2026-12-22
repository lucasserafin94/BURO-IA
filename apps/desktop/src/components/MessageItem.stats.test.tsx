import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => []),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ComponentProps } from 'react';
import type { Execution, Message } from '@buro/shared-types';
import { api } from '../lib/ipc';
import { CONTINUE_TEXT } from '../lib/chat';
import { useChat, useUi } from '../store/ui';
import { MessageItem } from './MessageItem';

const execution: Execution = {
  id: 'e1',
  messageId: 'm1',
  plan: { intent: 'conversation', stopReason: 'length' },
  model: 'llamacpp:gemma/q4',
  runtime: 'llamaCpp',
  locality: 'LOCAL',
  promptTokens: 4000,
  completionTokens: 100,
  latencyMs: 12_000,
  firstTokenMs: 2_000,
  error: null,
  createdAt: '',
  costUsd: null,
};

const answer = (over: Partial<Execution> = {}, content = 'Era uma vez'): Message => ({
  id: 'm1',
  conversationId: 'c1',
  role: 'assistant',
  content,
  status: 'complete',
  createdAt: '2026-10-28T00:00:00Z',
  execution: { ...execution, ...over },
  meta: null,
});

const show = (props: Partial<ComponentProps<typeof MessageItem>> & { message: Message }) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MessageItem showDetails={false} onRegenerate={() => {}} {...props} />
    </QueryClientProvider>,
  );

const CUT = /A resposta foi cortada pelo limite de tamanho/;

describe('an answer cut by the size limit', () => {
  const send = vi.spyOn(api, 'sendMessage');
  beforeEach(() => {
    send.mockReset();
    send.mockResolvedValue(null);
    useUi.setState({ modelOverride: null });
  });

  it('says so and "Continuar" asks the same model for the rest', async () => {
    show({ message: answer() });
    expect(screen.getByText(CUT)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Continuar' }));
    expect(send).toHaveBeenCalledOnce();
    expect(send.mock.calls[0]?.slice(0, 3)).toEqual(['c1', CONTINUE_TEXT, 'llamacpp:gemma/q4']);
  });

  it('continues with the picked model, and never picks a cloud one alone', async () => {
    useUi.setState({ modelOverride: 'llamacpp:outro/q4' });
    const { unmount } = show({ message: answer() });
    await userEvent.click(screen.getByRole('button', { name: 'Continuar' }));
    expect(send.mock.calls[0]?.[2]).toBe('llamacpp:outro/q4');
    unmount();
    useUi.setState({ modelOverride: null });
    show({ message: answer({ model: 'cloud:openai/gpt', locality: 'CLOUD' }) });
    await userEvent.click(screen.getByRole('button', { name: 'Continuar' }));
    expect(send.mock.calls[1]?.[2]).toBeNull();
  });

  it('waits while the conversation answers', () => {
    show({ message: answer(), historyBusy: true });
    expect(screen.getByRole('button', { name: 'Continuar' })).toBeDisabled();
  });

  it('has no button where there is nothing to continue', () => {
    const { unmount } = show({ message: answer(), onRegenerate: undefined });
    expect(screen.getByText(CUT)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Continuar' })).not.toBeInTheDocument();
    unmount();
    show({ message: answer({}, '<think>penso, penso') });
    expect(screen.getByText(CUT)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Continuar' })).not.toBeInTheDocument();
  });

  it('a finished or stopped answer says nothing of the kind', () => {
    const { unmount } = show({ message: answer({ plan: { intent: 'conversation' } }) });
    expect(screen.queryByText(CUT)).not.toBeInTheDocument();
    unmount();
    show({ message: { ...answer(), status: 'cancelled' } });
    expect(screen.queryByText(CUT)).not.toBeInTheDocument();
  });
});

describe('details of an answer', () => {
  it('shows the generation speed, not tokens over the whole wait', () => {
    show({ message: answer({}, 'Era uma vez '.repeat(30)), showDetails: true });
    expect(screen.getByText('10 tokens/s')).toBeInTheDocument();
  });

  it('shows no speed when it was not measured', () => {
    show({ message: answer({ firstTokenMs: null }, 'Era uma vez '.repeat(30)), showDetails: true });
    expect(screen.queryByText('Velocidade')).not.toBeInTheDocument();
  });
});

it('shows how much of the conversation was read', () => {
  const chat = useChat.getState();
  chat.begin('c1', 'oi');
  chat.started('c1', 'm1', 'llamacpp:gemma/q4', 'llamaCpp', null, null);
  chat.progress('c1', 'Lendo a conversa', null, null);
  chat.progress('c1', 'Lendo a conversa', 42, 100);
  show({
    message: { ...answer(), status: 'streaming', execution: null },
    streaming: true,
    liveText: '',
    stream: useChat.getState().streams.c1,
  });
  expect(screen.getByRole('status')).toHaveTextContent('Lendo a conversa42%');
  chat.end('c1');
});

it('a source asks before opening', async () => {
  const open = vi.spyOn(api, 'openExternalUrl').mockResolvedValue(null);
  show({
    message: {
      ...answer({ plan: null }),
      meta: {
        type: 'answer',
        web: true,
        query: 'gato',
        sources: [{ index: 1, title: 'Gato', url: 'https://www.exemplo.com/gato', provider: 'wikipedia' }],
        searchErrors: [],
      },
    },
  });
  expect(screen.getByText('exemplo.com')).toBeInTheDocument();
  await userEvent.click(screen.getByRole('link', { name: 'Gato' }));
  expect(open).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole('button', { name: 'Abrir no navegador' }));
  expect(open).toHaveBeenCalledWith('https://www.exemplo.com/gato');
  open.mockRestore();
});
