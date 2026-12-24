import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import type { CatalogEntry, DownloadState, HardwareView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import {
  CAPABILITY_LABEL,
  PLACEMENT_LABEL,
  RATING_LABEL,
  REASON_LABEL,
  TIER_LABEL,
  formatBytes,
  formatEta,
  formatMemory,
  formatParams,
  formatSpeed,
} from '../lib/format';
import { selectDownloadFor, useDownloads } from '../store/ui';
import { Icon } from './Icon';

export function HardwareCard({ hw }: { hw: HardwareView }) {
  const p = hw.profile;
  const gpu = p.gpus.find((g) => !g.integrated) ?? p.gpus[0];
  const main = p.storage.slice().sort((a, b) => b.available - a.available)[0];
  return (
    <div className="hw-card">
      <div className="hw-grid">
        <div>
          <span className="hw-label">Placa de vídeo</span>
          <strong>{gpu ? gpu.model : 'Nenhuma GPU dedicada'}</strong>
          {gpu?.vramTotal ? (
            <span className="hw-sub">
              {formatMemory(gpu.vramTotal)} {gpu.unifiedMemory ? 'de memória unificada' : 'de VRAM'}
            </span>
          ) : null}
        </div>
        <div>
          <span className="hw-label">Processador</span>
          <strong>{p.cpu.brand}</strong>
          <span className="hw-sub">{p.cpu.threads} threads</span>
        </div>
        <div>
          <span className="hw-label">Memória</span>
          <strong>{formatMemory(p.ramTotal)}</strong>
          <span className="hw-sub">{formatMemory(p.ramAvailable)} livres</span>
        </div>
        <div>
          <span className="hw-label">Armazenamento livre</span>
          <strong>{main ? formatBytes(main.available, 0) : '—'}</strong>
          <span className="hw-sub">{main?.mountPoint}</span>
        </div>
      </div>
      <div className={`hw-status tier-${hw.tier}`}>
        <span className="dot" />
        {TIER_LABEL[hw.tier]}
      </div>
    </div>
  );
}

export function RatingBadge({ rating }: { rating: CatalogEntry['recommendation']['rating'] }) {
  return <span className={`rating rating-${rating}`}>{RATING_LABEL[rating]}</span>;
}

export function DownloadProgress({ d }: { d: DownloadState }) {
  const pct = d.totalBytes > 0 ? Math.min(100, (d.completedBytes / d.totalBytes) * 100) : 0;
  const label =
    d.status === 'queued'
      ? 'Na fila…'
      : d.phase === 'verifying partial'
        ? `Conferindo o que já foi baixado… ${Math.round(pct)}%`
        : d.status === 'verifying'
          ? 'Verificando integridade…'
          : d.phase === 'retrying'
            ? 'A conexão caiu. Tentando de novo em instantes…'
            : d.totalBytes > 0
              ? `${formatBytes(d.completedBytes)} de ${formatBytes(d.totalBytes)}`
              : 'Preparando download…';
  return (
    <div className="dl">
      <div className="dl-bar" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100}>
        <div className="dl-fill" style={{ width: `${pct}%` }} />
      </div>
      <div className="dl-meta">
        <span>{label}</span>
        <span>
          {formatSpeed(d.bytesPerSecond)} {formatEta(d.etaSeconds)}
        </span>
      </div>
    </div>
  );
}

/** Install / progress / installed control for one catalog entry. */
export function InstallControl({ entry, onInstalled }: { entry: CatalogEntry; onInstalled?: () => void }) {
  const qc = useQueryClient();
  const ref = entry.recommendation.installRef;
  const download = useDownloads((s) => selectDownloadFor(s.byId, ref));
  const upsert = useDownloads((s) => s.upsert);
  const [error, setError] = useState<string | null>(null);

  const start = useMutation({
    mutationFn: () => api.startModelDownload(ref ?? '', entry.descriptor.id),
    onSuccess: (d) => {
      setError(null);
      upsert(d);
    },
    onError: (e) => setError(errorMessage(e)),
  });

  if (entry.recommendation.installed || download?.status === 'completed') {
    return (
      <div className="install-done">
        <span className="installed-pill">
          <Icon name="check" size={14} /> Instalado
        </span>
        {onInstalled && (
          <button type="button" className="primary-btn" onClick={onInstalled}>
            Começar a conversar
          </button>
        )}
      </div>
    );
  }
  if (!ref) return <span className="muted">Disponível apenas em runtime futuro</span>;
  if (
    download &&
    (download.status === 'queued' || download.status === 'downloading' || download.status === 'verifying')
  ) {
    return (
      <div className="install-progress">
        <DownloadProgress d={download} />
        <button type="button" className="ghost-btn small" onClick={() => void api.cancelDownload(download.id)}>
          Cancelar
        </button>
      </div>
    );
  }
  const incompatible = entry.recommendation.rating === 'incompatible';
  return (
    <div className="install-idle">
      <button
        type="button"
        className="primary-btn"
        disabled={start.isPending || incompatible}
        onClick={() => {
          void qc.invalidateQueries({ queryKey: qk.installed });
          start.mutate();
        }}
      >
        <Icon name="download" size={15} />
        {download?.status === 'failed' ? 'Tentar novamente' : 'Instalar'} ·{' '}
        {formatBytes(entry.recommendation.downloadSize)}
      </button>
      {download?.status === 'cancelled' && <span className="muted">Download cancelado.</span>}
      {download?.status === 'failed' && <span className="error-text">{download.error}</span>}
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

export function ModelCard({
  entry,
  featured,
  advanced,
  onInstalled,
}: {
  entry: CatalogEntry;
  featured?: boolean;
  advanced?: boolean;
  onInstalled?: () => void;
}) {
  const d = entry.descriptor;
  const r = entry.recommendation;
  return (
    <div className={`model-card${featured ? ' featured' : ''}`}>
      <div className="model-card-head">
        <div>
          <div className="model-name">
            {d.name}
            {entry.unverified && <span className="badge warn">Não verificado</span>}
          </div>
          <div className="model-desc">{d.description}</div>
        </div>
        <RatingBadge rating={r.rating} />
      </div>
      <div className="model-facts">
        <span>{d.capabilities.map((c) => CAPABILITY_LABEL[c]).join(' · ')}</span>
        <span>{PLACEMENT_LABEL[r.placement]}</span>
        <span>Download {formatBytes(r.downloadSize)}</span>
      </div>
      {advanced && (
        <dl className="model-adv">
          <dt>Referência</dt>
          <dd>{r.installRef ?? '—'}</dd>
          <dt>Variante</dt>
          <dd>
            {d.variants.find((v) => v.id === r.variantId)?.quantization} ({r.variantLabel})
          </dd>
          <dt>Parâmetros</dt>
          <dd>
            {formatParams(d.parameters)}
            {d.activeParameters ? ` (${formatParams(d.activeParameters)} ativos)` : ''}
          </dd>
          <dt>Memória estimada</dt>
          <dd>{formatBytes(r.memoryRequired)}</dd>
          <dt>Contexto</dt>
          <dd>{d.contextLength.toLocaleString('pt-BR')} tokens</dd>
          <dt>Licença</dt>
          <dd>{d.license.name}</dd>
          <dt>Motivos</dt>
          <dd>{r.reasons.map((x) => REASON_LABEL[x]).join(', ') || '—'}</dd>
          <dt>Pontuação</dt>
          <dd>{r.score.toFixed(0)}</dd>
        </dl>
      )}
      <InstallControl entry={entry} onInstalled={onInstalled} />
    </div>
  );
}
