import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AppSettings, Capability, ModelsFolderView, RoleModels } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes } from '../lib/format';
import { CloudOptions } from './ModelControls';

const folderKey = ['models-folder'] as const;

/** Where new models are saved, and the models other programs already keep there. */
export function ModelsFolder() {
  const qc = useQueryClient();
  const folder = useQuery({
    queryKey: folderKey,
    queryFn: async () => {
      const view = await api.getModelsFolder();
      void qc.invalidateQueries({ queryKey: qk.installed });
      return view;
    },
  });
  const changed = (view: ModelsFolderView | null) => {
    if (!view) return;
    qc.setQueryData(folderKey, view);
    void qc.invalidateQueries({ queryKey: qk.installed });
  };
  const choose = useMutation({ mutationFn: api.chooseModelsFolder, onSuccess: changed });
  const reset = useMutation({ mutationFn: api.resetModelsFolder, onSuccess: changed });
  const busy = choose.isPending || reset.isPending || folder.isFetching;
  const error = choose.error ?? reset.error ?? folder.error;
  const v = folder.data;
  return (
    <div className="connector-card">
      <div className="connector-title">Pasta dos modelos</div>
      {v && (
        <div className="small">
          <code>{v.folder}</code>
          {v.isDefault && <span className="muted"> (padrão)</span>}
          {v.freeBytes !== null && <span className="muted"> · {formatBytes(v.freeBytes)} livres</span>}
        </div>
      )}
      <p className="field-help">
        Os modelos de conversa novos são baixados aqui. Se a pasta já tiver modelos .gguf de outro programa (Bionic, LM
        Studio), o BURO usa os mesmos arquivos, sem copiar e sem nunca apagar. Os modelos que você já tinha continuam
        onde estão.
      </p>
      {v && !v.available && <div className="error-text">A pasta não foi encontrada. O disco está conectado?</div>}
      <div className="engine-row">
        <button type="button" className="primary-btn small" disabled={busy} onClick={() => choose.mutate()}>
          Escolher pasta…
        </button>
        <button type="button" className="ghost-btn small" disabled={busy} onClick={() => void folder.refetch()}>
          {folder.isFetching ? 'Procurando…' : 'Procurar de novo'}
        </button>
        {v && !v.isDefault && (
          <button type="button" className="ghost-btn small" disabled={busy} onClick={() => reset.mutate()}>
            Usar a pasta padrão
          </button>
        )}
      </div>
      {v && v.found > 0 && <div className="muted small">{v.found} modelo(s) de outros programas em uso.</div>}
      {v && v.skipped.length > 0 && (
        <details className="small">
          <summary>{v.skipped.length} arquivo(s) que não dá para usar</summary>
          <ul>
            {v.skipped.map((s) => (
              <li key={s.file}>
                <code>{s.file}</code>: {s.reason}
              </li>
            ))}
          </ul>
        </details>
      )}
      {error && <div className="error-text">{errorMessage(error)}</div>}
    </div>
  );
}

const ROLES: { key: keyof RoleModels; label: string; help: string; needs?: Capability; localOnly?: boolean }[] = [
  { key: 'vision', label: 'Visão', help: 'Entende as imagens que você envia.', needs: 'VISION' },
  { key: 'coding', label: 'Código', help: 'Programação e perguntas sobre código.' },
  { key: 'reasoning', label: 'Raciocínio', help: 'Contas, lógica e problemas em etapas.' },
  { key: 'agent', label: 'Agente', help: 'Age no computador. Precisa saber usar ferramentas.' },
  {
    key: 'subagent',
    label: 'Subagente',
    help: 'Faz o trabalho do agente neste computador quando o modelo principal é da nuvem, que confere no fim.',
    localOnly: true,
  },
];

/** Configurações → Modelos → Funções: one model for each kind of work. */
export function RoleModelsSettings({ settings }: { settings: AppSettings }) {
  const qc = useQueryClient();
  const { data: installed = [] } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const save = useMutation({
    mutationFn: (s: AppSettings) => api.updateSettings(s),
    onSuccess: (s) => qc.setQueryData(qk.settings, s),
  });
  const set = (patch: Partial<AppSettings>) => save.mutate({ ...settings, ...patch });
  const chat = (installed ?? []).filter((m) => m.capabilities.includes('CHAT'));
  const missing = (value: string | null, shown: string[]) =>
    value && !value.startsWith('cloud:') && !shown.includes(value) ? (
      <option value={value}>{value} (não encontrado)</option>
    ) : null;
  const names = chat.map((m) => m.name);
  return (
    <>
      <p className="field-help">
        Escolha um modelo para cada tipo de trabalho. Em &quot;Automático&quot;, o BURO decide. O modelo que você
        escolher no topo de uma conversa vale mais do que estes.
      </p>
      <div className="field">
        <div>
          <div className="field-label">Principal</div>
          <div className="field-help">Conversa e tudo o que não tiver um modelo próprio abaixo.</div>
        </div>
        <select
          aria-label="Modelo principal"
          disabled={save.isPending}
          value={settings.autoMode ? '' : (settings.chatModel ?? '')}
          onChange={(e) => set({ autoMode: !e.target.value, chatModel: e.target.value || null })}
        >
          <option value="">Automático</option>
          {!settings.autoMode && missing(settings.chatModel, names)}
          {chat.map((m) => (
            <option key={m.name} value={m.name}>
              {m.displayName}
            </option>
          ))}
          <CloudOptions />
        </select>
      </div>
      {ROLES.map((r) => {
        const { needs } = r;
        const models = needs ? chat.filter((m) => m.capabilities.includes(needs)) : chat;
        const value = settings.roleModels[r.key];
        return (
          <div key={r.key} className="field">
            <div>
              <div className="field-label">{r.label}</div>
              <div className="field-help">{r.help}</div>
            </div>
            <select
              aria-label={`Modelo de ${r.label}`}
              disabled={save.isPending}
              value={value ?? ''}
              onChange={(e) => set({ roleModels: { ...settings.roleModels, [r.key]: e.target.value || null } })}
            >
              <option value="">Automático</option>
              {missing(
                value,
                models.map((m) => m.name),
              )}
              {models.map((m) => (
                <option key={m.name} value={m.name}>
                  {m.displayName}
                </option>
              ))}
              {!r.localOnly && <CloudOptions />}
            </select>
          </div>
        );
      })}
      {save.error && <div className="error-text">{errorMessage(save.error)}</div>}
    </>
  );
}
