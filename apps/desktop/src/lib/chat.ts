import type { QueryClient } from '@tanstack/react-query';
import type { ChatEvent, Message } from '@buro/shared-types';
import { isCloudRef } from './cloud';
import { api, errorMessage } from './ipc';
import { useChat, useJobs, useUi } from '../store/ui';

export const qk = {
  conversations: (q = '') => ['conversations', q] as const,
  messages: (id: string) => ['messages', id] as const,
  installed: ['installed-models'] as const,
  settings: ['settings'] as const,
  hardware: ['hardware'] as const,
  runtimes: ['runtimes'] as const,
  recommendations: (cap: string) => ['recommendations', cap] as const,
  appInfo: ['app-info'] as const,
  loaded: ['loaded-models'] as const,
  memory: ['memory'] as const,
  context: (id: string, model: string | null) => ['context', id, model] as const,
  contextMembers: (id: string, model: string | null) => ['context', 'members', id, model] as const,
  outputs: (id: string) => ['outputs', id] as const,
};

function upsertMessage(list: Message[] | undefined, m: Message): Message[] {
  const cur = list ?? [];
  const i = cur.findIndex((x) => x.id === m.id);
  if (i === -1) return [...cur, m];
  const next = cur.slice();
  next[i] = m;
  return next;
}

function notifyFinished(conversationId: string, message: Message) {
  const result =
    message.status === 'cancelled'
      ? 'cancelled'
      : message.status === 'error'
        ? 'error'
        : message.meta?.type === 'agent' && message.meta.stoppedReason
          ? 'pending'
          : 'complete';
  useUi.getState().notifyChatResult(conversationId, result);
}

/**
 * Applies an event produced outside `sendChat` (e.g. an image request that
 * resumed by itself after its model finished installing).
 */
export function applyBackgroundEvent(qc: QueryClient, conversationId: string, e: ChatEvent) {
  const chat = useChat.getState();
  applyChatEvent(qc, conversationId, e);
  if (e.event === 'finished' || e.event === 'failed') {
    chat.end(conversationId);
    void qc.invalidateQueries({ queryKey: ['conversations'] });
  }
}

/** Applies one streamed chat event to the caches/stores. */
export function applyChatEvent(qc: QueryClient, conversationId: string, e: ChatEvent) {
  const chat = useChat.getState();
  const key = qk.messages(conversationId);
  switch (e.event) {
    case 'started':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.userMessage));
      chat.started(
        conversationId,
        e.data.assistantMessageId,
        e.data.model,
        e.data.runtime,
        e.data.plan.primary === 'VIDEO_GENERATION' ? 'video' : e.data.runtime === 'sdCpp' ? 'image' : null,
        e.data.plan.route ?? null,
      );
      void qc.invalidateQueries({ queryKey: ['conversations'] });
      break;
    case 'delta':
      chat.delta(conversationId, e.data.text);
      break;
    case 'notice':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.message));
      if (e.data.message.meta?.type === 'browser' && useUi.getState().activeConversationId === conversationId) {
        useUi.getState().setBrowserOpen(true);
      }
      if (e.data.message.meta?.type === 'compaction' && e.data.message.meta.status !== 'running') {
        void qc.invalidateQueries({ queryKey: ['context'] });
      }
      break;
    case 'messageUpdated':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.message));
      break;
    case 'finished':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.message));
      notifyFinished(conversationId, e.data.message);
      void qc.invalidateQueries({ queryKey: ['outputs'] });
      break;
    case 'agent':
      chat.agent(conversationId, e.data.event);
      // Show the window the agent is driving.
      if (
        e.data.event.kind === 'stepStarted' &&
        e.data.event.tool.startsWith('browser_') &&
        useUi.getState().activeConversationId === conversationId
      ) {
        useUi.getState().setBrowserOpen(true);
      }
      break;
    case 'progress':
      chat.progress(conversationId, e.data.label, e.data.current, e.data.total);
      break;
    case 'showPanel': {
      const ui = useUi.getState();
      if (ui.activeConversationId !== conversationId) break;
      if (e.data.panel === 'browser') ui.setBrowserOpen(true);
      if (e.data.panel === 'activity' && ui.activityAutoOpen) ui.showActivity(conversationId);
      break;
    }
    case 'failed':
      if (e.data.message) {
        const m = e.data.message;
        qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, m));
      }
      chat.fail(conversationId, e.data.error);
      useUi.getState().notifyChatResult(conversationId, 'error');
      break;
  }
}

