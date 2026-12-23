import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useMutation, useQuery } from '@tanstack/react-query';
import type { AppSettings, UpdateInfo, UpdateProgress } from '@buro/shared-types';
import { api, errorMessage, UPDATE_AVAILABLE_EVENT, UPDATE_EVENT } from '../lib/ipc';
import { formatBytes } from '../lib/format';
import { useSettingsPatch } from '../lib/settings';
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
      {install.error && (
        <div className="error-text" role="alert">
          {errorMessage(install.error)}
        </div>
      )}
    </div>
  );
}

/** Configurações → Atualizações: the version, "Atualizar agora" and the automatic options. */
export function UpdateSettings({ settings }: { settings: AppSettings }) {
  const info = useQuery({ queryKey: ['app-info'], queryFn: api.getAppInfo });
  const progress = useUpdateProgress();
  const now = useMutation({ mutationFn: api.updateNow });
  const save = useSettingsPatch();
  const installing = now.isPending && !!progress && progress.status !== 'failed';
  const latest = now.data && !now.data.version;
  return (
    <div className="settings-body">
      <h2>Atualizações</h2>
      <p className="field-help">
        Versão instalada: <strong>{info.data?.version ?? '…'}</strong>. As versões novas vêm do GitHub do BURO e cada
        uma é conferida pela assinatura do BURO antes de instalar: uma versão adulterada é recusada e nada muda.
      </p>
      <div className="update-check">
        <button type="button" className="primary-btn" disabled={now.isPending} onClick={() => now.mutate()}>
          {now.isPending ? (installing ? 'Atualizando…' : 'Procurando…') : 'Atualizar agora'}
        </button>
        {installing && progress && <span className="muted small">{progressLabel(progress)}</span>}
        {latest && now.data && (
          <span className="muted small">Você já está na versão mais nova ({now.data.currentVersion}).</span>
        )}
      </div>
      <p className="field-help">
        Procura a versão mais nova; se houver, baixa, instala e reinicia o BURO. Suas conversas e modelos ficam como
        estão. Se houver uma resposta ou uma tarefa em andamento, espere terminar.
      </p>
      {now.error && (
        <div className="error-text" role="alert">
          {errorMessage(now.error)}
        </div>
      )}
      <div className="field">
        <div>
          <div className="field-label">Procurar ao abrir</div>
          <div className="field-help">
            Ao abrir, o BURO pergunta ao GitHub se há uma versão nova e mostra um aviso no topo. É a única conexão
            automática com a internet.
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.checkUpdates}
          disabled={save.isPending}
          onChange={(e) => save.mutate({ checkUpdates: e.target.checked })}
          aria-label="Procurar atualizações ao abrir"
        />
      </div>
      <div className="field">
        <div>
          <div className="field-label">Instalar sozinho</div>
          <div className="field-help">
            Quando a procura ao abrir encontra uma versão nova, o BURO instala e reinicia sem perguntar (a assinatura é
            conferida do mesmo jeito). Se houver uma resposta ou uma tarefa em andamento, ele espera terminar.
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.checkUpdates && settings.installUpdates}
          disabled={save.isPending || !settings.checkUpdates}
          onChange={(e) => save.mutate({ installUpdates: e.target.checked })}
          aria-label="Instalar atualizações sozinho"
        />
      </div>
      {save.error && (
        <div className="error-text" role="alert">
          {errorMessage(save.error)}
        </div>
      )}
    </div>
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
