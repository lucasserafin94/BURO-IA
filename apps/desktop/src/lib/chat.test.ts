import { beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryObserver } from '@tanstack/react-query';
import type { ChatEvent, Message, TeamMemberView, TeamView } from '@buro/shared-types';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { applyBackgroundEvent, applyChatEvent, applyJobEvent, CONTINUE_TEXT, continueChat, qk } from './chat';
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
    qc.setQueryData<Message[]>(qk.messages('c1'), []);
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
    qc.setQueryData<Message[]>(qk.messages('c1'), []);
    applyChatEvent(qc, 'c1', { event: 'notice', data: { message: msg('n1', 'notice', 'Precisa de imagem') } });
    expect(qc.getQueryData<Message[]>(qk.messages('c1'))?.[0]?.role).toBe('notice');
  });

  it('a conversation not read yet stays unread, whatever arrives for it', () => {
    const message = msg('a1', 'assistant', 'Pronto');
    const events: ChatEvent[] = [
      { event: 'notice', data: { message } },
      { event: 'messageUpdated', data: { message } },
      { event: 'finished', data: { message } },
      { event: 'failed', data: { code: 'runtime', error: 'falhou', message } },
    ];
    for (const e of events) {
      applyBackgroundEvent(qc, 'c1', e);
      applyJobEvent(qc, 'c1', e);
      expect(qc.getQueryData(qk.messages('c1')), e.event).toBeUndefined();
    }
  });

  it('a list read while the turn was ending is read again', () => {
    qc.setQueryData<Message[]>(qk.messages('c1'), [msg('u1', 'user', 'Olá')]);
    applyBackgroundEvent(qc, 'c1', { event: 'finished', data: { message: msg('a1', 'assistant', 'Oi') } });
    expect(qc.getQueryData<Message[]>(qk.messages('c1'))?.map((m) => m.id)).toEqual(['u1', 'a1']);
    expect(qc.getQueryState(qk.messages('c1'))?.isInvalidated).toBe(true);
  });

  it('a message that arrives during a read is not lost to its older answer', async () => {
    const answers: ((list: Message[]) => void)[] = [];
    const read = new QueryObserver<Message[]>(qc, {
      queryKey: qk.messages('c1'),
      queryFn: () => new Promise<Message[]>((resolve) => answers.push(resolve)),
    });
    const stop = read.subscribe(() => {});
    const user = msg('u1', 'user', 'Olá');
    const answer = msg('a1', 'assistant', 'Oi');
    applyChatEvent(qc, 'c1', { event: 'finished', data: { message: answer } });
    expect(answers).toHaveLength(2);
    answers[0]?.([user]);
    answers[1]?.([user, answer]);
    await vi.waitFor(() => expect(read.getCurrentResult().data?.map((m) => m.id)).toEqual(['u1', 'a1']));
    stop();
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

describe('"Continuar" in a team', () => {
  const member = (alias: string, model: string, cloud: boolean): TeamMemberView => ({
    alias,
    model,
    cloud,
    role: 'member',
    displayName: alias,
    kind: 'chat',
  });
  const cut = (model: string): Message => ({
    ...msg('a1', 'assistant', 'Era uma vez'),
    execution: {
      id: 'e1',
      messageId: 'a1',
      plan: { stopReason: 'length' },
      model,
      runtime: 'cloud',
      locality: 'CLOUD',
      promptTokens: null,
      completionTokens: null,
      latencyMs: null,
      firstTokenMs: null,
      error: null,
      createdAt: '',
      costUsd: null,
    },
  });
  type Sent = { text: string; model: string | null };
  /** What `send_message` got: the text and the model. */
  const sent = async (qc: QueryClient, model: string, picked: string | null = null) => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    await continueChat(qc, cut(model), picked);
    const args = vi.mocked(invoke).mock.calls.find(([cmd]) => cmd === 'send_message')?.[1] as Sent | undefined;
    return [args?.text, args?.model];
  };

  it('goes to the cloud member who wrote the answer, by its alias', async () => {
    const qc = new QueryClient();
    qc.setQueryData<TeamView>(qk.team('c1'), {
      members: [member('qwen', 'llamacpp:qwen/q4', false), member('claude', 'cloud:anthropic/claude', true)],
      localOnly: false,
      candidates: [],
    });
    expect(await sent(qc, 'cloud:anthropic/claude')).toEqual([`@claude ${CONTINUE_TEXT}`, null]);
    // It left the team, or another model was picked on top: as in any conversation.
    expect(await sent(qc, 'cloud:openai/gpt')).toEqual([CONTINUE_TEXT, null]);
    expect(await sent(qc, 'cloud:anthropic/claude', 'llamacpp:x/q4')).toEqual([CONTINUE_TEXT, 'llamacpp:x/q4']);
    expect(await sent(qc, 'llamacpp:qwen/q4')).toEqual([CONTINUE_TEXT, 'llamacpp:qwen/q4']);
  });

  it('without a team the request is the same as before', async () => {
    expect(await sent(new QueryClient(), 'cloud:anthropic/claude')).toEqual([CONTINUE_TEXT, null]);
  });
});
