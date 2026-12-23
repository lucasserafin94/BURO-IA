// Pure state of one conversation on the phone, built only from what the
// computer sends. Tested in chat.test.ts.

import type { ChatMessage, Envelope, RiskLevel } from '@buro/protocol';

export interface ToolStep {
  stepId: string;
  tool: string;
  summary: string;
  ok?: boolean;
}

export interface Approval {
  approvalId: string;
  nonce: string;
  action: string;
  target: string;
  summary: string;
  risk: RiskLevel;
  /** "Nesta conversa" may be offered (never for risky actions). */
  canAllowConversation?: boolean;
  /** Who provides the tool: "BURO" or e.g. "servidor MCP SQLite". */
  origin?: string;
  /** A tool result earlier in this request tried to give the assistant orders. */
  afterInjection?: boolean;
  expiresAt: string;
  status: 'pending' | 'sending' | 'allowed' | 'denied';
}

/** A long step (image, video, install): label and, when known, N of total. */
export interface Progress {
  label: string;
  current?: number;
  total?: number;
  /** When this step started, on this phone's clock (live timer). */
  at?: number;
  /** When it started, on the computer's clock (finished-step durations). */
  hostAt?: number;
}

/** A finished step of an answer ("Carregando o modelo · 1 min 4 s"). */
export interface Stage {
  label: string;
  ms: number;
}

export interface AssetInfo {
  assetId: string;
  kind: string;
  name: string;
  size: number;
}

export interface ConversationState {
  messages: ChatMessage[];
  /** Highest event seq applied. */
  lastSeq: number;
  steps: ToolStep[];
  approvals: Approval[];
  progress: Record<string, Progress>;
  /** Steps already finished per message, with how long each took. */
  stages: Record<string, Stage[]>;
  /** When the current turn started (for the elapsed timer). */
  startedAt?: number;
  assets: Record<string, AssetInfo>;
  /** Text the phone sent, shown until the computer confirms it. */
  outgoing: { clientTurnId: string; text: string; at: string }[];
  /** Set while the computer is working on a turn. */
  busy: boolean;
  /** Turn the phone may cancel (from TurnAccepted). */
  turnId?: string;
  error?: string;
}

export const emptyConversation = (): ConversationState => ({
  messages: [],
  lastSeq: 0,
  steps: [],
  approvals: [],
  progress: {},
  stages: {},
  assets: {},
  outgoing: [],
  busy: false,
});

function upsert(list: ChatMessage[], m: ChatMessage): ChatMessage[] {
  const i = list.findIndex((x) => x.id === m.id);
  if (i < 0) return [...list, m];
  const copy = list.slice();
  copy[i] = m;
  return copy;
}

function patch(list: ChatMessage[], id: string, f: (m: ChatMessage) => ChatMessage): ChatMessage[] {
  const i = list.findIndex((x) => x.id === id);
  if (i < 0) {
    return [
      ...list,
      f({ id, role: 'assistant', content: '', status: 'streaming', createdAt: new Date().toISOString() }),
    ];
  }
  const copy = list.slice();
  copy[i] = f(copy[i]!);
  return copy;
}

export type ApplyResult = { state: ConversationState; gap: boolean };

/** Applies one event. Sequenced events older than `lastSeq` are ignored; a
 * jump forward reports a gap so the caller can `Resume`. */
