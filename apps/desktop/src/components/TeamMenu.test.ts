import { describe, expect, it } from 'vitest';
import type { ChatEvent } from '@buro/shared-types';
import { QueryClient } from '@tanstack/react-query';
import { freeAlias } from './TeamMenu';
import { applyJobEvent } from '../lib/chat';
import { useChat, useJobs } from '../store/ui';

describe('team (Guru)', () => {
  it('suggests free, clean aliases', () => {
    expect(freeAlias('Qwen3', [])).toBe('qwen3');
    expect(freeAlias('qwen3', ['qwen3', 'qwen32'])).toBe('qwen33');
    expect(freeAlias('Ç!', [])).toBe('modelo');
  });

  it('keeps a background image apart from the reply being written', () => {
    const qc = new QueryClient();
    useChat.getState().begin('c1', 'oi');
    useChat.getState().started('c1', 'reply', 'llamacpp:x', 'llamaCpp');
    const started = {
      event: 'started',
      data: {
        userMessage: {
          id: 'u',
          conversationId: 'c1',
          role: 'user',
          content: 'oi',
          status: 'complete',
          createdAt: '',
          execution: null,
          meta: null,
        },
        assistantMessageId: 'img',
        model: 'sdcpp:z/q',
        runtime: 'sdCpp',
        plan: {
          intent: 'IMAGE_GENERATION',
          requiredCapabilities: [],
          steps: [],
          missing: [],
          primary: 'IMAGE_GENERATION',
        },
      },
    } as unknown as ChatEvent;
    applyJobEvent(qc, 'c1', started);
    applyJobEvent(qc, 'c1', {
      event: 'progress',
      data: { messageId: 'img', label: 'Desenhando', current: 1, total: 8 },
    });
    expect(useJobs.getState().jobs.img?.progress?.label).toBe('Desenhando');
    // The reply in the same conversation is untouched.
    expect(useChat.getState().streams.c1?.assistantId).toBe('reply');
    useJobs.getState().end('img');
    expect(useJobs.getState().jobs.img).toBeUndefined();
  });
});
