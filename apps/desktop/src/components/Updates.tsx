import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useMutation } from '@tanstack/react-query';
import type { UpdateInfo, UpdateProgress } from '@buro/shared-types';
import { api, errorMessage, UPDATE_AVAILABLE_EVENT, UPDATE_EVENT } from '../lib/ipc';
import { formatBytes } from '../lib/format';
import { Icon } from './Icon';

/** Download progress of an update the person started. */
function useUpdateProgress(): UpdateProgress | null {
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<UpdateProgress>(UPDATE_EVENT, (e) => setProgress(e.payload)).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  return progress;
}

export function progressLabel(p: UpdateProgress): string {
  if (p.status === 'installing') return 'Instalando… o BURO vai reiniciar sozinho.';
  if (p.status === 'failed') return p.error ?? 'A atualização falhou.';
  const pct = p.total ? Math.min(100, Math.round((p.done / p.total) * 100)) : null;
  return pct === null
    ? `Baixando… ${formatBytes(p.done)}`
    : `Baixando… ${pct}% (${formatBytes(p.done)} de ${formatBytes(p.total ?? 0)})`;
}

function InstallButton({ version }: { version: string }) {
  const progress = useUpdateProgress();
  const install = useMutation({ mutationFn: api.installUpdate });
  const busy = install.isPending && progress?.status !== 'failed';
  return (
    <div className="update-install">
      <button type="button" className="primary-btn small" disabled={busy} onClick={() => install.mutate()}>
        {busy ? 'Atualizando…' : `Atualizar para ${version} e reiniciar`}
      </button>
      {busy && progress && <span className="muted small">{progressLabel(progress)}</span>}
      {install.error && <div className="error-text">{errorMessage(install.error)}</div>}
    </div>
  );
}

/** Configurações → Geral → Atualizações. */
export function UpdateSettings({ enabled, onToggle }: { enabled: boolean; onToggle: (on: boolean) => void }) {
  const check = useMutation({ mutationFn: api.checkUpdate });
  const found: UpdateInfo | undefined = check.data;
  return (
    <>
      <div className="field">
        <div>
          <div className="field-label">Procurar atualizações</div>
          <div className="field-help">
            Ao abrir, o BURO pergunta ao GitHub se há uma versão nova. Nada é instalado sem você clicar, e cada
            atualização é conferida pela assinatura do BURO antes de instalar.
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={enabled}
          onChange={(e) => onToggle(e.target.checked)}
          aria-label="Procurar atualizações"
        />
      </div>
      <div className="update-check">
        <button type="button" className="ghost-btn small" disabled={check.isPending} onClick={() => check.mutate()}>
          {check.isPending ? 'Procurando…' : 'Procurar agora'}
        </button>
        {found && !found.version && (
          <span className="muted small">Você já está na versão mais nova ({found.currentVersion}).</span>
        )}
        {check.error && <div className="error-text">{errorMessage(check.error)}</div>}
      </div>
      {found?.version && (
        <div className="notice-card update-card">
          <div>
            <strong>BURO {found.version}</strong> está disponível (você tem a {found.currentVersion}).
          </div>
          {found.notes && <div className="update-notes">{found.notes}</div>}
          <InstallButton version={found.version} />
        </div>
      )}
    </>
  );
}

/** Thin bar at the top when the check at launch found a new version. */
export function UpdateBanner() {
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [dismissed, setDismissed] = useState(false);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<UpdateInfo>(UPDATE_AVAILABLE_EVENT, (e) => setUpdate(e.payload)).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  if (!update?.version || dismissed) return null;
  return (
    <div className="update-banner" role="status">
      <Icon name="download" size={14} />
      <span>
        Nova versão do BURO: <strong>{update.version}</strong>
      </span>
      <InstallButton version={update.version} />
      <button type="button" className="ip-link" onClick={() => setDismissed(true)}>
        Depois
      </button>
    </div>
  );
}
