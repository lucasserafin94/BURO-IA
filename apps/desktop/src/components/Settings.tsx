import { useEffect, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AppSettings, Capability, InstalledModelView, Theme } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { CAPABILITY_LABEL, formatBytes, formatMemory } from '../lib/format';
import { useUi, type SettingsSection } from '../store/ui';
import { HardwareCard, ModelCard } from './models';
import { Icon } from './Icon';

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: 'general', label: 'Geral' },
  { id: 'models', label: 'Modelos' },
  { id: 'agents', label: 'Agentes' },
  { id: 'connections', label: 'Conexões' },
  { id: 'audio', label: 'Áudio' },
  { id: 'privacy', label: 'Privacidade' },
  { id: 'advanced', label: 'Avançado' },
];

/** Discover categories. Only text categories run in this build. */
const CATEGORIES: { cap: Capability; label: string; runnable: boolean }[] = [
  { cap: 'CHAT', label: 'Conversa', runnable: true },
  { cap: 'REASONING', label: 'Raciocínio', runnable: true },
  { cap: 'CODING', label: 'Código', runnable: true },
  { cap: 'VISION', label: 'Visão', runnable: false },
  { cap: 'IMAGE_GENERATION', label: 'Imagem', runnable: true },
  { cap: 'SPEECH_TO_TEXT', label: 'Áudio', runnable: false },
  { cap: 'VIDEO_GENERATION', label: 'Vídeo', runnable: false },
  { cap: 'EMBEDDINGS', label: 'Embeddings', runnable: false },
];

function useSettingsMutation() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.updateSettings,
    onSuccess: (s) => qc.setQueryData(qk.settings, s),
  });
}

function NotImplemented({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="not-impl">
      <span className="badge muted-badge">Ainda não implementado</span>
      <h3>{title}</h3>
      <p>{children}</p>
    </div>
  );
}

function General({ settings }: { settings: AppSettings }) {
  const save = useSettingsMutation();
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const { data: installed = [] } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const chatModels = installed.filter((m) => m.capabilities.includes('CHAT'));
  const set = (patch: Partial<AppSettings>) => save.mutate({ ...settings, ...patch });
  return (
    <div className="settings-body">
      <h2>Geral</h2>
      <div className="field">
        <div>
          <div className="field-label">Modo automático</div>
          <div className="field-help">O BURO escolhe sozinho o modelo e o motor para cada pedido.</div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.autoMode}
          onChange={(e) => set({ autoMode: e.target.checked })}
          aria-label="Modo automático"
        />
      </div>
      {!settings.autoMode && (
        <div className="field">
          <div>
            <div className="field-label">Modelo principal</div>
            <div className="field-help">Usado em todas as conversas quando o modo automático está desligado.</div>
          </div>
          <select
            value={settings.chatModel ?? ''}
            onChange={(e) => set({ chatModel: e.target.value || null })}
            aria-label="Modelo principal"
          >
            <option value="">Escolha…</option>
            {chatModels.map((m) => (
              <option key={m.name} value={m.name}>
                {m.displayName}
              </option>
            ))}
          </select>
        </div>
      )}
      <div className="field">
        <div>
          <div className="field-label">Instalar automaticamente o que faltar</div>
          <div className="field-help">
            Quando um pedido precisar de um modelo novo (por exemplo, criar imagens), o BURO instala o recomendado para
            este computador e continua sozinho, sem perguntar.
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.autoInstall}
          onChange={(e) => set({ autoInstall: e.target.checked })}
          aria-label="Instalar automaticamente"
        />
      </div>
      <div className="field">
        <div>
          <div className="field-label">Aparência</div>
        </div>
        <select value={settings.theme} onChange={(e) => set({ theme: e.target.value as Theme })} aria-label="Tema">
          <option value="system">Automático</option>
          <option value="light">Claro</option>
          <option value="dark">Escuro</option>
        </select>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Mostrar detalhes das respostas</div>
          <div className="field-help">Modelo, tokens e tempo de cada resposta.</div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.showDetails}
          onChange={(e) => set({ showDetails: e.target.checked })}
          aria-label="Mostrar detalhes"
        />
      </div>
      <h3 className="sub">Este computador</h3>
      {hw.data ? <HardwareCard hw={hw.data} /> : <div className="loading-card">Carregando…</div>}
    </div>
  );
}

