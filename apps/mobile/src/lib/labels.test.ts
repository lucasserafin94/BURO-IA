import { describe, expect, it } from 'vitest';
import type { ChatMessage } from '@buro/protocol';
import {
  answerModel,
  contextReport,
  elapsed,
  messageTime,
  progressDetail,
  showsInChat,
  wasCut,
  writingSpeed,
} from './labels';

describe('elapsed', () => {
  it('shows seconds, then minutes, then hours', () => {
    expect(elapsed(45)).toBe('45 s');
    expect(elapsed(60)).toBe('1 min');
    expect(elapsed(130)).toBe('2 min 10 s');
    expect(elapsed(3900)).toBe('1 h 5 min');
  });
});

describe('progressDetail', () => {
  it('shows a percentage while the conversation is read and steps for the rest', () => {
    expect(progressDetail({ label: 'Lendo a conversa', current: 42, total: 100 })).toBe('42%');
    expect(progressDetail({ label: 'Gerando imagem', current: 4, total: 8 })).toBe('passo 4 de 8');
    expect(progressDetail({ label: 'Lendo a conversa', current: null, total: null })).toBeNull();
  });
});

describe('writingSpeed', () => {
  it('prefers the engine timings, then the time after the first token, then nothing', () => {
    const old = { completionTokens: 100, latencyMs: 12_000, firstTokenMs: 2_000 };
    const timings = {
      promptTokens: 10,
      promptUs: 1,
      generatedTokens: 100,
      generationUs: 2_500_000,
      cachedTokens: 0,
    };
    const text = 'palavra '.repeat(50);
    expect(writingSpeed({ ...old, plan: { timings } }, 'Sim.', true)).toBe(40);
    expect(writingSpeed(old, text, false)).toBe(10);
    expect(writingSpeed({ ...old, firstTokenMs: null }, text, false)).toBeNull();
    // Tools, or reasoning that did not come with the text: no speed to tell.
    expect(writingSpeed(old, text, true)).toBeNull();
    expect(writingSpeed({ ...old, completionTokens: 2_100 }, text, false)).toBeNull();
  });
});

describe('wasCut', () => {
  it('only when the size limit ended the answer', () => {
    expect(wasCut({ plan: { stopReason: 'length' } })).toBe(true);
    for (const d of [undefined, null, {}, { plan: null }, { plan: {} }]) expect(wasCut(d)).toBe(false);
  });
});

describe('showsInChat', () => {
  const answer = (over: Partial<ChatMessage> = {}): ChatMessage => ({
    id: 'a',
    role: 'assistant',
    content: '',
    status: 'complete',
    createdAt: '2026-12-01T10:00:00Z',
    ...over,
  });
  const cut = { plan: { stopReason: 'length' } };

  it('keeps an answer cut while the model was still reasoning, for its note', () => {
    expect(showsInChat(answer({ details: cut }), false)).toBe(true);
    expect(showsInChat(answer(), false)).toBe(false);
    expect(showsInChat(answer({ content: '<think>penso</think>', details: { plan: {} } }), false)).toBe(false);
  });

  it('keeps everything else as before', () => {
    expect(showsInChat(answer({ content: 'Oi' }), false)).toBe(true);
    expect(showsInChat(answer({ status: 'streaming' }), false)).toBe(true);
    expect(showsInChat(answer({ role: 'user' }), false)).toBe(true);
    expect(showsInChat(answer({ meta: { type: 'image' } }), false)).toBe(true);
    expect(showsInChat(answer({ meta: null }), true)).toBe(true);
  });
});

describe('contextReport', () => {
  const base = {
    model: 'llama3.2:3b',
    modelName: 'Llama 3.2 3B',
    runtime: 'llamaCpp' as const,
    contextWindow: 8192,
    contextAuto: false,
    modelMaxContext: 131072,
    systemTokens: 800,
    messageTokens: 1500,
    reservedTokens: 1024,
    freeTokens: 3668,
    messagesIncluded: 4,
    messagesTotal: 40,
    lastMeasuredPromptTokens: null,
    estimated: true,
    member: 'main',
    summaryTokens: 0,
    compaction: null,
    uncompactedTokens: 2300,
    autoCompactAt: 6553,
    autoPaused: false,
    canCompact: true,
  };
  it('says when the automatic compaction starts', () => {
    expect(contextReport(base)).toContain('Compacta sozinho acima de 6.553 tokens');
  });
  it('shows what is compacted, before and after', () => {
    const r = contextReport({
      ...base,
      summaryTokens: 1200,
      uncompactedTokens: 9800,
      compaction: {
        id: 'c',
        conversationId: 'x',
        member: 'main',
        model: 'llama3.2:3b',
        throughMessageId: 'm',
        messageCount: 36,
        summary: 'resumo',
        cutoff: false,
        tokensBefore: 7000,
        tokensAfter: 1200,
        automatic: true,
        noticeMessageId: null,
        createdAt: '2026-11-01T00:00:00Z',
        undoneAt: null,
      },
    });
    expect(r).toContain('36 mensagens antigas compactadas (automático)');
    expect(r).toContain('Resumo das mensagens antigas: 1.200');
    expect(r).toContain('Sem compactar: 9.800');
  });
  it('says a cloud model uses its whole window', () => {
    const r = contextReport({
      ...base,
      runtime: 'cloud',
      contextAuto: true,
      contextWindow: 795_600,
      modelMaxContext: 1_000_000,
    });
    expect(r).toContain('· máximo do modelo');
    expect(r).not.toContain('aumente em Ajustes');
  });
});

describe('messageTime', () => {
  it('shows the hour and, for an answer, how long it took', () => {
    const at = new Date(2026, 10, 4, 14, 32, 5).toISOString();
    expect(messageTime(at)).toBe('14:32');
    expect(messageTime(at, 12_400)).toBe('14:32 · 12 s');
    expect(messageTime(at, 75_000)).toBe('14:32 · 1 min 15 s');
    expect(messageTime('não é data')).toBeNull();
  });
});

describe('answerModel', () => {
  it('names the model and where it ran', () => {
    expect(answerModel({ model: 'llamacpp:gemma3-12b/q4_k_m', locality: 'LOCAL' })).toBe('gemma3-12b · local');
    expect(answerModel({ model: 'cloud:openrouter/deepseek/deepseek-v4-pro', locality: 'CLOUD' })).toBe(
      'deepseek-v4-pro · ☁ nuvem',
    );
    expect(answerModel({ model: null })).toBeNull();
    expect(answerModel(undefined)).toBeNull();
  });
});