/** After a turn (sent, regenerated or edited): the stored state is the truth. */
async function afterTurn(qc: QueryClient, conversationId: string) {
  useChat.getState().end(conversationId);
  await qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
  await qc.invalidateQueries({ queryKey: ['conversations'] });
  await qc.invalidateQueries({ queryKey: ['context'] });
  await qc.invalidateQueries({ queryKey: ['loaded-models'] });
  await qc.invalidateQueries({ queryKey: ['memory'] });
  await qc.invalidateQueries({ queryKey: ['project-changes', conversationId] });
}

export async function sendChat(
  qc: QueryClient,
  conversationId: string,
  text: string,
  model: string | null,
  attachments: string[] = [],
  keepWorking = false,
  agentMode: 'auto' | 'computer' | 'code' = 'auto',
): Promise<void> {
  const chat = useChat.getState();
  chat.begin(conversationId, text || '📎');
  try {
    await api.sendMessage(conversationId, text, model, attachments, keepWorking, agentMode, (e) =>
      applyChatEvent(qc, conversationId, e),
    );
  } catch (err) {
    useChat.getState().fail(conversationId, errorMessage(err));
    useUi.getState().notifyChatResult(conversationId, 'error');
  } finally {
    await afterTurn(qc, conversationId);
  }
}

/** What "Continuar" asks under an answer the size limit cut. The cut text is already in the conversation. */
export const CONTINUE_TEXT = 'Continue a sua resposta exatamente de onde ela parou, sem repetir o que já escreveu.';

/** The rest of a cut answer, by the model that wrote it unless another was picked (as in "Regenerar", never a cloud model on its own). */
export function continueChat(qc: QueryClient, answer: Message, picked: string | null): Promise<void> {
  const wrote = answer.execution?.model ?? null;
  return sendChat(qc, answer.conversationId, CONTINUE_TEXT, picked ?? (isCloudRef(wrote) ? null : wrote));
}

// ------------------------------------------------------ history controls

/** The messages kept when the turn after `messageId` is redone: up to it, inclusive. */
export function messagesThrough(list: Message[], messageId: string): Message[] {
  const i = list.findIndex((m) => m.id === messageId);
  return i === -1 ? list : list.slice(0, i + 1);
}

/** A line posted on its own (a reminder that fired, Guru's image job, a compaction, a memory saved), not an answer. */
export function isBackgroundNotice(m: Message): boolean {
  const t = m.meta?.type;
  return m.role === 'notice' && (t === 'task' || t === 'teamJob' || t === 'compaction' || t === 'memory');
}

/** A line saying the turn created a task or reminder, or changed the memory: doing it again would repeat that. */
export function hasSideEffect(m: Message): boolean {
  return m.role === 'notice' && (m.meta?.type === 'task' || m.meta?.type === 'memory');
}

/**
 * The answer "Regenerar" applies to: the last message, when it answers your last one.
 * Not a line posted later on its own, and not a turn that made a task or saved a memory
 * (the backend refuses the same cases).
 */
export function lastAnswerId(list: Message[]): string | null {
  const last = list[list.length - 1];
  if (!last || last.role === 'user' || isBackgroundNotice(last)) return null;
  const user = list.map((m) => m.role).lastIndexOf('user');
  if (user === -1) return null;
  return list.slice(user + 1).some(hasSideEffect) ? null : last.id;
}

