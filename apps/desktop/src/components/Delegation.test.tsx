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
import type { ReactElement } from 'react';
import type { AgentDelegation, Message, MessageMeta } from '@buro/shared-types';
import { MessageItem } from './MessageItem';
import { stepKind } from './ActivityPanel';

const mocked = vi.mocked(invoke);
const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

type CardMeta = Extract<MessageMeta, { type: 'delegateLocal' }>;

const card = (patch: Partial<CardMeta> = {}, installed = true): Message => ({
  id: 'n1',
  conversationId: 'c1',
  role: 'notice',
  content: 'O **Qwen3 8B** pode fazer o trabalho: economiza tokens da nuvem.',
  status: 'complete',
  createdAt: '2026-11-04T00:00:00Z',
  execution: null,
  meta: {
    type: 'delegateLocal',
    pendingId: 'p1',
    status: 'waiting',
    executor: { ref: 'llamacpp:qwen3-8b/q4', name: 'Qwen3 8B', modelId: 'qwen3-8b', installed, downloadSize: 5e9 },
    reviewer: { ref: 'cloud:openrouter/x', name: 'Claude Sonnet' },
    explicit: false,
    ...patch,
  },
});

const answer = (d: Partial<AgentDelegation>): Message => ({
  id: 'a1',
  conversationId: 'c1',
  role: 'assistant',
  content: 'Organizei a pasta.',
  status: 'complete',
  createdAt: '2026-11-04T00:00:00Z',
  execution: null,
  meta: {
    type: 'agent',
    status: 'done',
    steps: [],
    delegation: {
      executor: 'Qwen3 8B',
      executorRef: 'llamacpp:qwen3-8b/q4',
      reviewer: 'Claude Sonnet',
      reviewerRef: 'cloud:openrouter/x',
      verdict: 'approved',
      rounds: 1,
      localTokens: 1200,
      cloudTokens: 300,
      problems: [],
      userMessageId: 'u1',
      ...d,
    },
  },
});

describe('"Rodar no modelo local?" card', () => {
  beforeEach(() => mocked.mockReset());

  it('runs the parked request on the local model', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Rodar no Qwen3 8B' }));
    expect(mocked).toHaveBeenCalledWith('resolve_delegate_local', {
      pendingId: 'p1',
      choice: 'local',
      remember: false,
    });
  });

  it('uses the cloud and remembers the choice', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByLabelText('Lembrar minha escolha'));
    await userEvent.click(screen.getByRole('button', { name: 'Usar a nuvem' }));
    expect(mocked).toHaveBeenCalledWith('resolve_delegate_local', {
      pendingId: 'p1',
      choice: 'cloud',
      remember: true,
    });
  });

  it('offers to download a model that is not installed', () => {
    wrap(<MessageItem message={card({}, false)} showDetails={false} />);
    expect(screen.getByRole('button', { name: /Baixar Qwen3 8B \(.+\) e rodar/ })).toBeInTheDocument();
  });

  it('says why a click was refused (another answer streaming)', async () => {
    mocked.mockImplementation((cmd) =>
      cmd === 'resolve_delegate_local'
        ? Promise.reject(new Error('Espere a resposta atual terminar.'))
        : Promise.resolve(null),
    );
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Rodar no Qwen3 8B' }));
    expect(await screen.findByText('Espere a resposta atual terminar.')).toBeInTheDocument();
  });

  it('an answered card has no buttons', () => {
    wrap(<MessageItem message={card({ status: 'resumed' })} showDetails={false} />);
    expect(screen.getByText(/Rodando no Qwen3 8B; o Claude Sonnet confere no fim/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Rodar/ })).not.toBeInTheDocument();
    wrap(<MessageItem message={card({ status: 'branched', pendingId: '' })} showDetails={false} />);
    expect(screen.getByText(/ficou na conversa original/)).toBeInTheDocument();
  });
});

describe('delegation badge', () => {
  beforeEach(() => mocked.mockReset());

  it('shows who did the work and the verdict', () => {
    wrap(<MessageItem message={answer({})} showDetails={false} />);
    expect(screen.getByText(/Feito no Qwen3 8B · conferido por Claude Sonnet/)).toBeInTheDocument();
    expect(screen.getByText('aprovado')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Refazer na nuvem' })).not.toBeInTheDocument();
  });

  it('a fixed or unchecked answer says so', () => {
    wrap(<MessageItem message={answer({ verdict: 'fixed', rounds: 2 })} showDetails={false} />);
    expect(screen.getByText('corrigido e aprovado')).toBeInTheDocument();
    expect(screen.getByText(/2 tentativas/)).toBeInTheDocument();
    wrap(
      <MessageItem
        message={answer({ verdict: 'unchecked', note: 'A conferência foi pulada: o limite de gasto.' })}
        showDetails={false}
      />,
    );
    expect(screen.getByText('não conferido')).toBeInTheDocument();
    expect(screen.getByText(/limite de gasto/)).toBeInTheDocument();
  });

  it('a rejected answer lists the problems and redoes in the cloud', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={answer({ verdict: 'rejected', problems: ['Faltou o arquivo'] })} showDetails={false} />);
    expect(screen.getByText('reprovado')).toBeInTheDocument();
    expect(screen.getByText('Faltou o arquivo')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Refazer na nuvem' }));
    expect(mocked).toHaveBeenCalledWith('redo_agent_in_cloud', { conversationId: 'c1', messageId: 'a1' });
    expect(await screen.findByText('Refazendo com o Claude Sonnet.')).toBeInTheDocument();
  });

  it('a local failure is not shown as checked by the cloud', () => {
    wrap(
      <MessageItem
        message={answer({
          verdict: 'failed',
          problems: ['O modelo local parou com um erro: sem memória'],
          note: 'O modelo local falhou; nada foi conferido.',
        })}
        showDetails={false}
      />,
    );
    expect(screen.getByText(/O Qwen3 8B falhou/)).toBeInTheDocument();
    expect(screen.queryByText(/conferido por/)).not.toBeInTheDocument();
    expect(screen.queryByText('reprovado')).not.toBeInTheDocument();
    expect(screen.getByText('não conferido')).toBeInTheDocument();
    expect(screen.getByText(/sem memória/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Refazer na nuvem' })).toBeInTheDocument();
  });

  it('the activity panel names the phases', () => {
    expect(stepKind('delegate_local').label).toBe('Modelo local');
    expect(stepKind('delegate_review').label).toBe('Conferência');
  });
});
