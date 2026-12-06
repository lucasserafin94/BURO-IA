import { beforeEach, describe, expect, it, vi } from 'vitest';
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
import type { Execution, Message, RouteRecord } from '@buro/shared-types';
import { Debug } from './InfoPanel';
import { debugTurns, routeOf } from '../lib/route';
import { useChat, useUi } from '../store/ui';

const mocked = vi.mocked(invoke);

const route = (patch: Partial<RouteRecord> = {}): RouteRecord => ({
  intent: 'computerTask',
  confidence: 80,
  source: 'mcp',
  mcp: 'Banco',
  tools: [
    { name: 'mcp:banco/query', ok: true },
    { name: 'read_file', ok: false },
  ],
  arbiter: { intent: 'conversation', confidence: 60, used: false },
  routingMs: 42,
  firstTokenMs: 1250,
  ...patch,
});

const base = (id: string, role: Message['role'], content: string): Message => ({
  id,
  conversationId: 'c1',
  role,
  content,
  status: 'complete',
  createdAt: '2026-11-08T00:00:00Z',
  execution: null,
  meta: null,
});

const execution: Execution = {
  id: 'e1',
  messageId: 'a1',
  plan: { intent: 'computerTask', route: route() },
  model: 'qwen3-8b',
  runtime: 'llamaCpp',
  locality: 'LOCAL',
  promptTokens: 10,
  completionTokens: 5,
  latencyMs: 2000,
  firstTokenMs: 1250,
  error: null,
  createdAt: '2026-11-08T00:00:00Z',
  costUsd: null,
};

const answer: Message = { ...base('a1', 'assistant', 'Há 12 tabelas.'), execution };

const clock: Message = {
  ...base('n1', 'notice', 'Hoje é domingo.'),
  meta: {
    type: 'route',
    route: { intent: 'conversation', confidence: 100, source: 'shortcut', shortcut: 'clock', tools: [], routingMs: 1 },
  },
};

const conversation = [
  base('u1', 'user', 'Quantas tabelas tem o banco?'),
  answer,
  base('u2', 'user', 'Que dia é hoje?'),
  clock,
];

describe('routeOf / debugTurns', () => {
  it('reads the route from the plan or from a shortcut notice, newest first', () => {
    expect(routeOf(answer)?.source).toBe('mcp');
    expect(routeOf(clock)?.shortcut).toBe('clock');
    // An old answer (plan with no route) and a plain notice have none.
    expect(routeOf({ ...answer, execution: { ...execution, plan: { intent: 'conversation' } } })).toBeNull();
    expect(routeOf(base('n2', 'notice', 'aviso'))).toBeNull();
    const turns = debugTurns(conversation);
    expect(turns.map((t) => t.message.id)).toEqual(['n1', 'a1']);
    expect(turns[0]?.question).toBe('Que dia é hoje?');
    expect(debugTurns(conversation, 1)).toHaveLength(1);
  });
});

describe('Depuração panel', () => {
  beforeEach(() => {
    mocked.mockReset();
    mocked.mockImplementation((cmd: string) => Promise.resolve(cmd === 'get_messages' ? conversation : null));
    useUi.setState({ activeConversationId: 'c1' });
    useChat.setState({ streams: {} });
  });

  it('lists the last turns and opens one with intent, source, tools and timings', async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Debug />
      </QueryClientProvider>,
    );
    await userEvent.click(screen.getByRole('button', { name: /Depuração/ }));
    expect(await screen.findByText(/Conversa · Atalho \(regra, sem modelo\) · 100%/)).toBeTruthy();
    const mcp = screen.getByText(/Tarefa no computador · Servidor MCP · 80%/);
    await userEvent.click(mcp);
    expect(screen.getByText('Banco')).toBeTruthy();
    expect(screen.getByText(/✓ mcp:banco\/query/)).toBeTruthy();
    expect(screen.getByText(/✗ read_file/)).toBeTruthy();
    expect(screen.getByText(/\(não mudou a rota\)/)).toBeTruthy();
    expect(screen.getByText('roteamento 42 ms · primeiro token 1,3 s')).toBeTruthy();
  });

  it('shows the running turn live from the Started plan', async () => {
    useChat
      .getState()
      .started('c1', 'live1', 'qwen3-8b', 'llamaCpp', null, route({ source: 'tool-path', intent: 'conversation' }));
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Debug />
      </QueryClientProvider>,
    );
    await userEvent.click(screen.getByRole('button', { name: /Depuração/ }));
    expect(await screen.findByText('agora')).toBeTruthy();
    expect(screen.getAllByText(/Modelo com ferramentas/).length).toBeGreaterThan(0);
  });
});
