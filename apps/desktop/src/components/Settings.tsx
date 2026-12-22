import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AppSettings, Capability, InstalledModelView, Theme } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { useSettingsPatch } from '../lib/settings';
import { CAPABILITY_LABEL, formatBytes, formatMemory } from '../lib/format';
import { useUi, type SettingsSection } from '../store/ui';
import { HardwareCard, ModelCard } from './models';
import { Icon } from './Icon';
import { ErrorBoundary, LoadError } from './ErrorBoundary';
import { AgentSettings, AudioSettings, MemorySettings } from './SettingsExtra';
import { ConnectionsSettings } from './Connections';
import { ApiServerSettings } from './ApiServer';
import { ModelPresets } from './ModelPresets';
import { SkillsSettings } from './SkillsSettings';
import { McpSettings } from './McpSettings';
import { TasksSettings } from './TasksSettings';
import { HuggingFaceBrowser } from './HuggingFace';
import { CloudSettings } from './CloudSettings';
import { CloudOptions } from './ModelControls';
import { UpdateSettings } from './Updates';
import { EngineSettings, Packages } from './EngineSettings';
import { ModelsFolder, RoleModelsSettings } from './ModelsFolder';

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: 'general', label: 'Geral' },
  { id: 'models', label: 'Modelos' },
  { id: 'cloud', label: 'Nuvem' },
  { id: 'tasks', label: 'Tarefas' },
  { id: 'skills', label: 'Skills' },
  { id: 'tools', label: 'Ferramentas (MCP)' },
  { id: 'memory', label: 'Memória' },
  { id: 'agents', label: 'Agente' },
  { id: 'connections', label: 'Conexões' },
  { id: 'api', label: 'Servidor local (API)' },
  { id: 'audio', label: 'Áudio' },
  { id: 'privacy', label: 'Privacidade' },
  { id: 'updates', label: 'Atualizações' },
  { id: 'advanced', label: 'Avançado' },
];

/** Discover categories: only what BURO runs (embeddings have no use yet, so no chip). */
const CATEGORIES: { cap: Capability; label: string }[] = [
  { cap: 'CHAT', label: 'Conversa' },
  { cap: 'REASONING', label: 'Raciocínio' },
  { cap: 'CODING', label: 'Código' },
  { cap: 'VISION', label: 'Visão' },
  { cap: 'IMAGE_GENERATION', label: 'Imagem' },
  { cap: 'SPEECH_TO_TEXT', label: 'Transcrição' },
  { cap: 'TEXT_TO_SPEECH', label: 'Voz' },
  { cap: 'VIDEO_GENERATION', label: 'Vídeo' },
  { cap: 'EMBEDDINGS', label: 'Embeddings (API)' },
];

