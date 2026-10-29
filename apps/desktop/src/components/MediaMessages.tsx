import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { save } from '@tauri-apps/plugin-dialog';
import type { CatalogEntry, Message, MessageMeta } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { RATING_LABEL, formatBytes, formatDuration } from '../lib/format';
import { selectDownloadFor, useDownloads, type StreamState } from '../store/ui';
import { DownloadProgress, RatingBadge } from './models';
import { Icon } from './Icon';
import { Markdown } from './Markdown';
import { Activity } from './Activity';

type InstallMeta = Extract<MessageMeta, { type: 'installRequired' }>;
type ImageMeta = Extract<MessageMeta, { type: 'image' | 'video' }>;

const USABLE = new Set(['excellent', 'good', 'compatible', 'slow']);

/**
 * Inline install offer for a missing capability. Picking a model starts the
 * download; the original request runs by itself when it finishes.
 */
export function InstallCard({ message, meta }: { message: Message; meta: InstallMeta }) {
  const qc = useQueryClient();
  const settings = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const recs = useQuery({
    queryKey: qk.recommendations(meta.capability),
    queryFn: () => api.getRecommendations(meta.capability),
  });
  const entries: CatalogEntry[] = recs.data ? [...(recs.data.top ? [recs.data.top] : []), ...recs.data.others] : [];
  const usable = entries.filter((e) => USABLE.has(e.recommendation.rating) && e.recommendation.installRef);
  const [picked, setPicked] = useState<string | null>(null);
  const chosen = usable.find((e) => e.recommendation.installRef === picked) ?? usable[0];
  const ref = meta.installRef ?? chosen?.recommendation.installRef ?? null;
  const download = useDownloads((s) => selectDownloadFor(s.byId, ref));
  const upsert = useDownloads((s) => s.upsert);
  const [error, setError] = useState<string | null>(null);

  const install = useMutation({
    mutationFn: async (always: boolean) => {
      if (!chosen?.recommendation.installRef || !settings.data) throw new Error('Nenhum modelo compatível.');
      const next = {
        ...settings.data,
        imageModel:
          meta.capability === 'IMAGE_GENERATION' ? chosen.recommendation.installRef : settings.data.imageModel,
        autoInstall: always || settings.data.autoInstall,
      };
      qc.setQueryData(qk.settings, await api.updateSettings(next));
      return api.startModelDownload(chosen.recommendation.installRef, chosen.descriptor.id);
    },
    onSuccess: (d) => {
      setError(null);
      upsert(d);
    },
    onError: (e) => setError(errorMessage(e)),
  });

  const active = download && ['queued', 'downloading', 'verifying'].includes(download.status);
  const done = meta.status === 'resumed' || download?.status === 'completed';

  return (
    <div className="msg notice install-card">
      <Icon name="download" size={16} />
      <div className="install-body">
        <Markdown text={message.content} />
        {done ? (
          <div className="install-done-line">
            <Icon name="check" size={14} /> Modelo instalado — executando seu pedido.
          </div>
        ) : active && download ? (
          <div className="install-progress">
            <DownloadProgress d={download} />
            <button type="button" className="ghost-btn small" onClick={() => void api.cancelDownload(download.id)}>
              Cancelar
            </button>
          </div>
        ) : meta.autoInstall && !download ? (
          <div className="muted small">Preparando a instalação…</div>
        ) : (
          <>
            {recs.isLoading && <div className="muted small">Procurando o melhor modelo para o seu computador…</div>}
            {recs.data && usable.length === 0 && (
              <div className="error-text">Nenhum modelo compatível com este computador foi encontrado no catálogo.</div>
            )}
            {chosen && (
              <div className="install-choice">
                <div className="install-choice-head">
                  <div>
                    <strong>{chosen.descriptor.name}</strong>
                    {chosen === usable[0] && <span className="badge local rec">Recomendado</span>}
                    <div className="model-desc">{chosen.descriptor.description}</div>
                  </div>
                  <RatingBadge rating={chosen.recommendation.rating} />
                </div>
                <div className="model-facts">
                  <span>Download {formatBytes(chosen.recommendation.downloadSize)}</span>
                  <span>{chosen.descriptor.license.name}</span>
                </div>
                {usable.length > 1 && (
                  <label className="install-select">
                    <span>Outra opção</span>
                    <select
                      value={chosen.recommendation.installRef ?? ''}
                      onChange={(e) => setPicked(e.target.value)}
                      aria-label="Escolher modelo"
                    >
                      {usable.map((e) => (
                        <option key={e.recommendation.installRef} value={e.recommendation.installRef ?? ''}>
                          {e.descriptor.name} · {e.recommendation.variantLabel} ·{' '}
                          {formatBytes(e.recommendation.downloadSize)} · {RATING_LABEL[e.recommendation.rating]}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <div className="install-actions">
                  <button
                    type="button"
                    className="primary-btn"
                    disabled={install.isPending}
                    onClick={() => install.mutate(false)}
                  >
                    <Icon name="download" size={15} /> Instalar e continuar
                  </button>
                  <button
                    type="button"
                    className="ghost-btn"
                    disabled={install.isPending}
                    onClick={() => install.mutate(true)}
                    title="Instala agora e, nas próximas vezes, instala sozinho o que faltar"
                  >
                    Sempre instalar automaticamente
                  </button>
                </div>
              </div>
            )}
            {download?.status === 'failed' && <div className="error-text">{download.error}</div>}
            {download?.status === 'cancelled' && <div className="muted small">Instalação cancelada.</div>}
          </>
        )}
        {error && <div className="error-text">{error}</div>}
      </div>
    </div>
  );
}

export function useAssetUrl(assetId: string | undefined) {
  return useQuery({
    queryKey: ['asset-data', assetId],
    queryFn: () => api.getAssetData(assetId ?? ''),
    enabled: !!assetId,
    staleTime: Infinity,
  });
}

/** Generated image with download / open actions. */
export function ImageMessage({
  message,
  meta,
  stream,
  showDetails,
}: {
  message: Message;
  meta: ImageMeta;
  stream?: StreamState;
  showDetails: boolean;
}) {
  const url = useAssetUrl(meta.status === 'done' ? meta.assetId : undefined);
  const [status, setStatus] = useState<string | null>(null);
  const live = stream?.assistantId === message.id;
  const video = meta.type === 'video';
  const noun = video ? 'vídeo' : 'imagem';

  if (live || meta.status === 'generating') {
    const p = live ? stream?.progress : null;
    const pct = p?.current && p.total ? (p.current / p.total) * 100 : null;
    return (
      <div className="msg assistant">
        <div
          className="image-frame generating"
          style={{ aspectRatio: `${meta.width ?? (video ? 16 : 1)} / ${meta.height ?? (video ? 9 : 1)}` }}
        >
          <div className="image-gen-status">
            <Activity
              label={p?.label || (video ? 'Criando seu vídeo' : 'Criando sua imagem')}
              since={stream?.startedAt ?? null}
            />
            {p?.current !== null && p?.current !== undefined && p.total ? (
              <span className="muted">
                {p.current}/{p.total}
              </span>
            ) : null}
          </div>
          {pct !== null && (
            <div className="dl-bar image-bar">
              <div className="dl-fill" style={{ width: `${pct}%` }} />
            </div>
          )}
        </div>
        {!live && <div className="msg-flag">Geração interrompida ao fechar o app.</div>}
      </div>
    );
  }
  if (meta.status !== 'done' || !meta.assetId) {
    return (
      <div className="msg assistant">
        <div className="msg-flag error">
          {meta.status === 'cancelled'
            ? `Geração de ${noun} interrompida.`
            : `Não foi possível criar ${video ? 'o' : 'a'} ${noun}. ${meta.error ?? ''}`}
        </div>
      </div>
    );
  }
  const assetId = meta.assetId;
  const download = async () => {
    try {
      const path = await save({
        defaultPath: `buro-${video ? 'video' : 'imagem'}-${message.id.slice(0, 8)}.${video ? 'webm' : 'png'}`,
        filters: [video ? { name: 'WebM', extensions: ['webm'] } : { name: 'PNG', extensions: ['png'] }],
      });
      if (!path) return;
      await api.saveAssetCopy(assetId, path);
      setStatus('Salva');
    } catch (e) {
      setStatus(errorMessage(e));
    }
    setTimeout(() => setStatus(null), 2500);
  };
  return (
    <div className="msg assistant">
      <figure className="image-frame">
        {url.data && video ? (
          <video src={url.data} controls autoPlay loop muted playsInline aria-label={meta.request ?? 'Vídeo gerado'} />
        ) : url.data ? (
          <img src={url.data} alt={meta.request ?? 'Imagem gerada'} />
        ) : (
          <div className="image-gen-status">{url.error ? errorMessage(url.error) : 'Carregando…'}</div>
        )}
      </figure>
      <div className="image-actions">
        <button type="button" className="ghost-btn small" onClick={() => void download()}>
          <Icon name="download" size={14} /> {status ?? 'Baixar'}
        </button>
        <button type="button" className="ghost-btn small" onClick={() => void api.openOutput(assetId)}>
          <Icon name="external" size={14} /> Abrir
        </button>
        <button type="button" className="ghost-btn small" onClick={() => void api.revealOutput(assetId)}>
          <Icon name="folder" size={14} /> Pasta
        </button>
        <span className="muted small">
          {meta.model}
          {meta.durationMs ? ` · ${formatDuration(meta.durationMs)}` : ''}
        </span>
      </div>
      {showDetails && (
        <dl className="msg-details">
          <dt>Pedido</dt>
          <dd>{meta.request}</dd>
          <dt>Prompt usado</dt>
          <dd>{meta.prompt}</dd>
          <dt>Tamanho</dt>
          <dd>
            {meta.width}×{meta.height} · {meta.steps} passos · seed {meta.seed}
          </dd>
          {meta.freedModels && meta.freedModels.length > 0 && (
            <>
              <dt>Memória</dt>
              <dd>Descarregou {meta.freedModels.join(', ')} da placa de vídeo para caber</dd>
            </>
          )}
        </dl>
      )}
    </div>
  );
}
