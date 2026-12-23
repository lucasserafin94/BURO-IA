import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import type { AgentDelegation, Message, MessageMeta } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes } from '../lib/format';
import { selectDownloadFor, useDownloads } from '../store/ui';
import { DownloadProgress } from './models';
import { Markdown } from './Markdown';
import { Icon } from './Icon';

type DelegateMeta = Extract<MessageMeta, { type: 'delegateLocal' }>;

/** "Rodar no modelo local?": the cloud model's agent work offered to a model
 *  of this computer, which the cloud model then checks. */
export function DelegateLocalCard({ message, meta }: { message: Message; meta: DelegateMeta }) {
  const qc = useQueryClient();
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const download = useDownloads((s) => selectDownloadFor(s.byId, meta.executor.ref));
  const resolve = useMutation({
    mutationFn: (choice: 'local' | 'cloud') => api.resolveDelegateLocal(meta.pendingId, choice, remember),
    onSuccess: () => {
      setError(null);
      if (remember) void qc.invalidateQueries({ queryKey: qk.settings });
    },
    onError: (e) => setError(errorMessage(e)),
  });
  const { executor, reviewer } = meta;
  const active = !!download && ['queued', 'downloading', 'verifying'].includes(download.status);
  const downloading = meta.status === 'downloading' && (active || download?.status === 'completed');
  const busy = resolve.isPending;
  return (
    <div className="msg notice install-card delegate-card">
      <Icon name="chip" size={16} />
      <div className="install-body">
        <Markdown text={message.content} />
        {meta.status === 'branched' ? (
          <div className="install-done-line muted-line">
            Este pedido ficou na conversa original. Para fazê-lo aqui, envie a mensagem de novo.
          </div>
        ) : meta.status === 'resumed' ? (
          <div className="install-done-line">
            <Icon name="check" size={14} /> Rodando no {executor.name}; o {reviewer.name} confere no fim.
          </div>
        ) : meta.status === 'cloud' ? (
          <div className="install-done-line muted-line">Ok, o {reviewer.name} faz o trabalho na nuvem.</div>
        ) : downloading && download ? (
          <div className="install-progress">
            <DownloadProgress d={download} />
            <div className="muted small">Quando terminar, o pedido roda no {executor.name}.</div>
          </div>
        ) : (
          <>
            <div className="install-actions">
              <button
                type="button"
                className="primary-btn"
                disabled={busy || meta.pendingId === ''}
                onClick={() => resolve.mutate('local')}
              >
                {executor.installed
                  ? `Rodar no ${executor.name}`
                  : `Baixar ${executor.name} (${formatBytes(executor.downloadSize)}) e rodar`}
              </button>
              <button
                type="button"
                className="ghost-btn"
                disabled={busy || meta.pendingId === ''}
                onClick={() => resolve.mutate('cloud')}
              >
                Usar a nuvem
              </button>
            </div>
            <label className="toggle-inline small">
              <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
              Lembrar minha escolha
            </label>
            {download?.status === 'failed' && <div className="error-text">{download.error}</div>}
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

const VERDICT: Record<AgentDelegation['verdict'], string> = {
  running: 'conferindo…',
  approved: 'aprovado',
  fixed: 'corrigido e aprovado',
  rejected: 'reprovado',
  failed: 'não conferido',
  unchecked: 'não conferido',
};

/** "Feito no <local> · conferido por <cloud>: aprovado", under a delegated answer. */
export function DelegationBadge({ message, delegation }: { message: Message; delegation: AgentDelegation }) {
  const [error, setError] = useState<string | null>(null);
  const redo = useMutation({
    mutationFn: () => api.redoAgentInCloud(message.conversationId, message.id),
    onError: (e) => setError(errorMessage(e)),
  });
  const d = delegation;
  const rejected = d.verdict === 'rejected';
  const failed = d.verdict === 'failed';
  const redoable = rejected || failed;
  return (
    <div className={`delegation-badge verdict-${d.verdict}`}>
      <div className="delegation-line small">
        <Icon name={redoable ? 'info' : 'check'} size={13} />{' '}
        {failed ? (
          <>
            O {d.executor} falhou · <b>{VERDICT[d.verdict]}</b>
          </>
        ) : (
          <>
            Feito no {d.executor} · conferido por {d.reviewer}: <b>{VERDICT[d.verdict]}</b>
          </>
        )}
        {d.rounds > 1 && <span className="muted"> · {d.rounds} tentativas</span>}
      </div>
      {d.note && <div className="muted small">{d.note}</div>}
      {redoable && d.problems.length > 0 && (
        <ul className="delegation-problems small" aria-label="Problemas encontrados">
          {d.problems.map((p, i) => (
            <li key={i}>{p}</li>
          ))}
        </ul>
      )}
      {redoable && !d.redone && !redo.isSuccess && (
        <button type="button" className="ghost-btn small" disabled={redo.isPending} onClick={() => redo.mutate()}>
          Refazer na nuvem
        </button>
      )}
      {redoable && (d.redone || redo.isSuccess) && <div className="muted small">Refazendo com o {d.reviewer}.</div>}
      {error && (
        <div className="error-text" role="alert">
          {error}
        </div>
      )}
    </div>
  );
}
