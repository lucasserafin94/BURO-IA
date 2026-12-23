import { beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient } from '@tanstack/react-query';
import type { ChatEvent, Message } from '@buro/shared-types';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { removeOrphanCanvases, useCanvas } from './canvas';
import { applyBackgroundEvent, applyJobEvent, qk, sendChat } from './chat';
import { forgetConversation } from './conversations';
import { useChat, useJobs, useUi } from '../store/ui';

const answer = (conversationId: string): Message => ({
  id: 'a1',
  conversationId,
  role: 'assistant',
  content: 'Pronto',
  status: 'complete',
  createdAt: '2026-12-01T10:00:00Z',
  execution: null,
  meta: null,
});

let qc: QueryClient;
beforeEach(() => {
  qc = new QueryClient();
  localStorage.clear();
  useCanvas.setState({ openFor: null, docs: {} });
  useChat.setState({ streams: {} });
  useJobs.setState({ jobs: {} });
  useUi.setState({ activeConversationId: null, settingsOpen: false, chatNotice: null, unreadChatResults: {} });
});

// Each test deletes its own id: a deleted conversation never comes back.
describe('a deleted conversation', () => {
  it('that was answering leaves no notice, and what still arrives for it is dropped', () => {
    useChat.getState().begin('x1', 'oi');
    useChat.getState().started('x1', 'a1', 'llamacpp:qwen/q4', 'llamaCpp');
    forgetConversation(qc, 'x1');
    expect(useChat.getState().streams.x1).toBeUndefined();

    useUi.getState().notifyChatResult('x1', 'error');
    const late: ChatEvent[] = [
      { event: 'finished', data: { message: answer('x1') } },
      { event: 'failed', data: { code: 'storage', error: 'falhou', message: null } },
    ];
    useJobs.getState().start('a1', 'sdcpp:z/q', 'sdCpp');
    for (const e of late) {
      applyBackgroundEvent(qc, 'x1', e);
      applyJobEvent(qc, 'x1', e);
    }
    expect(useUi.getState().chatNotice).toBeNull();
    expect(useUi.getState().unreadChatResults).toEqual({});
    expect(useChat.getState().streams.x1).toBeUndefined();
    expect(useJobs.getState().jobs.a1).toBeUndefined();
    expect(qc.getQueryData(qk.messages('x1'))).toBeUndefined();
  });

  it('whose turn is refused at the end says nothing either', async () => {
    let refuse: (e: unknown) => void = () => {};
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((_, reject) => (refuse = reject)));
    const turn = sendChat(qc, 'x2', 'oi', null);
    forgetConversation(qc, 'x2');
    refuse({ code: 'storage', message: 'FOREIGN KEY constraint failed' });
    await turn;
    expect(useUi.getState().chatNotice).toBeNull();
    expect(useChat.getState().streams.x2).toBeUndefined();
  });

  it('takes its Canvas along, also from the disk', () => {
    useCanvas.getState().openWith('x3', 'texto privado');
    useCanvas.getState().openWith('fica', 'outro texto');
    useCanvas.getState().openWith('x3', 'texto privado');
    forgetConversation(qc, 'x3');
    expect(localStorage.getItem('buro.canvas.x3')).toBeNull();
    expect(useCanvas.getState().docs.x3).toBeUndefined();
    expect(useCanvas.getState().openFor).toBeNull();
    expect(localStorage.getItem('buro.canvas.fica')).toContain('outro texto');
  });
});

describe('Canvas texts left by earlier deletions', () => {
  beforeEach(() => {
    localStorage.setItem('buro.canvas.viva', JSON.stringify({ title: 'a', text: 'a' }));
    localStorage.setItem('buro.canvas.apagada', JSON.stringify({ title: 'b', text: 'b' }));
    localStorage.setItem('buro.sidebarOpen', '1');
  });
  const kept = () => Object.keys(localStorage).sort();

  it('go once the conversations are read, and nothing else does', async () => {
    await removeOrphanCanvases(async () => ['viva']);
    expect(kept()).toEqual(['buro.canvas.viva', 'buro.sidebarOpen']);
  });

  it('stay when the conversations could not be read', async () => {
    await removeOrphanCanvases(async () => null);
    expect(kept()).toEqual(['buro.canvas.apagada', 'buro.canvas.viva', 'buro.sidebarOpen']);
  });
});
