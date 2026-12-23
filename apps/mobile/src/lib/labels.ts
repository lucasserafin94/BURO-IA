// Same words as the computer's app (apps/desktop/src/lib/format.ts).
import type { ChatMessage } from '@buro/protocol';
import type { AnswerPlanExtras, Capability, ContextUsage, Execution, Placement, Rating } from '@buro/shared-types';
import { visibleText } from './chat';

/** The step of a long job: "42%" while the computer reads the conversation, "passo 3 de 8" for the others. */
export function progressDetail(p: { label: string; current?: number | null; total?: number | null }): string | null {
  if (!p.total) return null;
  const current = p.current ?? 0;
  return p.label === 'Lendo a conversa'
    ? `${Math.round((100 * current) / p.total)}%`
    : `passo ${current} de ${p.total}`;
}

/** The size limit ended the answer before the model did. */
export function wasCut(details: unknown): boolean {
  const e = details as Partial<Execution> | null | undefined;
  return (e?.plan as AnswerPlanExtras | null | undefined)?.stopReason === 'length';
}

/**
 * Whether a message has a row in the chat. A finished answer without a word
 * (the computer does not send its reasoning) has none, unless it is a picture
 * or video (also a failed one) or the size limit cut it: that note is all
 * there is to read.
 */
export function showsInChat(m: ChatMessage, hasAsset: boolean): boolean {
  if (m.role !== 'assistant' || m.status !== 'complete') return true;
  const type = (m.meta as { type?: unknown } | null | undefined)?.type;
  return hasAsset || type === 'image' || type === 'video' || wasCut(m.details) || visibleText(m.content) !== '';
}

/**
 * Tokens written per second: the engine's own timing, else by the time after the first token, else unknown.
 * As on the computer (lib/stats.ts), the second is not for a turn that used tools nor for a count that
 * is far more than the text has (reasoning that did not come with it).
 */
export function writingSpeed(e: Partial<Execution>, text: string, usedTools: boolean): number | null {
  const plan = e.plan as AnswerPlanExtras | null | undefined;
  const t = plan?.timings;
  if (t) return t.generatedTokens > 0 && t.generationUs > 0 ? t.generatedTokens / (t.generationUs / 1_000_000) : null;
  const ms = e.latencyMs != null && e.firstTokenMs != null ? e.latencyMs - e.firstTokenMs : 0;
  if (usedTools || (e.completionTokens ?? 0) * 2 > text.length) return null;
  return e.completionTokens && ms > 0 ? e.completionTokens / (ms / 1000) : null;
}

export const RATING_LABEL: Record<Rating, string> = {
  excellent: 'Excelente',
  good: 'Boa',
  compatible: 'Compatível',
  slow: 'Lenta',
  notRecommended: 'Não recomendada',
  incompatible: 'Incompatível',
};

export const PLACEMENT_LABEL: Record<Placement, string> = {
  gpu: 'Roda na placa de vídeo',
  hybrid: 'Divide entre placa de vídeo e memória',
  cpu: 'Roda no processador',
  none: 'Não cabe neste computador',
};

export const CAPABILITY_LABEL: Record<Capability, string> = {
  CHAT: 'Conversa',
  REASONING: 'Raciocínio',
  CODING: 'Código',
  TOOLS: 'Ferramentas',
  VISION: 'Visão',
  IMAGE_GENERATION: 'Imagem',
  IMAGE_EDITING: 'Edição de imagem',
  SPEECH_TO_TEXT: 'Transcrição',
  TEXT_TO_SPEECH: 'Voz',
  VIDEO_GENERATION: 'Vídeo',
  EMBEDDINGS: 'Embeddings',
  RERANKING: 'Reranking',
  BROWSER_AGENT: 'Navegador',
  COMPUTER_USE: 'Controle do PC',
  WEB_SEARCH: 'Pesquisa web',
};

/** The computer's "Descobrir" categories, plus natural voices. */
export const CATEGORIES: { cap: Capability; label: string }[] = [
  { cap: 'CHAT', label: 'Conversa' },
  { cap: 'REASONING', label: 'Raciocínio' },
  { cap: 'CODING', label: 'Código' },
  { cap: 'VISION', label: 'Visão' },
  { cap: 'IMAGE_GENERATION', label: 'Imagem' },
  { cap: 'VIDEO_GENERATION', label: 'Vídeo' },
  { cap: 'SPEECH_TO_TEXT', label: 'Transcrição' },
  { cap: 'TEXT_TO_SPEECH', label: 'Voz' },
];

