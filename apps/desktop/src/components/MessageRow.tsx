import { memo, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import type { Message } from '@buro/shared-types';
import { editChat, regenerateChat } from '../lib/chat';
import { useChat, useJobs, useUi } from '../store/ui';
import { ErrorBoundary } from './ErrorBoundary';
import { Icon } from './Icon';
import { MessageItem } from './MessageItem';

/** A message that cannot be drawn: its text can still be copied, and the others stay. */
function MessageError({ text, onRetry }: { text: string; onRetry: () => void }) {
  const [status, setStatus] = useState<string | null>(null);
  const copy = () =>
    navigator.clipboard.writeText(text).then(
      () => setStatus('Copiado'),
      () => setStatus('Não consegui copiar'),
    );
  return (
    <div className="msg error-banner" role="alert">
      <Icon name="alert" size={16} />
      <span>Não consegui mostrar esta mensagem.</span>
      {text && (
        <button type="button" className="ghost-btn small" onClick={() => void copy()}>
          {status ?? 'Copiar texto'}
        </button>
      )}
      <button type="button" className="ghost-btn small" onClick={onRetry}>
        Tentar de novo
      </button>
    </div>
  );
}

/**
 * One message of the conversation. Every prop keeps its identity while an
 * answer streams, and only the answer being written (`live`) reads the
 * stream: the other messages are not drawn again for each piece of text.
 */
export const MessageRow = memo(function MessageRow({
  conversationId,
  message,
  live,
  showDetails,
  author,
  busy,
  canRegenerate = false,
  canEdit = false,
  editKeepsEffects = false,
  onFork,
}: {
  conversationId: string;
  message: Message;
  /** This is the answer being written now. */
  live: boolean;
  showDetails: boolean;
  author?: string;
  busy: boolean;
  canRegenerate?: boolean;
  canEdit?: boolean;
  editKeepsEffects?: boolean;
  onFork?: (messageId: string) => void;
}) {
  const qc = useQueryClient();
  const stream = useChat((s) => (live ? s.streams[conversationId] : undefined));
  const job = useJobs((s) => s.jobs[message.id]);
  return (
    <ErrorBoundary
      name="MessageItem"
      resetKey={live ? message.id : message}
      fallback={(retry) => <MessageError text={message.content || (stream?.text ?? '')} onRetry={retry} />}
    >
      <MessageItem
        message={message}
        liveText={stream?.text}
        streaming={live}
        showDetails={showDetails}
        stream={job ?? stream}
        author={author}
        historyBusy={busy}
        onRegenerate={
          canRegenerate
            ? () => void regenerateChat(qc, conversationId, message.id, useUi.getState().modelOverride)
            : undefined
        }
        onEdit={
          canEdit
            ? (text) => void editChat(qc, conversationId, message.id, text, useUi.getState().modelOverride)
            : undefined
        }
        editKeepsEffects={editKeepsEffects}
        onFork={onFork ? () => onFork(message.id) : undefined}
      />
    </ErrorBoundary>
  );
});