export function applyEvent(s: ConversationState, env: Envelope): ApplyResult {
  let gap = false;
  if (env.seq !== undefined) {
    if (env.seq <= s.lastSeq) return { state: s, gap: false };
    gap = s.lastSeq > 0 && env.seq > s.lastSeq + 1;
    s = { ...s, lastSeq: env.seq };
  }
  switch (env.type) {
    case 'Messages':
      // The computer's own number, even when it is lower: after an older copy
      // of its database is restored, the higher one would hide every new event.
      return {
        state: { ...s, messages: env.payload.items, lastSeq: env.payload.lastSeq },
        gap: false,
      };
    case 'TurnStarted': {
      const user = env.payload.userMessage;
      return {
        state: {
          ...s,
          busy: true,
          error: undefined,
          startedAt: Date.now(),
          // Steps and cards belong to the turn on screen.
          steps: [],
          approvals: s.approvals.filter((x) => x.status === 'pending'),
          outgoing: s.outgoing.filter((o) => o.text.trim() !== user.content.trim()),
          messages: upsert(upsert(s.messages, user), {
            id: env.payload.assistantMessageId,
            role: 'assistant',
            content: '',
            status: 'streaming',
            createdAt: user.createdAt,
          }),
        },
        gap,
      };
    }
    case 'MessageDelta':
      return {
        state: {
          ...s,
          busy: true,
          messages: patch(s.messages, env.payload.messageId, (m) => ({ ...m, content: m.content + env.payload.text })),
        },
        gap,
      };
    case 'MessageReset':
      return {
        state: { ...s, messages: patch(s.messages, env.payload.messageId, (m) => ({ ...m, content: '' })) },
        gap,
      };
    case 'ProgressUpdated': {
      const id = env.payload.messageId;
      const label = env.payload.label;
      const prev = s.progress[id];
      const hostNow = Date.parse(env.ts);
      if (prev && prev.label === label) {
        const same = { ...prev, current: env.payload.current, total: env.payload.total };
        return { state: { ...s, progress: { ...s.progress, [id]: same } }, gap };
      }
      // A new step: the previous one stays listed with its duration.
      const stages =
        prev?.label && prev.hostAt !== undefined && !Number.isNaN(hostNow)
          ? {
              ...s.stages,
              [id]: [...(s.stages[id] ?? []), { label: prev.label, ms: Math.max(0, hostNow - prev.hostAt) }],
            }
          : s.stages;
      const progress = { ...s.progress };
      // An empty label clears the step (back to "Pensando").
      if (label) {
        progress[id] = {
          label,
          current: env.payload.current,
          total: env.payload.total,
          at: Date.now(),
          hostAt: Number.isNaN(hostNow) ? undefined : hostNow,
        };
      } else delete progress[id];
      return { state: { ...s, progress, stages }, gap };
    }
    case 'ToolStarted':
      return {
        state: {
          ...s,
          steps: [...s.steps, { stepId: env.payload.stepId, tool: env.payload.tool, summary: env.payload.summary }],
        },
        gap,
      };
    case 'ToolCompleted':
      return {
        state: {
          ...s,
          steps: s.steps.map((t) =>
            t.stepId === env.payload.stepId ? { ...t, ok: env.payload.ok, summary: env.payload.summary } : t,
          ),
        },
        gap,
      };
    case 'ApprovalRequired':
      return {
        state: {
          ...s,
          approvals: [
            ...s.approvals.filter((a) => a.approvalId !== env.payload.approvalId),
            { ...env.payload, status: 'pending' },
          ],
        },
        gap,
      };
    case 'ApprovalResolved':
      return {
        state: {
          ...s,
          approvals: s.approvals.map((a) =>
            a.approvalId === env.payload.approvalId ? { ...a, status: env.payload.allowed ? 'allowed' : 'denied' } : a,
          ),
        },
        gap,
      };
    case 'AssetCreated':
      return {
        state: {
          ...s,
          assets: {
            ...s.assets,
            [env.payload.messageId]: {
              assetId: env.payload.assetId,
              kind: env.payload.kind,
              name: env.payload.name,
              size: env.payload.size,
            },
          },
        },
        gap,
      };
    case 'TurnCompleted': {
      const m = env.payload.message;
      const progress = { ...s.progress };
      delete progress[m.id];
      const stages = { ...s.stages };
      delete stages[m.id];
      // A notice (reminder created, missing model…) also answers the
      // phone's pending text, if any. A compaction line does only when it
      // finishes a "compacte a conversa": while it runs, when it was
      // automatic (the answer comes after it) or when an older line is
      // updated (undone, replaced), the turn goes on.
      const prev = s.messages.find((x) => x.id === m.id);
      const compaction = compactionMeta(m.meta);
      const answers =
        m.role === 'notice' &&
        (!compaction ||
          (compaction.status !== 'running' &&
            !compaction.automatic &&
            (!prev || compactionMeta(prev.meta)?.status === 'running')));
      const outgoing = answers ? s.outgoing.slice(1) : s.outgoing;
      const busy = m.role === 'notice' && !answers ? s.busy : false;
      return { state: { ...s, busy, progress, stages, outgoing, messages: upsert(s.messages, m) }, gap };
    }
    case 'TurnFailed': {
      const messages = env.payload.message ? upsert(s.messages, env.payload.message) : s.messages;
      return { state: { ...s, busy: false, messages, outgoing: [], error: env.payload.error }, gap };
    }
    default:
      return { state: s, gap: false };
  }
}

function compactionMeta(meta: unknown): { status?: string; automatic?: boolean } | null {
  const m = meta as { type?: string; status?: string; automatic?: boolean } | null | undefined;
  return m?.type === 'compaction' ? m : null;
}

/** The model's reasoning (`<think>…</think>`), shown folded like on the computer. */
export function thinkingText(content: string): string {
  return [...content.matchAll(/<think>([\s\S]*?)(<\/think>|$)/g)]
    .map((m) => m[1]?.trim() ?? '')
    .join('\n')
    .trim();
}

/** Removes the model's private reasoning (`<think>…</think>`) for display. */
export function visibleText(content: string): string {
  return content.replace(/<think>[\s\S]*?(<\/think>|$)/g, '').trim();
}
