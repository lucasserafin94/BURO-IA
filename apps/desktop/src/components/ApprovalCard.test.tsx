import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => []),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { Message } from '@buro/shared-types';
import { MessageItem } from './MessageItem';
import { useChat } from '../store/ui';

const message: Message = {
  id: 'a1',
  conversationId: 'c1',
  role: 'assistant',
  content: '',
  status: 'streaming',
  createdAt: '2026-11-07T00:00:00Z',
  execution: null,
  meta: null,
};

describe('the card that asks to change a file', () => {
  it('shows the lines that would change', async () => {
    useChat.getState().started('c1', 'a1', 'qwen3', 'llamaCpp');
    useChat.getState().agent('c1', {
      kind: 'approvalRequired',
      approvalId: 'p1',
      permission: 'filesystem.write',
      risk: 'WRITE',
      target: 'C:\\Users\\x\\nota.txt',
      summary: 'Editar nota.txt',
      canAllowConversation: true,
      origin: 'BURO',
      afterInjection: false,
      diff: '--- a/nota.txt\n+++ b/nota.txt\n@@ -1 +1 @@\n-    um\n+    dois\n',
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MessageItem message={message} streaming showDetails={false} stream={useChat.getState().streams['c1']} />
      </QueryClientProvider>,
    );
    expect(screen.getByRole('alertdialog')).toHaveTextContent('+1 −1');
    await userEvent.click(screen.getByRole('button', { name: /Ver mudanças/ }));
    expect(screen.getByLabelText('Mudanças no arquivo')).toHaveTextContent('+ dois');
    useChat.getState().end('c1');
  });
});
