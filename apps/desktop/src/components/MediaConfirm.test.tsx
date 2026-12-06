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
import type { Message, MessageMeta } from '@buro/shared-types';
import { MessageItem } from './MessageItem';

const mocked = vi.mocked(invoke);
const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

type ConfirmMeta = Extract<MessageMeta, { type: 'confirmMedia' }>;
type MediaMeta = Extract<MessageMeta, { type: 'image' | 'video' }>;

const card = (patch: Partial<ConfirmMeta> = {}): Message => ({
  id: 'n1',
  conversationId: 'c1',
  role: 'notice',
  content: 'Quer que eu gere um vídeo de: **um gato pulando**?',
  status: 'complete',
  createdAt: '2026-11-07T00:00:00Z',
  execution: null,
  meta: {
    type: 'confirmMedia',
    pendingId: 'p1',
    kind: 'video',
    prompt: 'um gato pulando',
    status: 'waiting',
    ...patch,
  },
});

const media = (patch: Partial<MediaMeta> = {}): Message => ({
  id: 'a1',
  conversationId: 'c1',
  role: 'assistant',
  content: 'Geração de vídeo cancelada porque você clicou em Parar.',
  status: 'cancelled',
  createdAt: '2026-11-07T00:00:00Z',
  execution: null,
  meta: { type: 'video', status: 'cancelled', cancelReason: 'stop', userMessageId: 'u1', ...patch },
});

describe('"Quer que eu gere…?" card', () => {
  beforeEach(() => mocked.mockReset());

  it('"Gerar" runs the confirmed request', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Gerar' }));
    expect(mocked).toHaveBeenCalledWith('resolve_media_confirm', { pendingId: 'p1', choice: 'generate' });
  });

  it('"Baixar e gerar" when the model is missing', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={card({ needsDownload: { modelName: 'Wan 2.2', size: 5e9 } })} showDetails={false} />);
    expect(screen.queryByRole('button', { name: 'Gerar' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /Baixar e gerar/ }));
    expect(mocked).toHaveBeenCalledWith('resolve_media_confirm', { pendingId: 'p1', choice: 'generate' });
  });

  it('"Só responder" answers the message instead', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Só responder' }));
    expect(mocked).toHaveBeenCalledWith('resolve_media_confirm', { pendingId: 'p1', choice: 'chat' });
  });

  it('the buttons wait while the conversation is answering', () => {
    wrap(<MessageItem message={card()} showDetails={false} historyBusy />);
    expect(screen.getByRole('button', { name: 'Gerar' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Só responder' })).toBeDisabled();
  });

  it('says why a click was refused', async () => {
    mocked.mockImplementation((cmd) =>
      cmd === 'resolve_media_confirm'
        ? Promise.reject(new Error('Espere a resposta atual terminar (ou clique em Parar) e tente de novo.'))
        : Promise.resolve(null),
    );
    wrap(<MessageItem message={card()} showDetails={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Gerar' }));
    expect(await screen.findByText(/Espere a resposta atual terminar/)).toBeInTheDocument();
  });

  it('an answered card has no buttons', () => {
    wrap(<MessageItem message={card({ status: 'accepted' })} showDetails={false} />);
    expect(screen.getByText(/Ok, criando o vídeo/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Gerar' })).not.toBeInTheDocument();
    wrap(<MessageItem message={card({ status: 'answered' })} showDetails={false} />);
    expect(screen.getByText(/respondi sem gerar/)).toBeInTheDocument();
  });

  it('a card asked from the phone only offers to generate', () => {
    wrap(<MessageItem message={card({ remote: true })} showDetails={false} />);
    expect(screen.getByRole('button', { name: 'Gerar' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Só responder' })).not.toBeInTheDocument();
  });
});

describe('cancelled image or video', () => {
  beforeEach(() => mocked.mockReset());

  it('says why and answers the message on request', async () => {
    mocked.mockResolvedValue(null);
    wrap(<MessageItem message={media()} showDetails={false} />);
    expect(screen.getByText('Geração de vídeo cancelada porque você clicou em Parar.')).toBeInTheDocument();
    expect(mocked).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Responder à mensagem' }));
    expect(mocked).toHaveBeenCalledWith('answer_as_chat', { conversationId: 'c1', userMessageId: 'u1' });
  });

  it('a newer message is named as the reason', () => {
    wrap(<MessageItem message={media({ cancelReason: 'newMessage' })} showDetails={false} />);
    expect(screen.getByText('Geração de vídeo cancelada porque chegou uma nova mensagem.')).toBeInTheDocument();
  });

  it('waits while the conversation is answering', () => {
    wrap(<MessageItem message={media()} showDetails={false} historyBusy />);
    expect(screen.getByRole('button', { name: 'Responder à mensagem' })).toBeDisabled();
  });

  it('an old card without its message has no button', () => {
    wrap(<MessageItem message={media({ userMessageId: undefined, cancelReason: undefined })} showDetails={false} />);
    expect(screen.getByText('Geração de vídeo cancelada.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Responder à mensagem' })).not.toBeInTheDocument();
  });
});
