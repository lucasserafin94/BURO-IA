import { beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient } from '@tanstack/react-query';
import type { ChatEvent, Message } from '@buro/shared-types';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invoke(...args),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import {
  editChat,
  forkChat,
  lastAnswerId,
  messagesThrough,
  qk,
  regenerateChat,
  showVersion,
  sideEffectsAfter,
} from './chat';
import { useDrafts } from '../store/drafts';
import { useChat, useUi } from '../store/ui';

const msg = (id: string, role: Message['role'], content = id): Message => ({
  id,
  conversationId: 'c1',
  role,
  content,
  status: 'complete',
  createdAt: '2026-10-28T00:00:00Z',
  execution: null,
  meta: null,
});

const list = [
  msg('u1', 'user'),
  msg('a1', 'assistant'),
  msg('u2', 'user'),
  msg('n2', 'notice'),
  msg('a2', 'assistant'),
];

describe('history helpers', () => {
  it('keeps the messages up to one, inclusive', () => {
    expect(messagesThrough(list, 'u2').map((m) => m.id)).toEqual(['u1', 'a1', 'u2']);
    expect(messagesThrough(list, 'nada')).toBe(list);
  });

  it('offers "Regenerar" only on the last answer after a message of yours', () => {
    expect(lastAnswerId(list)).toBe('a2');
    expect(lastAnswerId(list.slice(0, 3))).toBeNull();
    expect(lastAnswerId([msg('n', 'notice')])).toBeNull();
    expect(lastAnswerId([])).toBeNull();
  });

  it('does not offer "Regenerar" on a line posted later on its own', () => {
    const later = (meta: Message['meta']): Message => ({ ...msg('n3', 'notice'), meta });
    for (const meta of [
      { type: 'task', taskId: 't' } as const,
      { type: 'teamJob', alias: 'sd', ok: true } as const,
      { type: 'compaction', status: 'active' } as const,
    ]) {
      expect(lastAnswerId([...list, later(meta)])).toBeNull();
    }
    // A plain notice of the turn can be answered again.
    expect(lastAnswerId([...list, msg('n3', 'notice')])).toBe('n3');
  });

  it('does not offer "Regenerar" when the turn made a task or saved a memory', () => {
    const effect = (meta: Message['meta']): Message => ({ ...msg('n', 'notice'), meta });
    const withTask = [msg('u1', 'user'), effect({ type: 'task', taskId: 't' }), msg('a1', 'assistant')];
    expect(lastAnswerId(withTask)).toBeNull();
    const withMemory = [msg('u1', 'user'), effect({ type: 'memory' }), msg('a1', 'assistant')];
    expect(lastAnswerId(withMemory)).toBeNull();
    // An older turn's task does not count.
    expect(lastAnswerId([...withTask, msg('u2', 'user'), msg('a2', 'assistant')])).toBe('a2');
    expect(sideEffectsAfter(withTask, 'u1')).toBe(true);
    expect(sideEffectsAfter(withTask, 'a1')).toBe(false);
    expect(sideEffectsAfter(list, 'u1')).toBe(false);
  });
});

