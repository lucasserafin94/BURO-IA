import { useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import type { MediaCancelReason, Message, MessageMeta } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { formatBytes } from '../lib/format';
import { Markdown } from './Markdown';
import { Icon } from './Icon';

type ConfirmMeta = Extract<MessageMeta, { type: 'confirmMedia' }>;

const NOUN: Record<ConfirmMeta['kind'], string> = {
  image: 'a imagem',
  imageEdit: 'a edição',
  video: 'o vídeo',
};

/** "Quer que eu gere…?": an image, edit or video (or the model it needs)
 *  only starts after a click. "Só responder" answers the message instead. */
export function MediaConfirmCard({ message, meta, busy }: { message: Message; meta: ConfirmMeta; busy: boolean }) {
  const [error, setError] = useState<string | null>(null);
  const resolve = useMutation({
    mutationFn: (choice: 'generate' | 'chat') => api.resolveMediaConfirm(meta.pendingId, choice),
    onSuccess: () => setError(null),
    onError: (e) => setError(errorMessage(e)),
  });
  const disabled = busy || resolve.isPending || meta.pendingId === '';
  const download = meta.needsDownload ?? null;
  return (
    <div className="msg notice install-card media-confirm-card">
      <Icon name="info" size={16} />
      <div className="install-body">
        <Markdown text={message.content} />
        {meta.status === 'branched' ? (
          <div className="install-done-line muted-line">
            Este pedido ficou na conversa original. Para fazê-lo aqui, envie a mensagem de novo.
          </div>
        ) : meta.status === 'accepted' ? (
          <div className="install-done-line">
            <Icon name="check" size={14} /> Ok, criando {NOUN[meta.kind]}.
          </div>
        ) : meta.status === 'answered' ? (
          <div className="install-done-line muted-line">Ok, respondi sem gerar nada.</div>
        ) : meta.status === 'declined' ? (
          <div className="install-done-line muted-line">Nada foi gerado.</div>
        ) : (
          <>
            <div className="install-actions">
              <button
                type="button"
                className="primary-btn"
                disabled={disabled}
                onClick={() => resolve.mutate('generate')}
              >
                {download
                  ? download.size > 0
                    ? `Baixar e gerar (${formatBytes(download.size)})`
                    : 'Baixar e gerar'
                  : 'Gerar'}
              </button>
              {!meta.remote && (
                <button type="button" className="ghost-btn" disabled={disabled} onClick={() => resolve.mutate('chat')}>
                  Só responder
                </button>
              )}
            </div>
            {busy && <div className="muted small">Espere a resposta atual terminar para escolher.</div>}
          </>
        )}
        {error && (
          <div className="error-text" role="alert">
            {error}
          </div>
        )}
      </div>
    </div>
  );
}

/** Why a generation was cancelled, as the backend writes it in the message. */
export function cancelledText(video: boolean, reason: MediaCancelReason | undefined): string {
  const noun = video ? 'vídeo' : 'imagem';
  switch (reason) {
    case 'stop':
      return `Geração de ${noun} cancelada porque você clicou em Parar.`;
    case 'newMessage':
      return `Geração de ${noun} cancelada porque chegou uma nova mensagem.`;
    case 'appClosed':
      return `Geração de ${noun} interrompida porque o app foi fechado.`;
    default:
      return `Geração de ${noun} cancelada.`;
  }
}

/** "Responder à mensagem" under a cancelled image or video: the message is
 *  answered as plain chat (nothing is generated). */
export function AnswerInsteadButton({
  conversationId,
  userMessageId,
  busy,
}: {
  conversationId: string;
  userMessageId: string;
  busy: boolean;
}) {
  const [error, setError] = useState<string | null>(null);
  const answer = useMutation({
    mutationFn: () => api.answerAsChat(conversationId, userMessageId),
    onSuccess: () => setError(null),
    onError: (e) => setError(errorMessage(e)),
  });
  return (
    <div className="image-actions">
      <button
        type="button"
        className="ghost-btn small"
        disabled={busy || answer.isPending || answer.isSuccess}
        onClick={() => answer.mutate()}
      >
        Responder à mensagem
      </button>
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}
