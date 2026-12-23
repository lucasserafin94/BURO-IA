import { useEffect, useState } from 'react';
import { Icon } from './Icon';

/** "4 s", "1 min 12 s". */
export function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s} s`;
  return `${Math.floor(s / 60)} min ${s % 60} s`;
}

/**
 * Small line under a message: when it was sent ("14:32") and, for an
 * answer, how long it took ("14:32 · 12 s"). `null` when the date is bad.
 */
export function messageTime(createdAt: string, latencyMs?: number | null): string | null {
  const d = new Date(createdAt);
  if (Number.isNaN(d.getTime())) return null;
  const hm = d.toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit' });
  return latencyMs != null && latencyMs >= 0 ? `${hm} · ${formatElapsed(latencyMs)}` : hm;
}

const VERIFICATION = {
  passed: { text: 'Verificado', title: 'Uma verificação do projeto rodou depois da última mudança e passou.' },
  failed: {
    text: 'Falhou na verificação',
    title: 'Uma verificação do projeto rodou depois da última mudança e encontrou erros.',
  },
  notRun: { text: 'Não verificado', title: 'A última mudança não passou por uma verificação completa do projeto.' },
};

/** Whether the project's checks ran on what this answer changed (from the steps, not from the text). */
export function VerificationBadge({ result }: { result: keyof typeof VERIFICATION }) {
  const { text, title } = VERIFICATION[result];
  return (
    <div className={`msg-flag${result === 'failed' ? ' error' : ''}`} title={title}>
      <Icon name={result === 'passed' ? 'check' : 'info'} size={12} /> {text}
    </div>
  );
}

/**
 * What BURO is doing right now: animated mark, a short operational label
 * and the elapsed time. Shows activity, never the model's private reasoning.
 */
export function Activity({
  label,
  since,
  percent = null,
}: {
  label: string;
  since: number | null;
  /** How much of this step is done, when it is known. */
  percent?: number | null;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, []);
  return (
    <span className="activity" role="status" aria-live="polite">
      <span className="activity-mark" aria-hidden="true">
        <i />
        <i />
        <i />
        <i />
      </span>
      <span className="activity-label">{label}</span>
      {/* They change all the time: a screen reader hears the step, not the clock. */}
      {percent !== null && (
        <span className="activity-time" aria-hidden="true">
          {percent}%
        </span>
      )}
      {since !== null && (
        <span className="activity-time" aria-hidden="true">
          {formatElapsed(now - since)}
        </span>
      )}
    </span>
  );
}