/** Whether the messages after `messageId` created tasks, reminders or memories ("Editar" warns: they stay). */
export function sideEffectsAfter(list: Message[], messageId: string): boolean {
  const i = list.findIndex((m) => m.id === messageId);
  return i !== -1 && list.slice(i + 1).some(hasSideEffect);
}

/** Runs a redone turn with the same live view as a sent message (no new bubble of yours). */
async function redo(
  qc: QueryClient,
  conversationId: string,
  keep: (list: Message[]) => Message[],
  call: (onEvent: (e: ChatEvent) => void) => Promise<null>,
): Promise<void> {
  const chat = useChat.getState();
  if (chat.streams[conversationId]?.pendingUserText != null || chat.streams[conversationId]?.assistantId) return;
  chat.beginRedo(conversationId);
  qc.setQueryData<Message[]>(qk.messages(conversationId), (old) => keep(old ?? []));
  try {
    await call((e) => applyChatEvent(qc, conversationId, e));
  } catch (err) {
    useChat.getState().fail(conversationId, errorMessage(err));
    useUi.getState().notifyChatResult(conversationId, 'error');
  } finally {
    await afterTurn(qc, conversationId);
  }
}

/** "Regenerar": drops the last answer and answers your last message again. */
export function regenerateChat(qc: QueryClient, conversationId: string, messageId: string, model: string | null) {
  return redo(
    qc,
    conversationId,
    (list) => {
      const user = list.map((m) => m.role).lastIndexOf('user');
      return user === -1 ? list : list.slice(0, user + 1);
    },
    (onEvent) => api.regenerateMessage(conversationId, messageId, model, onEvent),
  );
}

/** "Editar": new text for a message of yours; what came after it goes and it is answered again. */
export function editChat(
  qc: QueryClient,
  conversationId: string,
  messageId: string,
  text: string,
  model: string | null,
) {
  return redo(
    qc,
    conversationId,
    (list) => messagesThrough(list, messageId).map((m) => (m.id === messageId ? { ...m, content: text.trim() } : m)),
    (onEvent) => api.editMessage(conversationId, messageId, text, model, onEvent),
  );
}

/** "Ramificar daqui": a new conversation with the messages up to this one, opened right away. */
export async function forkChat(qc: QueryClient, conversationId: string, messageId: string): Promise<string | null> {
  try {
    const branch = await api.forkConversation(conversationId, messageId);
    await qc.invalidateQueries({ queryKey: ['conversations'] });
    useUi.getState().setActiveConversation(branch.id);
    return branch.id;
  } catch (err) {
    useChat.getState().fail(conversationId, errorMessage(err));
    return null;
  }
}

/**
 * Applies an event of a team's background job (Guru): it has its own
 * progress and never touches the reply being written in the conversation.
 */
export function applyJobEvent(qc: QueryClient, conversationId: string, e: ChatEvent) {
  const jobs = useJobs.getState();
  const key = qk.messages(conversationId);
  switch (e.event) {
    case 'started':
      jobs.start(e.data.assistantMessageId, e.data.model, e.data.runtime);
      void qc.invalidateQueries({ queryKey: key });
      break;
    case 'progress':
      jobs.progress(e.data.messageId, e.data.label, e.data.current, e.data.total);
      break;
    case 'notice':
    case 'messageUpdated':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.message));
      break;
    case 'finished':
      qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, e.data.message));
      jobs.end(e.data.message.id);
      notifyFinished(conversationId, e.data.message);
      void qc.invalidateQueries({ queryKey: ['outputs'] });
      break;
    case 'failed':
      if (e.data.message) {
        const m = e.data.message;
        qc.setQueryData<Message[]>(key, (old) => upsertMessage(old, m));
        jobs.end(m.id);
      }
      void qc.invalidateQueries({ queryKey: key });
      useUi.getState().notifyChatResult(conversationId, 'error');
      break;
    default:
      break;
  }
}