function General({ settings }: { settings: AppSettings }) {
  const save = useSettingsPatch();
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const { data: installed = [] } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const chatModels = installed.filter((m) => m.capabilities.includes('CHAT'));
  const set = save.mutate;
  return (
    <div className="settings-body">
      <h2>Geral</h2>
      {save.error && <SaveError error={save.error} />}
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
            <CloudOptions />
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
          <div className="field-label">Deixar o modelo pronto ao abrir</div>
          <div className="field-help">
            Ao abrir o BURO, o último modelo que você usou já começa a carregar, e a primeira mensagem não espera. Só
            acontece quando ele cabe na placa de vídeo (ou você já escolheu como dividir com a RAM).
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.preloadModel}
          onChange={(e) => set({ preloadModel: e.target.checked })}
          aria-label="Deixar o modelo pronto ao abrir"
        />
      </div>
      <div className="field">
        <div>
          <div className="field-label">Liberar a placa de vídeo quando parado</div>
          <div className="field-help">
            Depois desse tempo sem nenhum pedido, o modelo sai da placa de vídeo e ela fica livre para jogos e outros
            programas. A conversa é guardada: a próxima mensagem recarrega o modelo e continua de onde parou.
          </div>
        </div>
        <select
          value={settings.freeGpuAfterMinutes}
          onChange={(e) => set({ freeGpuAfterMinutes: Number(e.target.value) })}
          aria-label="Liberar a placa de vídeo quando parado"
        >
          <option value={5}>5 minutos</option>
          <option value={15}>15 minutos</option>
          <option value={30}>30 minutos</option>
          <option value={60}>1 hora</option>
          <option value={0}>Nunca</option>
        </select>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Modo sem censura</div>
          <div className="field-help">
            Respostas diretas sobre qualquer assunto, sem sermões; imagens e vídeos seguem o pedido como foi feito; e o
            BURO responde mesmo quando parte do pedido ainda não é possível, dizendo o que falta. Ele continua sem
            inventar fatos. Para modelos mais livres, veja o guia em <code>docs/GUIA-SEM-CENSURA.md</code>.
          </div>
        </div>
        <input
          type="checkbox"
          className="switch"
          checked={settings.uncensoredMode}
          onChange={(e) => set({ uncensoredMode: e.target.checked })}
          aria-label="Modo sem censura"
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

/** Why the last change was not saved, where it is seen without scrolling. */
function SaveError({ error }: { error: Error }) {
  return (
    <div className="error-text save-error" role="alert">
      Não consegui salvar: {errorMessage(error)}
    </div>
  );
}

/** Every installed model (llama.cpp, image, speech, voice) can be removed from here. */
export function InstalledList() {
  const qc = useQueryClient();
  const {
    data: models = [],
    isLoading,
    error: loadError,
    isFetching,
    refetch,
  } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const [confirm, setConfirm] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const remove = useMutation({
    mutationFn: (m: InstalledModelView) => api.deleteModel(m.runtime, m.name),
    onSuccess: () => {
      setConfirm(null);
      void qc.invalidateQueries({ queryKey: qk.installed });
      void qc.invalidateQueries({ queryKey: ['recommendations'] });
      // A removed model stops being the chosen one.
      void qc.invalidateQueries({ queryKey: qk.settings });
    },
    onError: (e) => setError(errorMessage(e)),
  });
  if (isLoading) return <div className="loading-card">Carregando…</div>;
  if (loadError && models.length === 0)
    return (
      <LoadError
        text="Não consegui listar os modelos instalados."
        error={loadError}
        retrying={isFetching}
        onRetry={() => void refetch()}
      />
    );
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
          {m.linked ? (
            <span className="muted small" title="Usado direto da sua pasta; o BURO não apaga esse arquivo">
              Da sua pasta
            </span>
          ) : confirm === `${m.runtime}:${m.name}` ? (
            <div className="row-actions">
              <button
                type="button"
                className="ghost-btn small danger"
                disabled={remove.isPending}
                onClick={() => remove.mutate(m)}
              >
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
              disabled={remove.isPending}
              onClick={() => setConfirm(`${m.runtime}:${m.name}`)}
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
  // "Hugging Face": any GGUF, outside BURO's catalog.
  const [hf, setHf] = useState(false);
  const [advanced, setAdvanced] = useState(false);
  const { data, isLoading, error } = useQuery({
    queryKey: qk.recommendations(cap),
    queryFn: () => api.getRecommendations(cap),
    enabled: !hf,
  });
  const entries = data ? [...(data.top ? [data.top] : []), ...data.others] : [];
  const chips = (
    <div className="chips" role="tablist">
      {CATEGORIES.map((c) => (
        <button
          key={c.cap}
          type="button"
          role="tab"
          aria-selected={!hf && c.cap === cap}
          className={`chip${!hf && c.cap === cap ? ' active' : ''}`}
          onClick={() => {
            setHf(false);
            setCap(c.cap);
          }}
        >
          {c.label}
        </button>
      ))}
      <button
        type="button"
        role="tab"
        aria-selected={hf}
        className={`chip${hf ? ' active' : ''}`}
        onClick={() => setHf(true)}
      >
        Hugging Face
      </button>
      {!hf && (
        <label className="toggle-inline right">
          <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} />
          Detalhes técnicos
        </label>
      )}
    </div>
  );
  if (hf) {
    return (
      <div>
        {chips}
        <HuggingFaceBrowser />
      </div>
    );
  }
  return (
    <div>
      {chips}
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

function Models({ settings }: { settings: AppSettings }) {
  const [tab, setTab] = useState<'installed' | 'discover' | 'roles' | 'presets'>('installed');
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
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'roles'}
          className={tab === 'roles' ? 'active' : ''}
          onClick={() => setTab('roles')}
        >
          Funções
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'presets'}
          className={tab === 'presets' ? 'active' : ''}
          onClick={() => setTab('presets')}
        >
          Ajustes
        </button>
      </div>
      {tab === 'installed' && (
        <>
          <ModelsFolder />
          <InstalledList />
        </>
      )}
      {tab === 'roles' && <RoleModelsSettings settings={settings} />}
      {tab === 'discover' && <Discover />}
      {tab === 'presets' && <ModelPresets />}
    </div>
  );
}

function Privacy({ settings }: { settings: AppSettings }) {
  const { data: info } = useQuery({ queryKey: qk.appInfo, queryFn: api.getAppInfo });
  const save = useSettingsPatch();
  const [searx, setSearx] = useState(settings.searxngUrl ?? '');
  return (
    <div className="settings-body">
      <h2>Privacidade</h2>
      {save.error && <SaveError error={save.error} />}
      <div className="privacy-card">
        <span className="badge local">
          <Icon name="lock" size={12} /> LOCAL
        </span>
        <p>
          Suas conversas, arquivos e modelos ficam neste computador. O BURO não envia telemetria nem conteúdo para a
          nuvem. As únicas conexões de rede são as que você inicia: baixar modelos, (se configurado) atualizar o
          catálogo e, se você ligar em Configurações → Nuvem, conversar com um modelo de nuvem marcado com ☁.
        </p>
      </div>
      <div className="field">
        <div>
          <div className="field-label">Acesso à internet</div>
          <div className="field-help">
            Desligada: nada sai do computador. Limitada: pesquisa na Wikipedia (e no seu SearXNG ou Brave Search).
            Total: também lê as páginas encontradas. Sempre local para o modelo; a pesquisa é registrada no log de
            auditoria.
          </div>
        </div>
        <select
          value={settings.internet}
          onChange={(e) => save.mutate({ internet: e.target.value as AppSettings['internet'] })}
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
          onBlur={() => save.mutate({ searxngUrl: searx.trim() || null })}
          aria-label="Endereço do SearXNG"
        />
      </div>
      <SearchEngine />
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

/** "Buscador da web": the Brave Search API key (stored in the OS credential
 *  store), so internet answers cover news, prices and the whole web. */
function SearchEngine() {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: ['search-key'], queryFn: api.searchKeyStatus });
  const [key, setKey] = useState('');
  const save = useMutation({
    mutationFn: (k: string | null) => api.setSearchKey(k),
    onSuccess: (on) => {
      setKey('');
      qc.setQueryData(['search-key'], on);
    },
  });
  return (
    <div className="field">
      <div>
        <div className="field-label">Buscador da web (Brave Search)</div>
        <div className="field-help">
          Sem ele, a pesquisa usa só a Wikipedia: nada de cotações, notícias ou preços do dia. Crie uma chave grátis em
          api.search.brave.com (plano gratuito) e cole aqui; ela fica no cofre de senhas do Windows.
          {status.data ? ' Ativo: as respostas com internet usam a web inteira.' : ''}
        </div>
      </div>
      {status.data ? (
        <button type="button" className="ghost-btn small" disabled={save.isPending} onClick={() => save.mutate(null)}>
          Remover a chave
        </button>
      ) : (
        <form
          className="memory-add"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate(key);
          }}
        >
          <input
            type="password"
            className="text-input"
            placeholder="Chave da API"
            value={key}
            autoComplete="off"
            onChange={(e) => setKey(e.target.value)}
            aria-label="Chave do Brave Search"
          />
          <button type="submit" className="primary-btn small" disabled={!key.trim() || save.isPending}>
            Salvar
          </button>
        </form>
      )}
      {save.error && <div className="error-text">{errorMessage(save.error)}</div>}
    </div>
  );
}