describe('history actions', () => {
  let qc: QueryClient;
  beforeEach(() => {
    qc = new QueryClient();
    invoke.mockReset();
    useChat.setState({ streams: {} });
    qc.setQueryData(qk.messages('c1'), list);
  });

  it('regenerate drops the old answer at once and streams the new one', async () => {
    let seen: Message[] | undefined;
    invoke.mockImplementation((cmd: string, args: { onEvent: { onmessage: (e: ChatEvent) => void } }) => {
      expect(cmd).toBe('regenerate_message');
      seen = qc.getQueryData<Message[]>(qk.messages('c1'));
      // Busy with no new bubble of yours.
      expect(useChat.getState().streams.c1?.pendingUserText).toBe('');
      args.onEvent.onmessage({ event: 'finished', data: { message: msg('a3', 'assistant') } });
      return Promise.resolve(null);
    });
    await regenerateChat(qc, 'c1', 'a2', null);
    expect(invoke).toHaveBeenCalledWith(
      'regenerate_message',
      expect.objectContaining({ conversationId: 'c1', messageId: 'a2', model: null }),
    );
    expect(seen?.map((m) => m.id)).toEqual(['u1', 'a1', 'u2']);
    expect(useChat.getState().streams.c1).toBeUndefined();
  });

  it('edit shows the new text and removes what came after it', async () => {
    let seen: Message[] | undefined;
    invoke.mockImplementation(() => {
      seen = qc.getQueryData<Message[]>(qk.messages('c1'));
      return Promise.resolve(null);
    });
    await editChat(qc, 'c1', 'u1', '  outra pergunta ', 'llamacpp:qwen/q4');
    expect(invoke).toHaveBeenCalledWith(
      'edit_message',
      expect.objectContaining({
        conversationId: 'c1',
        messageId: 'u1',
        text: '  outra pergunta ',
        model: 'llamacpp:qwen/q4',
      }),
    );
    expect(seen?.map((m) => [m.id, m.content])).toEqual([['u1', 'outra pergunta']]);
  });

  it('an edit with no new answer gives the text back in the message box', async () => {
    const answer = (stored: string) =>
      invoke.mockImplementation((cmd: string) =>
        Promise.resolve(cmd === 'get_messages' ? [msg('u1', 'user', stored)] : null),
      );
    useDrafts.getState().update('c1', { text: 'já escrevia isto' });
    answer('u1');
    await editChat(qc, 'c1', 'u1', ' outra pergunta ', null);
    expect(useDrafts.getState().drafts.c1?.text).toBe('outra pergunta\n\njá escrevia isto');
    // Answered: it is in the conversation, not in the box.
    useDrafts.setState({ drafts: {} });
    answer('outra pergunta');
    await editChat(qc, 'c1', 'u1', 'outra pergunta', null);
    expect(useDrafts.getState().drafts.c1).toBeUndefined();
  });

  it('another version is asked for and everything about the turn is read again', async () => {
    invoke.mockResolvedValue(null);
    const keys = [qk.messages('c1'), qk.versions('c1'), ['project-changes', 'c1']];
    for (const key of keys) qc.setQueryData(key, []);
    useChat.getState().fail('c1', 'o motor parou');
    await showVersion(qc, 'c1', 'u2', 1);
    expect(invoke).toHaveBeenCalledWith('show_version', { conversationId: 'c1', messageId: 'u2', version: 1 });
    for (const key of keys) expect(qc.getQueryState(key)?.isInvalidated).toBe(true);
    expect(useChat.getState().streams.c1).toBeUndefined();
    invoke.mockRejectedValue({ code: 'conversation_busy', message: 'Espere a resposta terminar.' });
    await showVersion(qc, 'c1', 'u2', 2);
    expect(useChat.getState().streams.c1?.error).toBe('Espere a resposta terminar.');
  });

  it('a refused change shows the reason', async () => {
    invoke.mockRejectedValue({ code: 'conversation_busy', message: 'Espere a resposta terminar.' });
    await regenerateChat(qc, 'c1', 'a2', null);
    expect(useChat.getState().streams.c1?.error).toBe('Espere a resposta terminar.');
  });

  it('nothing is redone while the conversation is answering', async () => {
    useChat.getState().begin('c1', 'Olá');
    await regenerateChat(qc, 'c1', 'a2', null);
    expect(invoke).not.toHaveBeenCalled();
  });

  it('fork opens the new conversation', async () => {
    useUi.setState({ activeConversationId: 'c1' });
    invoke.mockResolvedValue({ id: 'c2', title: 'x (ramo)', createdAt: '', updatedAt: '' });
    expect(await forkChat(qc, 'c1', 'a1')).toBe('c2');
    expect(invoke).toHaveBeenCalledWith('fork_conversation', { conversationId: 'c1', messageId: 'a1' });
    expect(useUi.getState().activeConversationId).toBe('c2');
  });
});