function InstalledList() {
  const qc = useQueryClient();
  const { data: models = [], isLoading } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const [confirm, setConfirm] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const remove = useMutation({
    mutationFn: (m: InstalledModelView) => api.deleteModel(m.runtime, m.name),
    onSuccess: () => {
      setConfirm(null);
      void qc.invalidateQueries({ queryKey: qk.installed });
      void qc.invalidateQueries({ queryKey: ['recommendations'] });
    },
    onError: (e) => setError(errorMessage(e)),
  });
  if (isLoading) return <div className="loading-card">Carregando…</div>;
  if (models.length === 0) return <div className="empty-card">Nenhum modelo instalado. Veja a aba Descobrir.</div>;
  return (
    <div className="installed-list">
      {error && <div className="error-text">{error}</div>}
      {models.map((m) => (
        <div key={`${m.runtime}:${m.name}`} className="installed-row">
          <div>
            <div className="model-name">
              {m.displayName}
              {!m.curated && <span className="badge warn">Fora do catálogo BURO</span>}
            </div>
            <div className="model-desc">
              {m.capabilities.map((c) => CAPABILITY_LABEL[c]).join(' · ')} · {formatBytes(m.size)}
              {m.parameterSize ? ` · ${m.parameterSize}` : ''}
            </div>
          </div>
          {confirm === m.name ? (
            <div className="row-actions">
              <button type="button" className="ghost-btn small danger" onClick={() => remove.mutate(m)}>
                Remover
              </button>
              <button type="button" className="ghost-btn small" onClick={() => setConfirm(null)}>
                Cancelar
              </button>
            </div>
          ) : (
            <button
              type="button"
              className="ghost-btn small"
              disabled={m.runtime !== 'ollama'}
              onClick={() => setConfirm(m.name)}
            >
              <Icon name="trash" size={14} /> Remover
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

function Discover() {
  const [cap, setCap] = useState<Capability>('CHAT');
  const [advanced, setAdvanced] = useState(false);
  const category = CATEGORIES.find((c) => c.cap === cap);
  const { data, isLoading, error } = useQuery({
    queryKey: qk.recommendations(cap),
    queryFn: () => api.getRecommendations(cap),
  });
  const entries = data ? [...(data.top ? [data.top] : []), ...data.others] : [];
  return (
    <div>
      <div className="chips" role="tablist">
        {CATEGORIES.map((c) => (
          <button
            key={c.cap}
            type="button"
            role="tab"
            aria-selected={c.cap === cap}
            className={`chip${c.cap === cap ? ' active' : ''}`}
            onClick={() => setCap(c.cap)}
          >
            {c.label}
          </button>
        ))}
        <label className="toggle-inline right">
          <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} />
          Avançado
        </label>
      </div>
      {category && !category.runnable && (
        <div className="notice-card">
          <Icon name="info" size={15} />
          {cap === 'VISION'
            ? 'Modelos com visão podem ser instalados e usados para conversa, mas o envio de imagens ainda não está implementado.'
            : `O BURO ainda não executa ${category.label.toLowerCase()} nesta versão. O catálogo mostra o que for compatível quando existir.`}
        </div>
      )}
      {data?.freeDisk !== null && data?.freeDisk !== undefined && (
        <div className="muted small">Espaço livre para modelos: {formatBytes(data.freeDisk, 0)}</div>
      )}
      {isLoading && <div className="loading-card">Carregando catálogo…</div>}
      {error && <div className="error-text">{errorMessage(error)}</div>}
      {data && entries.length === 0 && (
        <div className="empty-card">Nenhum modelo desta categoria no catálogo ainda.</div>
      )}
      <div className="model-list">
        {entries.map((e, i) => (
          <ModelCard key={e.descriptor.id} entry={e} featured={i === 0 && !!data?.top} advanced={advanced} />
        ))}
      </div>
    </div>
  );
}

function Models() {
  const [tab, setTab] = useState<'installed' | 'discover'>('installed');
  return (
    <div className="settings-body">
      <h2>Modelos de IA</h2>
      <div className="tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'installed'}
          className={tab === 'installed' ? 'active' : ''}
          onClick={() => setTab('installed')}
        >
          Instalados
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'discover'}
          className={tab === 'discover' ? 'active' : ''}
          onClick={() => setTab('discover')}
        >
          Descobrir
        </button>
      </div>
      {tab === 'installed' ? <InstalledList /> : <Discover />}
    </div>
  );
}

function Audio({ settings }: { settings: AppSettings }) {
  const save = useSettingsMutation();
  const [path, setPath] = useState(settings.whisperBinary ?? '');
  return (
    <div className="settings-body">
      <h2>Áudio</h2>
      <div className="field">
        <div>
          <div className="field-label">whisper-cli (opcional)</div>
          <div className="field-help">
            Caminho absoluto de um whisper-cli que você instalou. Vazio usa o binário que o BURO instala. O PATH não é
            consultado.
          </div>
        </div>
        <input
          className="text-input"
          placeholder="/usr/local/bin/whisper-cli"
          value={path}
          onChange={(e) => setPath(e.target.value)}
          onBlur={() => save.mutate({ ...settings, whisperBinary: path.trim() || null })}
          aria-label="Caminho do whisper-cli"
        />
      </div>
      {save.error && <div className="error-text">{errorMessage(save.error)}</div>}
      <NotImplemented title="Leitura em voz alta">A leitura em voz alta ainda não está implementada.</NotImplemented>
    </div>
  );
}

function Privacy({ settings }: { settings: AppSettings }) {
  const { data: info } = useQuery({ queryKey: qk.appInfo, queryFn: api.getAppInfo });
  const save = useSettingsMutation();
  const [searx, setSearx] = useState(settings.searxngUrl ?? '');
  return (
    <div className="settings-body">
      <h2>Privacidade</h2>
      <div className="privacy-card">
        <span className="badge local">
          <Icon name="lock" size={12} /> LOCAL
        </span>
        <p>
          Suas conversas, arquivos e modelos ficam neste computador. O BURO não envia telemetria nem conteúdo para a
          nuvem. As únicas conexões de rede são as que você inicia: baixar modelos e (se configurado) atualizar o
          catálogo.
        </p>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Acesso à internet</div>
          <div className="field-help">
            Desligada: nada sai do computador. Limitada: pesquisa na Wikipedia (e no seu SearXNG). Total: também lê as
            páginas encontradas. Sempre local para o modelo; a pesquisa é registrada no log de auditoria.
          </div>
        </div>
        <select
          value={settings.internet}
          onChange={(e) => save.mutate({ ...settings, internet: e.target.value as AppSettings['internet'] })}
          aria-label="Acesso à internet"
        >
          <option value="off">Desligada</option>
          <option value="limited">Limitada</option>
          <option value="full">Total</option>
        </select>
      </div>
      <div className="field">
        <div>
          <div className="field-label">SearXNG (opcional)</div>
          <div className="field-help">
            Endereço de uma instância SearXNG sua, com JSON ativado, para resultados de toda a web.
          </div>
        </div>
        <input
          className="text-input"
          placeholder="http://localhost:8888"
          value={searx}
          onChange={(e) => setSearx(e.target.value)}
          onBlur={() => save.mutate({ ...settings, searxngUrl: searx.trim() || null })}
          aria-label="Endereço do SearXNG"
        />
      </div>
      {save.error && <div className="error-text">{errorMessage(save.error)}</div>}
      {info && (
        <dl className="kv">
          <dt>Banco de dados</dt>
          <dd>{info.dbPath}</dd>
          <dt>Modelos</dt>
          <dd>{info.modelsDir}</dd>
          <dt>Registros (logs)</dt>
          <dd>{info.logDir}</dd>
        </dl>
      )}
    </div>
  );
}

function Advanced({ settings }: { settings: AppSettings }) {
  const qc = useQueryClient();
  const save = useSettingsMutation();
  const runtimes = useQuery({ queryKey: qk.runtimes, queryFn: api.getRuntimeStatus });
  const loaded = useQuery({ queryKey: qk.loaded, queryFn: api.getLoadedModels, refetchInterval: 5000 });
  const info = useQuery({ queryKey: qk.appInfo, queryFn: api.getAppInfo });
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const [msg, setMsg] = useState<string | null>(null);

  const start = useMutation({
    mutationFn: api.startRuntime,
    onSettled: () => qc.invalidateQueries({ queryKey: qk.runtimes }),
    onError: (e) => setMsg(errorMessage(e)),
  });
  const redetect = useMutation({
    mutationFn: () => api.getHardwareProfile(true),
    onSuccess: (h) => qc.setQueryData(qk.hardware, h),
  });
  const updateRegistry = useMutation({
    mutationFn: api.updateRegistry,
    onSuccess: (changed) => {
      setMsg(changed ? 'Catálogo atualizado.' : 'O catálogo já está na versão mais recente.');
      void qc.invalidateQueries({ queryKey: qk.appInfo });
      void qc.invalidateQueries({ queryKey: ['recommendations'] });
    },
    onError: (e) => setMsg(errorMessage(e)),
  });

  return (
    <div className="settings-body">
      <h2>Avançado</h2>
      {msg && <div className="notice-card">{msg}</div>}
      <h3 className="sub">Motores de IA</h3>
      {runtimes.data?.map((r) => (
        <div key={r.kind} className="installed-row">
          <div>
            <div className="model-name">{r.kind === 'ollama' ? 'Ollama' : 'llama.cpp (llama-server)'}</div>
            <div className="model-desc">
              {r.running
                ? `Em execução${r.version ? ` · v${r.version}` : ''}`
                : r.installed
                  ? 'Instalado, parado'
                  : 'Não encontrado'}{' '}
              · {r.endpoint}
            </div>
          </div>
          {r.kind === 'ollama' && !r.running && r.installed && (
            <button type="button" className="ghost-btn small" onClick={() => start.mutate('ollama')}>
              Iniciar
            </button>
          )}
          {!r.installed && (
            <button type="button" className="ghost-btn small" onClick={() => void api.openRuntimeDownload(r.kind)}>
              Baixar
            </button>
          )}
        </div>
      ))}

      <h3 className="sub">Modelos na memória</h3>
      {(loaded.data ?? []).length === 0 && <div className="muted small">Nenhum modelo carregado agora.</div>}
      {loaded.data?.map((m) => (
        <div key={m.name} className="installed-row">
          <div>
            <div className="model-name">{m.name}</div>
            <div className="model-desc">
              {formatBytes(m.size)} no total · {formatBytes(m.sizeVram)} na GPU
            </div>
          </div>
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => void api.unloadModel(m.name).then(() => qc.invalidateQueries({ queryKey: qk.loaded }))}
          >
            Liberar memória
          </button>
        </div>
      ))}

      <h3 className="sub">Catálogo de modelos</h3>
      {info.data && (
        <div className="muted small">
          Versão {info.data.registryVersion} ({info.data.registryOrigin === 'bundled' ? 'embutido' : 'atualizado'}) ·{' '}
          {info.data.registryModels} modelos · {info.data.registryUpdatedAt}
        </div>
      )}
      {info.data?.registryRemoteEnabled ? (
        <div className="field">
          <div className="field-help">Atualizações vêm só do catálogo oficial assinado.</div>
          <button
            type="button"
            className="ghost-btn small"
            disabled={updateRegistry.isPending}
            onClick={() => updateRegistry.mutate()}
          >
            Verificar atualização
          </button>
        </div>
      ) : (
        info.data && (
          <div className="muted small">
            Atualização online do catálogo desativada nesta versão; o BURO usa o catálogo embutido.
          </div>
        )
      )}
      <div className="field">
        <div>
          <div className="field-label">Quando um modelo não couber na placa de vídeo</div>
          <div className="field-help">
            A RAM permite rodar modelos maiores, mas mais devagar. Você também ajusta a divisão de cada modelo no painel
            lateral, em Memória.
          </div>
        </div>
        <select
          value={settings.memoryMode}
          onChange={(e) => save.mutate({ ...settings, memoryMode: e.target.value as AppSettings['memoryMode'] })}
          aria-label="Uso da memória RAM"
        >
          <option value="ask">Perguntar antes de usar a RAM</option>
          <option value="allowRam">Usar a RAM quando precisar</option>
          <option value="gpuOnly">Só placa de vídeo</option>
        </select>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Janela de contexto</div>
          <div className="field-help">
            Quanto da conversa o modelo enxerga de uma vez. Janelas maiores lembram mais, mas usam mais memória da placa
            de vídeo. Limitada ao máximo de cada modelo.
          </div>
        </div>
        <select
          value={settings.contextWindow}
          onChange={(e) => {
            save.mutate({ ...settings, contextWindow: Number(e.target.value) });
            void qc.invalidateQueries({ queryKey: ['context'] });
          }}
          aria-label="Janela de contexto"
        >
          {[4096, 8192, 16384, 32768, 65536, 131072].map((n) => (
            <option key={n} value={n}>
              {(n / 1024).toFixed(0)}k tokens{n === 8192 ? ' (padrão)' : ''}
            </option>
          ))}
        </select>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Mostrar detalhes técnicos nas respostas</div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.showDetails}
          onChange={(e) => save.mutate({ ...settings, showDetails: e.target.checked })}
          aria-label="Detalhes técnicos"
        />
      </div>

      <h3 className="sub">Hardware (detalhes)</h3>
      <button type="button" className="ghost-btn small" onClick={() => redetect.mutate()} disabled={redetect.isPending}>
        {redetect.isPending ? 'Detectando…' : 'Detectar novamente'}
      </button>
      {hw.data && (
        <dl className="kv">
          <dt>Sistema</dt>
          <dd>
            {hw.data.profile.os.name} {hw.data.profile.os.version} · {hw.data.profile.architecture}
          </dd>
          <dt>CPU</dt>
          <dd>
            {hw.data.profile.cpu.brand} · {hw.data.profile.cpu.physicalCores ?? '?'} núcleos /{' '}
            {hw.data.profile.cpu.threads} threads
          </dd>
          <dt>RAM</dt>
          <dd>
            {formatMemory(hw.data.profile.ramTotal)} ({formatMemory(hw.data.profile.ramAvailable)} livres)
          </dd>
          {hw.data.profile.gpus.map((g, i) => (
            <div key={i} className="kv-group">
              <dt>GPU {i + 1}</dt>
              <dd>
                {g.model} · {formatMemory(g.vramTotal)}
                {g.unifiedMemory ? ' (unificada)' : ''} · backends: {g.backends.join(', ') || 'nenhum'}
                {g.driver ? ` · driver ${g.driver}` : ''}
                {g.computeCapability ? ` · CC ${g.computeCapability}` : ''}
              </dd>
            </div>
          ))}
          {hw.data.profile.storage.map((s) => (
            <div key={s.mountPoint} className="kv-group">
              <dt>Disco {s.mountPoint}</dt>
              <dd>
                {formatBytes(s.available, 0)} livres de {formatBytes(s.total, 0)}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {info.data && (
        <div className="muted small">
          BURO v{info.data.version} · dados em {info.data.dataDir}
        </div>
      )}
    </div>
  );
}

export function SettingsDialog({ settings }: { settings: AppSettings }) {
  const section = useUi((s) => s.settingsSection);
  const open = useUi((s) => s.openSettings);
  const close = useUi((s) => s.closeSettings);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && close();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [close]);

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Configurações">
        <nav className="settings-nav">
          <div className="settings-nav-title">Configurações</div>
          {SECTIONS.map((s) => (
            <button key={s.id} type="button" className={s.id === section ? 'active' : ''} onClick={() => open(s.id)}>
              {s.label}
            </button>
          ))}
        </nav>
        <div className="settings-content">
          <button type="button" className="icon-btn modal-close" onClick={close} aria-label="Fechar">
            <Icon name="x" />
          </button>
          {section === 'general' && <General settings={settings} />}
          {section === 'models' && <Models />}
          {section === 'agents' && (
            <div className="settings-body">
              <h2>Agentes</h2>
              <NotImplemented title="Agentes e ferramentas">
                Ferramentas (arquivos, navegador, terminal isolado) e servidores MCP chegam na Fase 3. O motor de
                permissões já existe no núcleo e exigirá confirmação para qualquer ação de risco.
              </NotImplemented>
            </div>
          )}
          {section === 'connections' && (
            <div className="settings-body">
              <h2>Conexões</h2>
              <NotImplemented title="Conexões remotas">
                Telegram, WhatsApp e Discord estão planejados para a Fase 4, com pareamento seguro e lista de
                permissões. Nenhuma porta de rede é aberta pelo BURO.
              </NotImplemented>
            </div>
          )}
          {section === 'audio' && <Audio settings={settings} />}
          {section === 'privacy' && <Privacy settings={settings} />}
          {section === 'advanced' && <Advanced settings={settings} />}
        </div>
      </div>
    </div>
  );
}
