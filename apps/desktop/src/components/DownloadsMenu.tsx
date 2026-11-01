import { useEffect, useRef, useState } from 'react';
import type { DownloadState } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { useDownloads } from '../store/ui';
import { Icon } from './Icon';
import { DownloadProgress } from './models';

const ACTIVE = new Set<DownloadState['status']>(['queued', 'downloading', 'verifying']);

const DONE_LABEL: Partial<Record<DownloadState['status'], string>> = {
  completed: 'Concluído',
  failed: 'Falhou',
  cancelled: 'Cancelado',
};

export function isActiveDownload(d: DownloadState): boolean {
  return ACTIVE.has(d.status);
}

/** Overall progress (0–100) of the active downloads, by bytes. */
export function overallPercent(active: DownloadState[]): number {
  const total = active.reduce((n, d) => n + d.totalBytes, 0);
  if (total <= 0) return 0;
  const done = active.reduce((n, d) => n + Math.min(d.completedBytes, d.totalBytes), 0);
  return Math.round((done / total) * 100);
}

/** Header button with a small panel listing what BURO is downloading. */
export function DownloadsMenu() {
  const byId = useDownloads((s) => s.byId);
  const setAll = useDownloads((s) => s.setAll);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const wrap = useRef<HTMLDivElement>(null);

  const all = Object.values(byId).sort((a, b) => b.startedAt.localeCompare(a.startedAt));
  const active = all.filter(isActiveDownload);
  const finished = all.filter((d) => !isActiveDownload(d));
  const pct = overallPercent(active);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const cancel = (id: string) => api.cancelDownload(id).catch((e) => setError(errorMessage(e)));
  const clear = async () => {
    try {
      await api.clearFinishedDownloads();
      setAll(await api.listDownloads());
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const title = active.length > 0 ? `Downloads: ${active.length} em andamento (${pct}%)` : 'Downloads';
  return (
    <div className="menu-wrap" ref={wrap}>
      <button
        type="button"
        className={`icon-btn dl-btn${open ? ' active' : ''}${active.length > 0 ? ' busy' : ''}`}
        onClick={() => setOpen((v) => !v)}
        aria-label={title}
        aria-haspopup="dialog"
        aria-expanded={open}
        title={title}
      >
        <Icon name="download" />
        {active.length > 0 && (
          <span className="dl-ring" style={{ ['--pct' as string]: `${pct}%` }} aria-hidden="true" />
        )}
        {active.length > 1 && <span className="dl-count">{active.length}</span>}
      </button>
      {open && (
        <div className="menu dl-menu" role="dialog" aria-label="Downloads">
          <div className="dl-menu-head">
            <strong>Downloads</strong>
            {finished.length > 0 && (
              <button type="button" className="ghost-btn small" onClick={() => void clear()}>
                Limpar concluídos
              </button>
            )}
          </div>
          {all.length === 0 && <div className="dl-empty">Nenhum download agora.</div>}
          {active.map((d) => (
            <div key={d.id} className="dl-item">
              <div className="dl-item-head">
                <span className="dl-name" title={d.modelRef}>
                  {d.modelId ?? d.modelRef}
                </span>
                <button
                  type="button"
                  className="icon-btn tiny"
                  onClick={() => void cancel(d.id)}
                  aria-label={`Cancelar download de ${d.modelId ?? d.modelRef}`}
                  title="Cancelar"
                >
                  <Icon name="x" size={14} />
                </button>
              </div>
              <DownloadProgress d={d} />
            </div>
          ))}
          {finished.slice(0, 5).map((d) => (
            <div key={d.id} className={`dl-item dl-done dl-${d.status}`}>
              <div className="dl-item-head">
                <span className="dl-name" title={d.modelRef}>
                  {d.modelId ?? d.modelRef}
                </span>
                <span className="dl-state">{DONE_LABEL[d.status]}</span>
              </div>
              {d.status === 'failed' && d.error && <div className="dl-error">{d.error}</div>}
            </div>
          ))}
          {error && <div className="error-text">{error}</div>}
        </div>
      )}
    </div>
  );
}
