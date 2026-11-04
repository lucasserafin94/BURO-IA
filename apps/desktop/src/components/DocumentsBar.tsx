import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ConversationDocument } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes } from '../lib/format';
import { Icon } from './Icon';

const KIND_LABEL: Record<string, string> = {
  pdf: 'PDF',
  txt: 'Texto',
  md: 'Markdown',
  docx: 'Word',
};

export function documentStatusLabel(status: string, current?: number, total?: number): string {
  if (status === 'indexing') {
    if (current !== undefined && total !== undefined && total > 0) {
      return `Indexando ${current}/${total}`;
    }
    return 'Indexando…';
  }
  switch (status) {
    case 'ready':
      return 'Pronto';
    case 'waiting_model':
      return 'Aguardando modelo';
    case 'cancelled':
      return 'Cancelado';
    case 'error':
      return 'Erro';
    default:
      return 'Desconhecido';
  }
}

interface Props {
  conversationId: string | null;
  disabled?: boolean;
  onNeedConversation: () => Promise<string>;
}

export function DocumentsBar({ conversationId, disabled, onNeedConversation }: Props) {
  const qc = useQueryClient();
  const [error, setError] = useState<string | null>(null);
  const [live, setLive] = useState<Record<string, { current: number; total: number }>>({});
  const docs = useQuery({
    queryKey: qk.documents(conversationId ?? ''),
    queryFn: () => api.listDocuments(conversationId ?? ''),
    enabled: !!conversationId,
  });
  const waiting = (docs.data ?? []).some((d) => d.status === 'waiting_model');
  const recommended = useQuery({
    queryKey: qk.recommendations('EMBEDDINGS'),
    queryFn: () => api.getRecommendations('EMBEDDINGS'),
    enabled: waiting,
  });

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void api
      .onDocument((doc) => {
        if (doc.progressCurrent !== undefined && doc.progressTotal !== undefined) {
          setLive((cur) => ({
            ...cur,
            [doc.id]: { current: doc.progressCurrent ?? 0, total: doc.progressTotal ?? 0 },
          }));
        }
        void qc.invalidateQueries({ queryKey: qk.documents(doc.conversationId) });
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc]);

  const install = useMutation({
    mutationFn: async () => {
      const top = recommended.data?.top;
      const ref = top?.recommendation.installRef;
      if (!ref || !top) {
        throw new Error('Não há modelo de embeddings compatível com este computador.');
      }
      return api.startModelDownload(ref, top.descriptor.id);
    },
  });

  const add = async () => {
    setError(null);
    try {
      const id = conversationId ?? (await onNeedConversation());
      await api.pickDocuments(id);
      void qc.invalidateQueries({ queryKey: qk.documents(id) });
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const items = docs.data ?? [];
  const top = recommended.data?.top;

  return (
    <div className="doc-bar">
      <div className="doc-bar-head">
        <button type="button" className="ghost-btn small" onClick={() => void add()} disabled={disabled}>
          <Icon name="folder" size={14} />
          Documentos
        </button>
        {items.length === 0 && (
          <span className="doc-hint">PDF, TXT, Markdown ou Word. A consulta fica neste computador.</span>
        )}
      </div>
      {items.length > 0 && (
        <div className="file-chips">
          {items.map((doc) => (
            <DocumentChip
              key={doc.id}
              doc={doc}
              progress={live[doc.id]}
              onRemove={() => {
                void api.removeDocument(doc.id).then(() => {
                  void qc.invalidateQueries({ queryKey: qk.documents(doc.conversationId) });
                });
              }}
              onCancel={() => {
                void api.cancelDocument(doc.id).then(() => {
                  void qc.invalidateQueries({ queryKey: qk.documents(doc.conversationId) });
                });
              }}
            />
          ))}
        </div>
      )}
      {waiting && (
        <div className="doc-install">
          <p>
            Para conversar com estes arquivos, instale um modelo de embeddings local. O recomendado para português é o{' '}
            <strong>BGE-M3</strong>; o <strong>Nomic Embed Text</strong> é a opção mais leve.
            {top ? ` Sugestão para este computador: ${top.descriptor.name}.` : ''}
          </p>
          <button type="button" className="primary-btn" onClick={() => install.mutate()} disabled={install.isPending}>
            {install.isPending ? 'Iniciando…' : 'Instalar modelo e indexar'}
          </button>
          {install.isSuccess && (
            <span className="doc-hint">Baixando neste computador. A indexação começa sozinha quando terminar.</span>
          )}
          {install.isError && <span className="error-text">{errorMessage(install.error)}</span>}
        </div>
      )}
      {items.some((d) => d.truncated && d.status === 'ready') && (
        <span className="doc-hint">Só o início de um arquivo grande foi indexado.</span>
      )}
      {error && <div className="error-text">{error}</div>}
    </div>
  );
}

function DocumentChip({
  doc,
  progress,
  onRemove,
  onCancel,
}: {
  doc: ConversationDocument;
  progress?: { current: number; total: number };
  onRemove: () => void;
  onCancel: () => void;
}) {
  const label = documentStatusLabel(doc.status, progress?.current, progress?.total);
  return (
    <span className={`file-chip doc-chip status-${doc.status}`} title={doc.error ?? doc.name}>
      <Icon name="file" size={13} />
      <span className="file-chip-name">{doc.name}</span>
      <span className="file-chip-meta">
        {KIND_LABEL[doc.kind] ?? 'Documento'} · {formatBytes(doc.size)} · {label}
        {doc.status === 'ready' ? ` · ${doc.chunkCount} trechos` : ''}
      </span>
      {doc.status === 'indexing' && (
        <button
          type="button"
          className="icon-btn tiny"
          aria-label={`Cancelar indexação de ${doc.name}`}
          onClick={onCancel}
        >
          <Icon name="stop" size={12} />
        </button>
      )}
      <button type="button" className="icon-btn tiny" aria-label={`Remover ${doc.name}`} onClick={onRemove}>
        <Icon name="x" size={12} />
      </button>
    </span>
  );
}
