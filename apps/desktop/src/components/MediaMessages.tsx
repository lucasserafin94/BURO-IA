import { useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { CatalogEntry, Message, MessageMeta, SettingsPatch } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { RATING_LABEL, formatBytes, formatDuration } from '../lib/format';
import { selectDownloadFor, useDownloads, type StreamState } from '../store/ui';
import { DownloadProgress, RatingBadge } from './models';
import { Icon } from './Icon';
import { Markdown } from './Markdown';
import { formatElapsed } from './Activity';
import { AnswerInsteadButton, cancelledText } from './MediaConfirm';

type InstallMeta = Extract<MessageMeta, { type: 'installRequired' }>;
type ImageMeta = Extract<MessageMeta, { type: 'image' | 'video' }>;

const USABLE = new Set(['excellent', 'good', 'compatible', 'slow']);

/**
 * Inline install offer for a missing capability. Picking a model starts the
 * download; the original request runs by itself when it finishes.
 */
type GenProgress = NonNullable<StreamState['progress']>;

/** While an image or video is made: what was asked, which stage it is in
 *  (load the model → draw step by step → save), a bar that always moves,
 *  and the time left once steps are running. */
function GeneratingCard({
  video,
  request,
  progress,
  startedAt,
}: {
  video: boolean;
  request?: string;
  progress: GenProgress | null;
  startedAt: number | null;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, []);
  // When the first step arrived: the pace of the steps gives the time left.
  const firstStep = useRef<{ at: number; step: number } | null>(null);
  const cur = progress?.current ?? null;
  const total = progress?.total ?? null;
  // When the step last changed: a step stuck for a minute means a busy card.
  const lastStep = useRef(Date.now());
  useEffect(() => {
    if (cur !== null && cur > 0 && !firstStep.current) firstStep.current = { at: Date.now(), step: cur };
    lastStep.current = Date.now();
  }, [cur]);
  const drawing = cur !== null && total !== null && total > 0;
  const stage = !drawing ? 0 : cur >= total ? 2 : 1;
  const pct = drawing ? Math.min(100, (cur / total) * 100) : null;
  const f = firstStep.current;
  const left =
    drawing && f && cur > f.step && cur < total ? formatElapsed(((now - f.at) / (cur - f.step)) * (total - cur)) : null;
  const elapsed = startedAt !== null ? now - startedAt : null;
  const noun = video ? 'vídeo' : 'imagem';
  const stages = [
    'Carregando o modelo',
    drawing && stage === 1 ? `Desenhando · passo ${cur} de ${total}` : 'Desenhando',
    'Salvando',
  ];
  let hint = 'Preparando…';
  if (elapsed !== null && elapsed > 20000) {
    hint = `Na primeira vez o modelo de ${noun} é carregado na placa de vídeo; as próximas começam mais rápido.`;
  } else if (video) {
    hint = 'Vídeos levam alguns minutos.';
  }
  return (
    <div className={`gen-card${video ? ' video' : ''}`}>
      <div className="gen-head">
        <span className="activity-mark" aria-hidden="true">
          <i />
          <i />
          <i />
          <i />
        </span>
        {/* Only this is announced: the clock and the steps change all the time. */}
        <span className="gen-title" role="status">
          {video ? 'Criando seu vídeo' : 'Criando sua imagem'}
        </span>
        {elapsed !== null && <span className="gen-time">{formatElapsed(elapsed)}</span>}
      </div>
      {request && <div className="gen-request">“{request}”</div>}
      <ol className="gen-stages">
        {stages.map((label, i) => (
          <li key={label} className={i < stage ? 'done' : i === stage ? 'active' : ''}>
            <span className="gen-dot" aria-hidden="true">
              {i < stage ? '✓' : ''}
            </span>
            {label}
          </li>
        ))}
      </ol>
      <div className={`gen-bar${pct === null ? ' indeterminate' : ''}`}>
        <div className="gen-fill" style={pct === null ? undefined : { width: `${pct}%` }} />
      </div>
      {drawing && cur < total && now - lastStep.current > 60_000 && (
        <div className="gen-slow">
          Está demorando mais que o normal: outro programa (um jogo, outra IA, um emulador) pode estar usando a placa de
          vídeo. Você pode cancelar e tentar depois.
        </div>
      )}
      <div className="gen-foot">
        <span>{pct !== null ? `${Math.round(pct)}%${left ? ` · falta cerca de ${left}` : ''}` : hint}</span>
        <span className="muted">Para cancelar, use ■ na caixa de mensagem.</span>
      </div>
    </div>
  );
}

export function InstallCard({ message, meta }: { message: Message; meta: InstallMeta }) {
  const qc = useQueryClient();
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
      if (!chosen?.recommendation.installRef) throw new Error('Nenhum modelo compatível.');
      const patch: SettingsPatch = {};
      if (meta.capability === 'IMAGE_GENERATION') patch.imageModel = chosen.recommendation.installRef;
      if (always) patch.autoInstall = true;
      if (Object.keys(patch).length > 0) qc.setQueryData(qk.settings, await api.patchSettings(patch));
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
        {meta.status === 'branched' ? (
          <div className="install-done-line muted-line">
            Este pedido ficou na conversa original. Para fazê-lo aqui, envie a mensagem de novo.
          </div>
        ) : done ? (
          <div className="install-done-line">
            <Icon name="check" size={14} />{' '}
            {meta.status === 'resumed'
              ? 'Modelo instalado — executando seu pedido.'
              : 'Modelo instalado. Faço seu pedido assim que esta conversa estiver livre.'}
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
        {error && (
          <div className="error-text" role="alert">
            {error}
          </div>
        )}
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
  busy = false,
}: {
  message: Message;
  meta: ImageMeta;
  stream?: StreamState;
  showDetails: boolean;
  /** The conversation is answering: "Responder à mensagem" waits. */
  busy?: boolean;
}) {
  const url = useAssetUrl(meta.status === 'done' ? meta.assetId : undefined);
  const [status, setStatus] = useState<string | null>(null);
  const live = stream?.assistantId === message.id;
  const video = meta.type === 'video';
  const noun = video ? 'vídeo' : 'imagem';

  if (live || meta.status === 'generating') {
    return (
      <div className="msg assistant">
        <GeneratingCard
          video={video}
          request={meta.request ?? meta.prompt}
          progress={live ? (stream?.progress ?? null) : null}
          startedAt={live ? (stream?.startedAt ?? null) : null}
        />
        {!live && <div className="msg-flag">Geração interrompida ao fechar o app.</div>}
      </div>
    );
  }
  if (meta.status !== 'done' || !meta.assetId) {
    // Pressing "Parar" never answers by itself; this button does, on request.
    const answerable = meta.status === 'cancelled' && !!meta.userMessageId;
    return (
      <div className="msg assistant">
        <div className="msg-flag error">
          {meta.status === 'cancelled'
            ? cancelledText(video, meta.cancelReason)
            : `Não foi possível criar ${video ? 'o' : 'a'} ${noun}. ${meta.error ?? ''}`}
        </div>
        {answerable && meta.userMessageId && (
          <AnswerInsteadButton conversationId={message.conversationId} userMessageId={meta.userMessageId} busy={busy} />
        )}
      </div>
    );
  }
  const assetId = meta.assetId;
  const download = async () => {
    try {
      const name = `buro-${video ? 'video' : 'imagem'}-${message.id.slice(0, 8)}.${video ? 'webm' : 'png'}`;
      if (!(await api.saveAssetCopy(assetId, name))) return;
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
