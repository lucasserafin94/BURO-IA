import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(() => Promise.resolve([{ name: 'llamacpp:gemma3-12b/q4_k_m', displayName: 'Gemma 3 12B' }])),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import type { Execution, Message } from '@buro/shared-types';
import { MessageItem } from './MessageItem';
import { modelBadge } from '../lib/modelBadge';
import { qk } from '../lib/chat';
import type { StreamState } from '../store/ui';

const execution = (model: string, locality: Execution['locality']): Execution => ({
  id: 'e1',
  messageId: 'a1',
  plan: {},
  model,
  runtime: locality === 'CLOUD' ? 'cloud' : 'llamaCpp',
  locality,
  promptTokens: null,
  completionTokens: null,
  latencyMs: null,
  firstTokenMs: null,
  error: null,
  createdAt: '2026-11-07T00:00:00Z',
  costUsd: null,
});

const answer = (exec: Execution | null): Message => ({
  id: 'a1',
  conversationId: 'c1',
  role: 'assistant',
  content: 'Oi!',
  status: 'complete',
  createdAt: '2026-11-07T00:00:00Z',
  execution: exec,
  meta: null,
});

function wrap(ui: ReactElement) {
  const qc = new QueryClient();
  qc.setQueryData(qk.installed, [{ name: 'llamacpp:gemma3-12b/q4_k_m', displayName: 'Gemma 3 12B' }]);
  return render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
}

describe('modelBadge', () => {
  it('uses the installed name, else a readable reference', () => {
    const installed = [{ name: 'llamacpp:gemma3-12b/q4_k_m', displayName: 'Gemma 3 12B' }];
    expect(modelBadge('llamacpp:gemma3-12b/q4_k_m', { locality: 'LOCAL' }, installed)).toEqual({
      name: 'Gemma 3 12B',
      cloud: false,
    });
    expect(modelBadge('llamacpp:qwen3-8b/q4_k_m', { locality: 'LOCAL' })).toEqual({ name: 'qwen3-8b', cloud: false });
    expect(modelBadge('cloud:openrouter/deepseek/deepseek-v4-pro', { runtime: 'cloud' })).toEqual({
      name: 'deepseek-v4-pro',
      cloud: true,
    });
    expect(modelBadge(null, {})).toBeNull();
  });
});

describe('MessageItem model line', () => {
  it('shows which model answered without the details switch', () => {
    wrap(<MessageItem message={answer(execution('llamacpp:gemma3-12b/q4_k_m', 'LOCAL'))} showDetails={false} />);
    expect(screen.getByText(/Gemma 3 12B/)).toBeInTheDocument();
    expect(screen.getByText('LOCAL')).toBeInTheDocument();
  });

  it('marks cloud answers', () => {
    wrap(<MessageItem message={answer(execution('cloud:anthropic/claude-sonnet-4-5', 'CLOUD'))} showDetails={false} />);
    expect(screen.getByText(/claude-sonnet-4-5/)).toBeInTheDocument();
    expect(screen.getByText('☁ NUVEM')).toBeInTheDocument();
  });

  it('shows the streaming model and nothing without one', () => {
    const stream = {
      model: 'cloud:openrouter/x/kimi-k2',
      runtime: 'cloud',
      steps: [],
      doneStages: [],
    } as unknown as StreamState;
    const { unmount } = wrap(
      <MessageItem message={answer(null)} liveText="Oi" streaming stream={stream} showDetails={false} />,
    );
    expect(screen.getByText(/kimi-k2/)).toBeInTheDocument();
    expect(screen.getByText('☁ NUVEM')).toBeInTheDocument();
    unmount();
    const { container } = wrap(<MessageItem message={answer(null)} showDetails={false} />);
    expect(container.querySelector('.msg-model')).toBeNull();
    expect(screen.queryByText('LOCAL')).not.toBeInTheDocument();
    expect(screen.queryByText('☁ NUVEM')).not.toBeInTheDocument();
  });
});
