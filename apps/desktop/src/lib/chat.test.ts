import { beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient } from '@tanstack/react-query';
import type { ChatEvent, Message } from '@buro/shared-types';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { applyChatEvent, qk } from './chat';
import { useChat, useUi } from '../store/ui';

const msg = (id: string, role: Message['role'], content: string): Message => ({
  id,
  conversationId: 'c1',
  role,
  content,
  status: 'complete',
  createdAt: '2026-10-28T00:00:00Z',
  execution: null,
  meta: null,
});

describe('applyChatEvent', () => {
  let qc: QueryClient;
  beforeEach(() => {
    qc = new QueryClient();
    useChat.setState({ streams: {} });
    useUi.setState({ activeConversationId: null, settingsOpen: false, chatNotice: null, unreadChatResults: {} });
  });

  it('streams deltas and replaces the placeholder on finish', () => {
    useChat.getState().begin('c1', 'Olá');
    const started: ChatEvent = {
      event: 'started',
      data: {
        userMessage: msg('u1', 'user', 'Olá'),
        assistantMessageId: 'a1',
        model: 'qwen3:8b',
        runtime: 'ollama',
        plan: { intent: 'conversation', requiredCapabilities: ['CHAT'], steps: [], missing: [], primary: 'CHAT' },
      },
    };
    applyChatEvent(qc, 'c1', started);
    applyChatEvent(qc, 'c1', { event: 'delta', data: { text: 'Oi' } });
    applyChatEvent(qc, 'c1', { event: 'delta', data: { text: '!' } });
    const s = useChat.getState().streams.c1;
    expect(s?.text).toBe('Oi!');
    expect(s?.pendingUserText).toBeNull();
    expect(qc.getQueryData<Message[]>(qk.messages('c1'))?.map((m) => m.id)).toEqual(['u1']);

    applyChatEvent(qc, 'c1', { event: 'finished', data: { message: msg('a1', 'assistant', 'Oi!') } });
    expect(qc.getQueryData<Message[]>(qk.messages('c1'))?.map((m) => m.id)).toEqual(['u1', 'a1']);
    useChat.getState().end('c1');
    expect(useChat.getState().streams.c1).toBeUndefined();
  });

  it('opens the activity panel only for the visible conversation', () => {
    useUi.setState({
      activeConversationId: 'y',
      activityOpen: false,
      activityAutoOpen: true,
      activityConversationId: null,
    });
    applyChatEvent(qc, 'x', { event: 'showPanel', data: { panel: 'activity' } });
    expect(useUi.getState().activityOpen).toBe(false);
    applyChatEvent(qc, 'y', { event: 'showPanel', data: { panel: 'activity' } });
    expect(useUi.getState().activityOpen).toBe(true);
    expect(useUi.getState().activityConversationId).toBe('y');
    useUi.getState().setActivityOpen(false);
  });

  it('keeps activity hidden while the agent continues until it is opened manually', () => {
    const ui = useUi.getState();
    ui.setActiveConversation('c1');
    useChat.getState().started('c1', 'a1', 'modelo', 'cloud');
    ui.showActivity('c1');
    ui.setActivityOpen(false);
    applyChatEvent(qc, 'c1', { event: 'showPanel', data: { panel: 'activity' } });
    applyChatEvent(qc, 'c1', { event: 'delta', data: { text: 'Em execução' } });
    expect(useUi.getState().activityOpen).toBe(false);
    expect(useUi.getState().panelOpen).toBe(false);
    expect(useChat.getState().streams.c1?.text).toBe('Em execução');
    ui.showActivity('c1');
    expect(useUi.getState().activityOpen).toBe(true);
  });

  it('keeps a background result marked until that conversation opens', () => {
    useUi.getState().setActiveConversation('other');
    applyChatEvent(qc, 'c1', { event: 'finished', data: { message: msg('a1', 'assistant', 'Pronto') } });
    const notice = useUi.getState().chatNotice;
    if (!notice) throw new Error('aviso de conclusão não apareceu');
    expect(notice.conversationId).toBe('c1');
    useUi.getState().dismissChatNotice(notice);
    expect(useUi.getState().unreadChatResults.c1).toBe('complete');
    useUi.getState().setActiveConversation('c1');
    expect(useUi.getState().unreadChatResults.c1).toBeUndefined();
    applyChatEvent(qc, 'c1', { event: 'finished', data: { message: msg('a2', 'assistant', 'Agora visível') } });
    expect(useUi.getState().chatNotice).toBeNull();
  });

  it('keeps the error after a failure', () => {
    useChat.getState().begin('c1', 'x');
    applyChatEvent(qc, 'c1', { event: 'failed', data: { code: 'runtime', error: 'falhou', message: null } });
    useChat.getState().end('c1');
    expect(useChat.getState().streams.c1?.error).toBe('falhou');
  });

  it('appends notices', () => {
    applyChatEvent(qc, 'c1', { event: 'notice', data: { message: msg('n1', 'notice', 'Precisa de imagem') } });
    expect(qc.getQueryData<Message[]>(qk.messages('c1'))?.[0]?.role).toBe('notice');
  });

  it('updates a user message mid-turn without ending the stream', () => {
    useChat.getState().begin('c1', 'Ouça');
    qc.setQueryData<Message[]>(qk.messages('c1'), [msg('u1', 'user', 'Ouça')]);
    const updated = { ...msg('u1', 'user', 'Ouça'), meta: { type: 'attachments' as const, items: [] } };
    applyChatEvent(qc, 'c1', { event: 'messageUpdated', data: { message: updated } });
    const list = qc.getQueryData<Message[]>(qk.messages('c1'));
    expect(list).toHaveLength(1);
    expect(list?.[0]?.meta?.type).toBe('attachments');
    expect(useChat.getState().streams.c1).toBeDefined();
  });
});