function Advanced({ settings }: { settings: AppSettings }) {
  const qc = useQueryClient();
  // The window size changes how full each conversation is.
  const save = useSettingsPatch(() => void qc.invalidateQueries({ queryKey: ['context'] }));
  const runtimes = useQuery({ queryKey: qk.runtimes, queryFn: api.getRuntimeStatus });
  const loaded = useQuery({ queryKey: qk.loaded, queryFn: api.getLoadedModels, refetchInterval: 5000 });
  const info = useQuery({ queryKey: qk.appInfo, queryFn: api.getAppInfo });
  const hw = useQuery({ queryKey: qk.hardware, queryFn: () => api.getHardwareProfile(false) });
  const [msg, setMsg] = useState<string | null>(null);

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
      {save.error && <SaveError error={save.error} />}
      {msg && <div className="notice-card">{msg}</div>}
      <h3 className="sub">Motor de IA</h3>
      <EngineSettings runtime={runtimes.data?.[0]} />
      <Packages />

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
          onChange={(e) => save.mutate({ memoryMode: e.target.value as AppSettings['memoryMode'] })}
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
            Quanto da conversa os modelos deste computador enxergam de uma vez. Janelas maiores lembram mais, mas usam
            mais memória da placa de vídeo. Limitada ao máximo de cada modelo; no automático, a maior que cabe na placa
            de vídeo. Na nuvem o BURO usa o máximo do modelo (até 1 milhão de tokens no Claude, dentro do limite de
            gasto), qualquer que seja esta opção; quando a conversa passa para um modelo menor, as mensagens antigas
            viram um resumo só para ele.
          </div>
        </div>
        <select
          value={settings.contextWindow}
          onChange={(e) => save.mutate({ contextWindow: Number(e.target.value) })}
          aria-label="Janela de contexto"
        >
          <option value={0}>Automático (recomendado)</option>
          {[4096, 8192, 16384, 32768, 65536, 131072].map((n) => (
            <option key={n} value={n}>
              {(n / 1024).toFixed(0)}k tokens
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
          onChange={(e) => save.mutate({ showDetails: e.target.checked })}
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
          <ErrorBoundary key={section} name={`Settings:${section}`}>
            {section === 'general' && <General settings={settings} />}
            {section === 'models' && <Models settings={settings} />}
            {section === 'cloud' && <CloudSettings settings={settings} />}
            {section === 'tasks' && <TasksSettings />}
            {section === 'skills' && <SkillsSettings />}
            {section === 'tools' && <McpSettings />}
            {section === 'memory' && <MemorySettings />}
            {section === 'agents' && <AgentSettings />}
            {section === 'connections' && <ConnectionsSettings />}
            {section === 'api' && <ApiServerSettings />}
            {section === 'audio' && <AudioSettings />}
            {section === 'privacy' && <Privacy settings={settings} />}
            {section === 'updates' && <UpdateSettings settings={settings} />}
            {section === 'advanced' && <Advanced settings={settings} />}
          </ErrorBoundary>
        </div>
      </div>
    </div>
  );
}
