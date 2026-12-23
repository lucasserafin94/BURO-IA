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
import type { ReactElement } from 'react';
import type { Message } from '@buro/shared-types';
import { MessageItem } from './MessageItem';

const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

const msg = (role: Message['role'], content: string, status: Message['status'] = 'complete'): Message => ({
  id: `${role}-1`,
  conversationId: 'c1',
  role,
  content,
  status,
  createdAt: '2026-10-28T00:00:00Z',
  execution: null,
  meta: null,
});

describe('MessageItem history actions', () => {
  it('edits a message of yours and sends the new text', async () => {
    const onEdit = vi.fn();
    wrap(<MessageItem message={msg('user', 'antes')} showDetails={false} onEdit={onEdit} onFork={() => {}} />);
    await userEvent.click(screen.getByRole('button', { name: /Editar/ }));
    const box = screen.getByLabelText('Editar mensagem');
    expect(screen.getByText('O texto de agora e as respostas ficam guardados em outra versão.')).toBeInTheDocument();
    await userEvent.clear(box);
    await userEvent.type(box, 'depois');
    await userEvent.click(screen.getByRole('button', { name: 'Enviar' }));
    expect(onEdit).toHaveBeenCalledWith('depois');
    expect(screen.queryByLabelText('Editar mensagem')).not.toBeInTheDocument();
  });

  it('shows what was heard in an audio attachment', async () => {
    const m: Message = {
      ...msg('user', 'Resuma'),
      meta: {
        type: 'attachments',
        items: [
          { id: 'a1', name: 'reuniao.m4a', kind: 'audio', size: 10, transcript: 'Falamos do Claude Code.' },
          { id: 'a2', name: 'nota.txt', kind: 'text', size: 5 },
        ],
      },
    };
    wrap(<MessageItem message={m} showDetails={false} />);
    await userEvent.click(screen.getByText('O que ouvi em reuniao.m4a'));
    expect(screen.getByText('Falamos do Claude Code.')).toBeVisible();
    expect(screen.queryByText(/O que ouvi em nota.txt/)).not.toBeInTheDocument();
  });

  it('warns that tasks and memories made after the message stay', async () => {
    wrap(<MessageItem message={msg('user', 'antes')} showDetails={false} onEdit={() => {}} editKeepsEffects />);
    await userEvent.click(screen.getByRole('button', { name: /Editar/ }));
    expect(
      screen.getByText(/Lembretes, tarefas e memórias criados depois desta mensagem continuam salvos/),
    ).toBeInTheDocument();
  });

  it('a request card copied into a branch has no buttons', () => {
    const card: Message = {
      ...msg('notice', 'Este modelo não cabe na placa de vídeo. Usar a RAM também?'),
      meta: {
        type: 'memorySplit',
        pendingId: '',
        model: 'llamacpp:big/q4',
        neededBytes: 1,
        vramBytes: 1,
        ramAvailable: 1,
        suggestedPercent: 50,
        status: 'branched',
      },
    };
    wrap(<MessageItem message={card} showDetails={false} />);
    expect(screen.getByText(/Este pedido ficou na conversa original/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Usar RAM/ })).not.toBeInTheDocument();
  });

  it('cancelling an edit sends nothing and an empty text cannot be sent', async () => {
    const onEdit = vi.fn();
    wrap(<MessageItem message={msg('user', 'antes')} showDetails={false} onEdit={onEdit} />);
    await userEvent.click(screen.getByRole('button', { name: /Editar/ }));
    await userEvent.clear(screen.getByLabelText('Editar mensagem'));
    expect(screen.getByRole('button', { name: 'Enviar' })).toBeDisabled();
    await userEvent.click(screen.getByRole('button', { name: 'Cancelar' }));
    expect(onEdit).not.toHaveBeenCalled();
    expect(screen.getByText('antes')).toBeInTheDocument();
  });

  it('regenerates and forks an answer, also a failed one', async () => {
    const onRegenerate = vi.fn();
    const onFork = vi.fn();
    const { rerender } = wrap(
      <MessageItem message={msg('assistant', 'Oi!')} showDetails={false} onRegenerate={onRegenerate} onFork={onFork} />,
    );
    await userEvent.click(screen.getByRole('button', { name: /Regenerar/ }));
    await userEvent.click(screen.getByRole('button', { name: /Ramificar daqui/ }));
    expect(onRegenerate).toHaveBeenCalledTimes(1);
    expect(onFork).toHaveBeenCalledTimes(1);
    rerender(
      <QueryClientProvider client={new QueryClient()}>
        <MessageItem message={msg('assistant', '', 'error')} showDetails={false} onRegenerate={onRegenerate} />
      </QueryClientProvider>,
    );
    await userEvent.click(screen.getByRole('button', { name: /Regenerar/ }));
    expect(onRegenerate).toHaveBeenCalledTimes(2);
  });

  it('waits while the conversation answers and hides actions without handlers', () => {
    const { rerender } = wrap(
      <MessageItem message={msg('assistant', 'Oi!')} showDetails={false} historyBusy onRegenerate={() => {}} />,
    );
    expect(screen.getByRole('button', { name: /Regenerar/ })).toBeDisabled();
    rerender(
      <QueryClientProvider client={new QueryClient()}>
        <MessageItem message={msg('assistant', 'Oi!')} showDetails={false} />
      </QueryClientProvider>,
    );
    expect(screen.queryByRole('button', { name: /Regenerar/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Ramificar/ })).not.toBeInTheDocument();
  });
});
