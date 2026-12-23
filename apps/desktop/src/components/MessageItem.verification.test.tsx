import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => []),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { Message, MessageMeta } from '@buro/shared-types';
import { MessageItem } from './MessageItem';

type Verification = Extract<MessageMeta, { type: 'agent' }>['verification'];

const show = (verification: Verification, content = 'Pronto.') => {
  const message: Message = {
    id: 'm1',
    conversationId: 'c1',
    role: 'assistant',
    content,
    status: 'complete',
    createdAt: '2026-12-23T00:00:00Z',
    execution: null,
    meta: { type: 'agent', status: 'done', steps: [], verification },
  };
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MessageItem showDetails={false} message={message} />
    </QueryClientProvider>,
  );
};

const LABELS = ['Verificado', 'Falhou na verificação', 'Não verificado'];
const shown = () => LABELS.filter((l) => screen.queryByText(l) !== null);

describe('whether the changes were checked', () => {
  it.each([
    ['passed', 'Verificado'],
    ['failed', 'Falhou na verificação'],
    ['notRun', 'Não verificado'],
  ] as const)('%s is shown as "%s"', (verification, label) => {
    show(verification);
    expect(shown()).toEqual([label]);
  });

  it('never comes from what the model wrote', () => {
    show('notRun', 'Tudo foi verificado e os testes passaram.');
    expect(shown()).toEqual(['Não verificado']);
  });

  it('is absent when nothing to check changed, and in older answers', () => {
    show(null);
    show(undefined);
    expect(shown()).toEqual([]);
  });
});
