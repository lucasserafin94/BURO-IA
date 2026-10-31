import { describe, expect, it } from 'vitest';
import type { Envelope } from '@buro/protocol';
import { applyEvent, emptyConversation, visibleText } from './chat';

const head = { v: 1, messageId: 'm', deviceId: 'd', hostId: 'h', ts: '2026-10-31T12:00:00Z', conversationId: 'c' };
const ev = (seq: number | undefined, body: Record<string, unknown>) =>
  ({ ...head, ...(seq ? { seq } : {}), ...body }) as Envelope;
const msg = (id: string, role: 'user' | 'assistant' | 'notice', content: string) => ({
  id,
  role,
  content,
  status: 'complete' as const,
  createdAt: head.ts,
});

describe('applyEvent', () => {
  it('streams an answer and finishes it', () => {
    let s = { ...emptyConversation(), outgoing: [{ clientTurnId: 'ct', text: 'olá', at: head.ts }] };
    s = applyEvent(
      s,
      ev(1, {
        type: 'TurnStarted',
        payload: { userMessage: msg('u', 'user', 'olá'), assistantMessageId: 'a', worker: 'Qwen' },
      }),
    ).state;
    expect(s.outgoing).toEqual([]);
    expect(s.busy).toBe(true);
    s = applyEvent(s, ev(2, { type: 'MessageDelta', payload: { messageId: 'a', text: 'Oi' } })).state;
    s = applyEvent(s, ev(3, { type: 'MessageDelta', payload: { messageId: 'a', text: '!' } })).state;
    expect(s.messages.find((m) => m.id === 'a')?.content).toBe('Oi!');
    s = applyEvent(
      s,
      ev(4, { type: 'TurnCompleted', payload: { message: msg('a', 'assistant', 'Oi! Tudo bem?') } }),
    ).state;
    expect(s.busy).toBe(false);
    expect(s.messages.map((m) => m.content)).toEqual(['olá', 'Oi! Tudo bem?']);
  });

  it('drops duplicates and reports gaps', () => {
    let s = emptyConversation();
    s = applyEvent(s, ev(5, { type: 'MessageDelta', payload: { messageId: 'a', text: 'x' } })).state;
    const dup = applyEvent(s, ev(5, { type: 'MessageDelta', payload: { messageId: 'a', text: 'x' } }));
    expect(dup.state).toBe(s);
    const gap = applyEvent(s, ev(9, { type: 'MessageDelta', payload: { messageId: 'a', text: 'y' } }));
    expect(gap.gap).toBe(true);
  });

  it('tracks approvals and tool steps', () => {
    let s = emptyConversation();
    s = applyEvent(
      s,
      ev(1, { type: 'ToolStarted', payload: { stepId: 's', tool: 'filesystem', summary: 'Criando pasta' } }),
    ).state;
    s = applyEvent(
      s,
      ev(2, {
        type: 'ApprovalRequired',
        payload: {
          approvalId: 'ap',
          nonce: 'n',
          action: 'fs.write',
          target: 'C:/x',
          risk: 'WRITE',
          summary: 'Criar x',
          expiresAt: head.ts,
        },
      }),
    ).state;
    expect(s.approvals[0]?.status).toBe('pending');
    s = applyEvent(s, ev(3, { type: 'ApprovalResolved', payload: { approvalId: 'ap', allowed: false } })).state;
    expect(s.approvals[0]?.status).toBe('denied');
    s = applyEvent(s, ev(4, { type: 'ToolCompleted', payload: { stepId: 's', ok: false, summary: 'Negado' } })).state;
    expect(s.steps[0]).toMatchObject({ ok: false, summary: 'Negado' });
  });

  it('hides private reasoning', () => {
    expect(visibleText('<think>hmm</think>Olá!')).toBe('Olá!');
    expect(visibleText('<think>still thinking')).toBe('');
  });
});

describe('markdown', () => {
  it('parses what models write', async () => {
    const { parseMarkdown } = await import('./markdown');
    const b = parseMarkdown('# Título\n\nUm **forte** e `x`.\n- item *a*\n2. dois\n```\ncode()\n```');
    expect(b.map((x) => x.kind)).toEqual(['h', 'p', 'li', 'li', 'code']);
    expect(b[1]).toMatchObject({
      inline: [
        { text: 'Um ' },
        { text: 'forte', bold: true },
        { text: ' e ' },
        { text: 'x', code: true },
        { text: '.' },
      ],
    });
    expect(b[3]).toMatchObject({ marker: '2.' });
    expect(b[4]).toMatchObject({ text: 'code()' });
  });
});

describe('turns', () => {
  it('a new turn starts with no old steps or answered cards', () => {
    let s = emptyConversation();
    s = applyEvent(s, ev(1, { type: 'ToolStarted', payload: { stepId: 's', tool: 'terminal', summary: 'x' } })).state;
    s = applyEvent(
      s,
      ev(2, {
        type: 'TurnStarted',
        payload: { userMessage: msg('u2', 'user', 'outra'), assistantMessageId: 'a2', worker: 'Qwen' },
      }),
    ).state;
    expect(s.steps).toEqual([]);
  });
});