const GB = 1024 ** 3;
export const size = (b: number | null | undefined) =>
  !b ? '—' : b >= GB ? `${(b / GB).toFixed(1)} GB` : `${Math.round(b / 1024 ** 2)} MB`;

/** "45 s", "2 min 10 s", "1 h 5 min". */
export function elapsed(secs: number): string {
  if (secs < 60) return `${secs} s`;
  const m = Math.floor(secs / 60);
  if (m < 60) return secs % 60 ? `${m} min ${secs % 60} s` : `${m} min`;
  return `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** The conversation's context, as on the computer's panel (also what is compacted). */
/**
 * Small line under a message, same as the computer: when it was sent
 * ("14:32") and, for an answer, how long it took ("14:32 · 12 s").
 */
export function messageTime(createdAt: string, latencyMs?: number | null): string | null {
  const d = new Date(createdAt);
  if (Number.isNaN(d.getTime())) return null;
  const hm = d.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  return latencyMs != null && latencyMs >= 0 ? `${hm} · ${elapsed(Math.floor(latencyMs / 1000))}` : hm;
}

export function contextReport(u: ContextUsage): string {
  const n = (v: number) => v.toLocaleString('pt-BR');
  const pct = (v: number) => `${Math.round((100 * v) / Math.max(1, u.contextWindow))}%`;
  const used = u.systemTokens + u.summaryTokens + u.messageTokens;
  const c = u.compaction;
  return [
    `${u.modelName ?? u.model ?? 'Modelo'}${u.runtime ? ` · ${u.runtime}` : ''}`,
    `${n(used)} de ${n(u.contextWindow)} tokens (${pct(used)})${u.estimated ? ', estimado' : ''}${
      u.contextAuto ? (u.runtime === 'cloud' ? ' · máximo do modelo' : ' · janela automática') : ''
    }`,
    '',
    `Instruções e memória: ${n(u.systemTokens)} (${pct(u.systemTokens)})`,
    `Mensagens: ${n(u.messageTokens)} (${pct(u.messageTokens)})`,
    ...(u.summaryTokens > 0 ? [`Resumo das mensagens antigas: ${n(u.summaryTokens)} (${pct(u.summaryTokens)})`] : []),
    `Reservado para a resposta: ${n(u.reservedTokens)}`,
    `Livre: ${n(u.freeTokens)}`,
    '',
    c
      ? `${c.messageCount} mensagens antigas compactadas${c.automatic ? ' (automático)' : ''}: ≈${n(c.tokensBefore)} → ≈${n(c.tokensAfter)} tokens. Sem compactar: ${n(u.uncompactedTokens)} (${pct(u.uncompactedTokens)}); agora: ${n(used)} (${pct(used)}).`
      : `${u.messagesIncluded} de ${u.messagesTotal} mensagens cabem na memória do modelo.`,
    u.autoPaused
      ? 'Compactação automática pausada: você desfez a última. "Compactar agora" volta a ligá-la.'
      : `Compacta sozinho acima de ${n(u.autoCompactAt)} tokens (80% da janela).`,
    ...(!u.contextAuto && u.modelMaxContext && u.modelMaxContext > u.contextWindow
      ? [`O modelo aceita até ${n(u.modelMaxContext)} tokens: aumente em Ajustes.`]
      : []),
  ].join('\n');
}

/**
 * "gemma3-12b · local" / "claude-sonnet-4-5 · ☁ nuvem": which model wrote an
 * answer, from its serialized execution (`details`), like the line above
 * every answer on the computer.
 */
export function answerModel(details: unknown): string | null {
  if (!details || typeof details !== 'object') return null;
  const e = details as { model?: unknown; locality?: unknown };
  if (typeof e.model !== 'string' || !e.model) return null;
  const cloud = e.locality === 'CLOUD' || e.model.startsWith('cloud:');
  const name = e.model.startsWith('cloud:')
    ? e.model.slice('cloud:'.length).split('/').pop()
    : e.model.replace(/^[a-zA-Z]+:/, '').split('/')[0];
  return `${name || e.model} · ${cloud ? '☁ nuvem' : 'local'}`;
}
