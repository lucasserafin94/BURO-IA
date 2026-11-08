import type { Message, RouteRecord, RouteSource } from '@buro/shared-types';

/** What decided a route, in words. */
export const SOURCE_LABEL: Record<RouteSource, string> = {
  rules: 'Regras',
  arbiter: 'Árbitro (modelo carregado)',
  skill: 'Skill',
  mcp: 'Servidor MCP',
  'tool-path': 'Modelo com ferramentas',
  delegation: 'Delegação (modelo local faz, nuvem confere)',
  'media-card': 'Cartão de mídia (respondido como conversa)',
  shortcut: 'Atalho (regra, sem modelo)',
};

const INTENT_LABEL: Record<string, string> = {
  conversation: 'Conversa',
  coding: 'Programação',
  reasoning: 'Raciocínio',
  imageGeneration: 'Criar imagem',
  imageEditing: 'Editar imagem',
  imageUnderstanding: 'Entender imagem',
  audioTranscription: 'Transcrever áudio',
  speechSynthesis: 'Responder em áudio',
  videoGeneration: 'Criar vídeo',
  currentInformation: 'Informação atual (web)',
  browserTask: 'Tarefa no navegador',
  computerTask: 'Tarefa no computador',
};

const SHORTCUT_LABEL: Record<string, string> = {
  clock: 'Data e hora',
  arithmetic: 'Conta',
  task: 'Tarefa ou lembrete',
  memory: 'Memória',
  appQuery: 'Abrir programa',
  vagueCreate: 'Pedido de criação incompleto',
  appAction: 'Mudar configuração',
};

export const intentLabel = (intent: string) => INTENT_LABEL[intent] ?? intent;
export const shortcutLabel = (kind: string) => SHORTCUT_LABEL[kind] ?? kind;

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null;
}

function isRoute(v: unknown): v is RouteRecord {
  return (
    isObject(v) &&
    typeof v.intent === 'string' &&
    typeof v.source === 'string' &&
    typeof v.confidence === 'number' &&
    Array.isArray(v.tools)
  );
}

/** A message's route record: in its answer's plan, or in a shortcut notice's meta. */
export function routeOf(m: Message): RouteRecord | null {
  const plan: unknown = m.execution?.plan;
  if (isObject(plan) && isRoute(plan.route)) return plan.route;
  const meta: unknown = m.meta;
  if (isObject(meta) && isRoute(meta.route)) return meta.route;
  return null;
}

export interface DebugTurn {
  /** The answer or the notice that carries the route. */
  message: Message;
  /** The question it answered (shortened), when there is one before it. */
  question: string | null;
  route: RouteRecord;
}

/** The last `limit` routed turns of a conversation, newest first. */
export function debugTurns(messages: Message[], limit = 8): DebugTurn[] {
  const out: DebugTurn[] = [];
  for (let i = messages.length - 1; i >= 0 && out.length < limit; i--) {
    const m = messages[i];
    if (!m || m.role === 'user') continue;
    const route = routeOf(m);
    if (!route) continue;
    let question: string | null = null;
    for (let j = i - 1; j >= 0; j--) {
      const q = messages[j];
      if (q?.role === 'user') {
        const t = q.content.trim().replace(/\s+/g, ' ');
        question = t.length > 60 ? `${t.slice(0, 60)}…` : t;
        break;
      }
    }
    out.push({ message: m, question, route });
  }
  return out;
}

/** "1,2 s" / "340 ms". */
export function fmtMs(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1).replace('.', ',')} s`;
}
