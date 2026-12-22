import type { AnswerPlanExtras, Execution } from '@buro/shared-types';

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
 * The engine's own timings. An answer stored before they existed (or from a
 * provider that sends none) divides by the time after its first token; with
 * neither, there is no speed to show.
 */
export function answerSpeed(e: Execution): AnswerSpeed {
  const { timings } = planExtras(e.plan);
  if (timings) {
    return {
      writing: perSecond(timings.generatedTokens, timings.generationUs),
      reading: perSecond(timings.promptTokens, timings.promptUs),
      reused: timings.cachedTokens > 0 ? timings.cachedTokens : null,
    };
  }
  const writing =
    e.completionTokens !== null && e.latencyMs !== null && e.firstTokenMs !== null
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
export function speedText(e: Execution): string | null {
  const s = answerSpeed(e);
  const parts = [
    s.writing !== null && `${number(s.writing)} tokens/s`,
    s.reading !== null && `leitura a ${number(s.reading)} tokens/s`,
    s.reused !== null && `${number(s.reused)} tokens reaproveitados`,
  ].filter((p) => p !== false);
  return parts.length > 0 ? parts.join(' · ') : null;
}
