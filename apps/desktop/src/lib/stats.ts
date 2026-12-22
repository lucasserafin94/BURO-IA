import type { AnswerPlanExtras, Execution, Message } from '@buro/shared-types';

/** What was measured of an answer; `null` = not known, so not shown. */
export interface AnswerSpeed {
  /** Tokens written per second, without the loading and the reading before them. */
  writing: number | null;
  /** Prompt tokens read per second. */
  reading: number | null;
  /** Prompt tokens the engine still had from the turn before. */
  reused: number | null;
}

/** What the backend adds to the stored plan of an answer. */
export function planExtras(plan: unknown): AnswerPlanExtras {
  return typeof plan === 'object' && plan !== null ? plan : {};
}

const perSecond = (tokens: number, us: number) => (tokens > 0 && us > 0 ? tokens / (us / 1_000_000) : null);

/**
 * An answer whose tokens can be divided by the time after its first token.
 * Not an agent turn: that time includes the tools and the wait for a yes.
 * Not when the count is far more than the text has (a token is 3 to 4
 * letters): the model also wrote reasoning that did not come with it, before
 * the first token, and the division would tell a speed that never was.
 */
function timedByText(m: Pick<Message, 'content' | 'meta'>, tokens: number): boolean {
  return m.meta?.type !== 'agent' && tokens * 2 <= m.content.length;
}

/**
 * The engine's own timings. An answer stored before they existed (or from a
 * provider that sends none) divides by the time after its first token; with
 * neither, there is no speed to show.
 */
export function answerSpeed(m: Pick<Message, 'content' | 'meta'>, e: Execution): AnswerSpeed {
  const { timings } = planExtras(e.plan);
  if (timings) {
    return {
      writing: perSecond(timings.generatedTokens, timings.generationUs),
      reading: perSecond(timings.promptTokens, timings.promptUs),
      reused: timings.cachedTokens > 0 ? timings.cachedTokens : null,
    };
  }
  const writing =
    e.completionTokens !== null && e.latencyMs !== null && e.firstTokenMs !== null && timedByText(m, e.completionTokens)
      ? perSecond(e.completionTokens, (e.latencyMs - e.firstTokenMs) * 1000)
      : null;
  return { writing, reading: null, reused: null };
}

/** The size limit ended the answer before the model did. */
export function wasCut(e: Execution | null): boolean {
  return planExtras(e?.plan).stopReason === 'length';
}

const number = (n: number) => n.toLocaleString('pt-BR', { maximumFractionDigits: n < 100 ? 1 : 0 });

/** "42,3 tokens/s · leitura a 1.250 tokens/s · 2.000 tokens reaproveitados", or `null`. */
export function speedText(m: Pick<Message, 'content' | 'meta'>, e: Execution): string | null {
  const s = answerSpeed(m, e);
  const parts = [
    s.writing !== null && `${number(s.writing)} tokens/s`,
    s.reading !== null && `leitura a ${number(s.reading)} tokens/s`,
    s.reused !== null && `${number(s.reused)} tokens reaproveitados`,
  ].filter((p) => p !== false);
  return parts.length > 0 ? parts.join(' · ') : null;
}
