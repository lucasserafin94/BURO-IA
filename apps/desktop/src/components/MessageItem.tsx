import { useState } from 'react';
import type { Message } from '@buro/shared-types';
import { Markdown } from './Markdown';
import { Icon } from './Icon';
import { splitThinking } from '../lib/think';
import { formatDuration } from '../lib/format';

interface Props {
  message: Message;
  /** Live text while streaming (overrides stored content). */
  liveText?: string;
  streaming?: boolean;
  showDetails: boolean;
}

function Thinking({ text, open }: { text: string; open: boolean }) {
  const [expanded, setExpanded] = useState(false);
  if (!text) return null;
  return (
    <div className="thinking">
      <button type="button" className="thinking-toggle" onClick={() => setExpanded((v) => !v)}>
        <Icon name={expanded ? 'chevronDown' : 'chevronRight'} size={14} />
        {open ? 'Pensando…' : 'Raciocínio'}
      </button>
      {expanded && <div className="thinking-body">{text}</div>}
    </div>
  );
}

function Details({ message }: { message: Message }) {
  const e = message.execution;
  if (!e) return null;
  const tps =
    e.completionTokens && e.latencyMs && e.latencyMs > 0
      ? (e.completionTokens / (e.latencyMs / 1000)).toFixed(1)
      : null;
  return (
    <dl className="msg-details">
      {e.model && (
        <>
          <dt>Modelo</dt>
          <dd>{e.model}</dd>
        </>
      )}
      {e.runtime && (
        <>
          <dt>Runtime</dt>
          <dd>{e.runtime}</dd>
        </>
      )}
      <dt>Execução</dt>
      <dd>
        <span className="badge local">{e.locality === 'LOCAL' ? 'LOCAL' : 'CLOUD'}</span>
      </dd>
      {e.completionTokens !== null && (
        <>
          <dt>Tokens</dt>
          <dd>
            {e.promptTokens ?? '—'} entrada · {e.completionTokens} saída{tps ? ` · ${tps} tok/s` : ''}
          </dd>
        </>
      )}
      <dt>Latência</dt>
      <dd>
        {formatDuration(e.latencyMs)}
        {e.firstTokenMs !== null ? ` (primeiro token ${formatDuration(e.firstTokenMs)})` : ''}
      </dd>
      {e.error && (
        <>
          <dt>Erro</dt>
          <dd>{e.error}</dd>
        </>
      )}
    </dl>
  );
}

export function MessageItem({ message, liveText, streaming, showDetails }: Props) {
  if (message.role === 'user') {
    return (
      <div className="msg user">
        <div className="bubble">{message.content}</div>
      </div>
    );
  }
  if (message.role === 'notice') {
    return (
      <div className="msg notice">
        <Icon name="info" size={16} />
        <Markdown text={message.content} />
      </div>
    );
  }
  const content = liveText ?? message.content;
  const { thinking, answer, thinkingOpen } = splitThinking(content);
  return (
    <div className="msg assistant">
      <Thinking text={thinking} open={!!streaming && thinkingOpen} />
      {answer ? (
        <Markdown text={answer} />
      ) : (
        streaming && !thinkingOpen && <span className="typing" aria-label="Gerando resposta" />
      )}
      {streaming && answer && <span className="cursor" aria-hidden="true" />}
      {!streaming && message.status === 'cancelled' && <div className="msg-flag">Resposta interrompida</div>}
      {!streaming && message.status === 'error' && <div className="msg-flag error">A resposta falhou</div>}
      {showDetails && !streaming && <Details message={message} />}
    </div>
  );
}
