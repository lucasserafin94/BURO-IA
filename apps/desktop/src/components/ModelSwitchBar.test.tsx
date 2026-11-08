import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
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
import type { Execution, Message, MessageMeta } from '@buro/shared-types';
import { ModelSwitchBar, modelSwitchFrom } from './ModelSwitchBar';
import { useUi } from '../store/ui';

const mocked = vi.mocked(invoke);
const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

const exec = (model: string): Execution => ({
  id: `e-${model}`,
  messageId: 'x',
  plan: {},
  model,
  runtime: 'llamaCpp',
  locality: 'LOCAL',
  promptTokens: null,
  completionTokens: null,
  latencyMs: null,
  firstTokenMs: null,
  error: null,
  createdAt: '2026-11-08T00:00:00Z',
  costUsd: null,
});

const msg = (id: string, role: Message['role'], extra: Partial<Message> = {}): Message => ({
  id,
  conversationId: 'c1',
  role,
  content: id,
  status: 'complete',
  createdAt: '2026-11-08T00:00:00Z',
  execution: null,
  meta: null,
  ...extra,
});

const talk = (model: string): Message[] => [msg('u1', 'user'), msg('a1', 'assistant', { execution: exec(model) })];

const compaction = (status: Extract<MessageMeta, { type: 'compaction' }>['status']): Message =>
  msg('n1', 'notice', { meta: { type: 'compaction', status, compactionId: 'k1', cutoff: true } });

describe('modelSwitchFrom', () => {
  it('compares the pick with the model that wrote the last answer', () => {
    expect(modelSwitchFrom(talk('qwen3-8b'), 'gemma3-12b')).toEqual({ from: 'qwen3-8b', answerId: 'a1' });
    expect(modelSwitchFrom(talk('qwen3-8b'), 'qwen3-8b')).toBeNull();
  });

  it('honors "Automático": the answers say which model wrote them', () => {
    // Picked by hand, the previous answers came from Automático's choice.
    const list = [...talk('gemma3-12b'), msg('u2', 'user'), msg('a2', 'assistant', { execution: exec('qwen3-8b') })];
    expect(modelSwitchFrom(list, 'qwen3-8b')).toBeNull();
    expect(modelSwitchFrom(list, 'gemma3-12b')?.from).toBe('qwen3-8b');
    // Switching to Automático: the next model is only known per turn.
    expect(modelSwitchFrom(list, null)).toBeNull();
  });

  it('stays away with no answer yet, or once the context was dealt with', () => {
    expect(modelSwitchFrom([msg('u1', 'user')], 'x')).toBeNull();
    expect(modelSwitchFrom([...talk('a'), compaction('active')], 'b')).toBeNull();
    expect(modelSwitchFrom([...talk('a'), compaction('running')], 'b')).toBeNull();
    // An undone cutoff brings the question back.
    expect(modelSwitchFrom([...talk('a'), compaction('undone')], 'b')).not.toBeNull();
  });
});

describe('answers that do not count as the chat model', () => {
  it('skips an image or video answer and looks at the chat answer before it', () => {
    const image = msg('a2', 'assistant', {
      execution: { ...exec('sd-turbo'), runtime: 'stable-diffusion.cpp' },
      meta: { type: 'image', status: 'done', model: 'sd-turbo' },
    });
    const list = [...talk('qwen3-8b'), msg('u2', 'user'), image];
    // Picker still on qwen3-8b: the image model was never picked.
    expect(modelSwitchFrom(list, 'qwen3-8b')).toBeNull();
    expect(modelSwitchFrom(list, 'gemma3-12b')).toEqual({ from: 'qwen3-8b', answerId: 'a1' });
    // Only an image answer: nothing to compare against.
    expect(modelSwitchFrom([msg('u1', 'user'), image], 'qwen3-8b')).toBeNull();
    const video = msg('a3', 'assistant', {
      execution: { ...exec('wan-video'), runtime: 'cloud' },
      meta: { type: 'video', status: 'done' },
    });
    expect(modelSwitchFrom([msg('u1', 'user'), video], 'qwen3-8b')).toBeNull();
  });

  it('counts a delegated answer as the cloud model that was picked, not the local executor', () => {
    const delegated = msg('a1', 'assistant', {
      execution: { ...exec('qwen3-8b'), runtime: 'llama.cpp' },
      meta: {
        type: 'agent',
        status: 'done',
        steps: [],
        delegation: {
          executor: 'Qwen3 8B',
          executorRef: 'qwen3-8b',
          reviewer: 'Claude',
          reviewerRef: 'cloud:anthropic/claude',
          verdict: 'approved',
          rounds: 1,
          localTokens: 0,
          cloudTokens: 0,
          problems: [],
          userMessageId: 'u1',
        },
      },
    });
    const list = [msg('u1', 'user'), delegated];
    expect(modelSwitchFrom(list, 'cloud:anthropic/claude')).toBeNull();
    expect(modelSwitchFrom(list, 'gemma3-12b')?.from).toBe('cloud:anthropic/claude');
  });
});

describe('ModelSwitchBar', () => {
  beforeEach(() => {
    mocked.mockReset();
    useUi.setState({ switchDismissed: {} });
    mocked.mockImplementation((cmd: string) => {
      if (cmd === 'list_installed_models')
        return Promise.resolve([
          { name: 'qwen3-8b', displayName: 'Qwen3 8B' },
          { name: 'gemma3-12b', displayName: 'Gemma 3 12B' },
        ]);
      if (cmd === 'switch_model_context') return Promise.resolve({ compacted: true, message: null, compaction: null });
      return Promise.resolve(null);
    });
  });

  it('offers the three choices and sends the chosen one with the new model', async () => {
    wrap(<ModelSwitchBar conversationId="c1" messages={talk('qwen3-8b')} picked="gemma3-12b" busy={false} />);
    expect(await screen.findByText('Gemma 3 12B')).toBeTruthy();
    expect(screen.getByText(/As respostas anteriores foram do/)).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Começar do zero aqui' }));
    await waitFor(() =>
      expect(mocked).toHaveBeenCalledWith('switch_model_context', {
        conversationId: 'c1',
        model: 'gemma3-12b',
        choice: 'fresh',
      }),
    );
    await userEvent.click(screen.getByRole('button', { name: 'Resumir para o novo modelo' }));
    await waitFor(() =>
      expect(mocked).toHaveBeenCalledWith('switch_model_context', {
        conversationId: 'c1',
        model: 'gemma3-12b',
        choice: 'summarize',
      }),
    );
  });

  it('"Manter tudo" closes it for this switch without touching the context', async () => {
    const { container } = wrap(
      <ModelSwitchBar conversationId="c1" messages={talk('qwen3-8b')} picked="gemma3-12b" busy={false} />,
    );
    await userEvent.click(screen.getByRole('button', { name: 'Manter tudo' }));
    expect(container.querySelector('.switch-bar')).toBeNull();
    expect(mocked).not.toHaveBeenCalledWith('switch_model_context', expect.anything());
    expect(useUi.getState().switchDismissed.c1).toBe('a1|gemma3-12b');
  });

  it('a cloud pick says the summary is not implemented yet, and buttons wait for a running answer', () => {
    wrap(<ModelSwitchBar conversationId="c1" messages={talk('qwen3-8b')} picked="cloud:openrouter/x" busy />);
    expect(screen.queryByRole('button', { name: 'Resumir para o novo modelo' })).toBeNull();
    expect(screen.getByText(/ainda não implementado/)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Começar do zero aqui' }).hasAttribute('disabled')).toBe(true);
  });
});
