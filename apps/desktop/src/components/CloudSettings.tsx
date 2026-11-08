// Configurações → Nuvem: cloud models with the user's own key (OpenRouter,
// Ollama Cloud, any compatible provider). Off by default; turning it on
// first says plainly that the conversation leaves the computer.

import { useEffect, useMemo, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  AppSettings,
  CloudModelView,
  CloudProvider,
  CloudProviderStatus,
  DelegateAgents,
} from '@buro/shared-types';
import { api, errorMessage, isCommandError } from '../lib/ipc';
import { qk } from '../lib/chat';
import { contextLabel, formatUsd, sizeLabel } from '../lib/cloud';

const CLOUD_STATUS = ['cloud-status'] as const;

const PROVIDER_SHORT: Record<CloudProvider, string> = {
  openrouter: 'OpenRouter',
  anthropic: 'Anthropic',
  openai: 'OpenAI',
  google: 'Google',
  ollama: 'Ollama Cloud',
  custom: 'Compatível',
};

// Only API keys: signing in with a Claude, ChatGPT or Gemini subscription
// is not offered (their terms forbid it in third-party apps).
const PROVIDER_HELP: Record<CloudProvider, string> = {
  openrouter: 'Uma chave dá acesso a centenas de modelos, pagos por token.',
  anthropic:
    'Claude pela API oficial, pago por token com uma chave de API. Não usa a assinatura Claude Pro/Max: ela não vale para outros apps.',
  openai: 'Modelos GPT pela API oficial, pagos por token com uma chave de API. A assinatura do ChatGPT não vale aqui.',
  google:
    'Gemini pela API do Google AI Studio, com uma chave de API (há faixa grátis com limites). A assinatura Gemini AI Pro/Ultra não vale aqui.',
  ollama: 'Modelos grandes hospedados pelo Ollama, pagos pelo plano da sua conta.',
  custom: 'Qualquer serviço com a API de chat da OpenAI: informe o endereço (termina em /v1) e a chave, se houver.',
};
const CLOUD_ALL = ['cloud-models', 'all'] as const;

// The consent shown before cloud models are turned on, wherever that happens.
function CloudNotice() {
  return (
    <p>
      <b>Antes de ligar:</b> cada mensagem que você mandar para um modelo de nuvem, com o histórico da conversa e os
      anexos, será enviada pela internet ao provedor (OpenRouter, Ollama ou o que você configurar), que cobra da sua
      conta. Os limites de gasto abaixo cobrem chat com preço conhecido; imagens têm cobrança separada, não estimada
      pelo BURO. O modo Automático continua só local, a menos que você permita abaixo.
    </p>
  );
}

function useCloudInvalidate() {
  const qc = useQueryClient();
  return () => {
    void qc.invalidateQueries({ queryKey: CLOUD_STATUS });
    void qc.invalidateQueries({ queryKey: ['cloud-models'] });
  };
}

export function CloudSettings({ settings }: { settings: AppSettings }) {
  const qc = useQueryClient();
  const invalidate = useCloudInvalidate();
  const status = useQuery({ queryKey: CLOUD_STATUS, queryFn: () => api.cloudStatus() });
  const save = useMutation({
    mutationFn: api.updateSettings,
    onSuccess: (s) => {
      qc.setQueryData(qk.settings, s);
      invalidate();
    },
  });
  const cloud = settings.cloud;
  const set = (patch: Partial<AppSettings['cloud']>) => save.mutate({ ...settings, cloud: { ...cloud, ...patch } });
  const [confirming, setConfirming] = useState(false);
  const [imageModel, setImageModel] = useState(cloud.imageModel ?? '');

  return (
    <div className="settings-body">
      <h2>Modelos na nuvem</h2>
      <div className="privacy-card">
        <span className="badge cloud">☁ NUVEM</span>
        <p>
          Modelos gigantes (de centenas de bilhões a trilhões de parâmetros) que não cabem em nenhum PC, usados pela
          internet com a <b>sua chave</b>. Você paga direto ao provedor; o BURO não cobra nada. Quando você usa um
          deles, <b>a conversa sai deste computador</b>: suas mensagens, os arquivos e as imagens anexados vão para o
          provedor escolhido. Os modelos locais continuam funcionando como antes.
        </p>
      </div>

      <div className="field">
        <div>
          <div className="field-label">Usar modelos de nuvem</div>
          <div className="field-help">
            Desligado por padrão. Só funciona com a internet ligada.
            {status.data?.reason && cloud.enabled ? ` ${status.data.reason}` : ''}
          </div>
        </div>
        {cloud.enabled ? (
          <button type="button" className="ghost-btn small" onClick={() => set({ enabled: false })}>
            Desligar
          </button>
        ) : (
          <button type="button" className="primary-btn small" onClick={() => setConfirming(true)}>
            Ligar…
          </button>
        )}
      </div>
      {confirming && !cloud.enabled && (
        <div className="cloud-confirm" role="alertdialog" aria-label="Confirmar modelos de nuvem">
          <CloudNotice />
          <div className="remote-actions">
            <button
              type="button"
              className="primary-btn small"
              onClick={() => {
                setConfirming(false);
                set({ enabled: true });
              }}
            >
              Entendi, ligar
            </button>
            <button type="button" className="ghost-btn small" onClick={() => setConfirming(false)}>
              Cancelar
            </button>
          </div>
        </div>
      )}

      <div className="field">
        <div>
          <div className="field-label">Geração e edição de imagens · OpenAI</div>
          <p className="field-help">
            Opcional: informe um modelo da API de imagens disponível na sua conta. Após salvar, pedidos de imagem usam a
            OpenAI, enviando a foto anexada como referência. Uma imagem por pedido. A cobrança de imagens não entra nos
            limites de chat abaixo e não é estimada pelo BURO. Deixe vazio para gerar localmente.
          </p>
          <input
            className="text-input"
            aria-label="Modelo de imagens OpenAI"
            value={imageModel}
            onChange={(e) => setImageModel(e.target.value)}
            placeholder="Identificador do modelo de imagens"
          />
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => set({ imageModel: imageModel.trim() || null })}
          >
            Salvar preferência de imagem
          </button>
          <p className="field-help">
            {cloud.imageModel ? `Imagens: OpenAI · ${cloud.imageModel}` : 'Imagens: modelo local'}
          </p>
        </div>
      </div>
      <div className="field">
        <div>
          <div className="field-label">O Automático pode usar a nuvem</div>
          <div className="field-help">
            Desligado: o Automático escolhe só modelos deste computador, e a nuvem é usada apenas quando você escolhe um
            modelo ☁ no seletor. Ligado: quando nenhum modelo local serve para o pedido (falta visão, código ou nenhum
            instalado), o Automático usa um modelo de nuvem recomendado.
          </div>
        </div>
        <label className="toggle-inline">
          <input
            type="checkbox"
            checked={cloud.useInAuto}
            disabled={!cloud.enabled}
            onChange={(e) => set({ useInAuto: e.target.checked })}
          />
          Permitir
        </label>
      </div>

      <div className="field">
        <div>
          <div className="field-label">Economize tokens no agente</div>
          <div className="field-help">
            Economize tokens: o modelo da nuvem planeja e confere, um modelo deste computador executa. Quando um pedido
            age no computador (arquivos, terminal, sites) com um modelo ☁, um modelo local com ferramentas faz o
            trabalho, com as mesmas autorizações de sempre, e o modelo da nuvem só lê um resumo no fim e diz se ficou
            certo. Vale para a escolha automática de modelo: quando você escolhe um modelo ☁ no seletor da mensagem, ele
            mesmo faz o trabalho, sem o cartão &quot;Rodar no modelo local?&quot;.
          </div>
        </div>
        <select
          aria-label="Economize tokens no agente"
          value={cloud.delegateAgents}
          disabled={!cloud.enabled}
          onChange={(e) => set({ delegateAgents: e.target.value as DelegateAgents })}
        >
          <option value="ask">Perguntar</option>
          <option value="local">Sempre no modelo local</option>
          <option value="off">Nunca (a nuvem faz tudo)</option>
        </select>
      </div>

      <Limits settings={settings} onSave={set} />
      {save.error && <div className="error-text">{errorMessage(save.error)}</div>}

      <h3 className="sub">Provedores</h3>
      {status.error && <div className="error-text">{errorMessage(status.error)}</div>}
      {status.data?.providers.map((p) => (
        <ProviderRow key={p.id} provider={p} settings={settings} onSaveUrl={(u) => set({ customUrl: u })} />
      ))}

      <h3 className="sub">Modelos disponíveis</h3>
      <ModelList settings={settings} onPin={(pinned) => set({ pinned })} />
    </div>
  );
}

function Limits({
  settings,
  onSave,
}: {
  settings: AppSettings;
  onSave: (patch: Partial<AppSettings['cloud']>) => void;
}) {
  const status = useQuery({ queryKey: CLOUD_STATUS, queryFn: () => api.cloudStatus() });
  const [day, setDay] = useState((settings.cloud.dailyLimitCents / 100).toFixed(2));
  const [conv, setConv] = useState((settings.cloud.conversationLimitCents / 100).toFixed(2));
  const cents = (v: string) => Math.max(0, Math.round(Number(v.replace(',', '.')) * 100) || 0);
  return (
    <div className="field">
      <div>
        <div className="field-label">Limite de gasto (US$)</div>
        <div className="field-help">
          Quando o limite é atingido, a resposta para com um aviso. Vale para modelos com preço por token (OpenRouter,
          Anthropic, OpenAI, Google e compatíveis com preço conhecido); no Ollama Cloud o uso é pelo plano da sua conta.
          {status.data ? ` Gasto hoje: ${formatUsd(status.data.spentTodayUsd)}.` : ''}
        </div>
      </div>
      <div className="cloud-limits">
        <label>
          Por dia
          <input
            className="text-input small"
            inputMode="decimal"
            value={day}
            onChange={(e) => setDay(e.target.value)}
            onBlur={() => onSave({ dailyLimitCents: cents(day) })}
            aria-label="Limite de gasto por dia, em dólares"
          />
        </label>
        <label>
          Por conversa
          <input
            className="text-input small"
            inputMode="decimal"
            value={conv}
            onChange={(e) => setConv(e.target.value)}
            onBlur={() => onSave({ conversationLimitCents: cents(conv) })}
            aria-label="Limite de gasto por conversa, em dólares"
          />
        </label>
      </div>
    </div>
  );
}

function ProviderRow({
  provider: p,
  settings,
  onSaveUrl,
}: {
  provider: CloudProviderStatus;
  settings: AppSettings;
  onSaveUrl: (url: string | null) => void;
}) {
  const qc = useQueryClient();
  const invalidate = useCloudInvalidate();
  const [key, setKey] = useState('');
  const [url, setUrl] = useState(settings.cloud.customUrl ?? '');
  const onStatus = {
    onSuccess: (s: Awaited<ReturnType<typeof api.cloudStatus>>) => {
      setKey('');
      qc.setQueryData(CLOUD_STATUS, s);
      invalidate();
    },
  };
  const saveKey = useMutation({
    mutationFn: (k: string | null) => api.setCloudKey(p.id, k),
    ...onStatus,
  });
  const refresh = useMutation({ mutationFn: (id: CloudProvider) => api.refreshCloudModels(id), ...onStatus });
  // "Conectar com OpenRouter". It turns cloud models on only after the same
  // notice as "Ligar…" (or when they are already on).
  const connect = useMutation({
    mutationFn: (enableCloud: boolean) => api.openrouterConnect(enableCloud),
    onMutate: () => setCancelNote(null),
    onSuccess: (s: Awaited<ReturnType<typeof api.cloudStatus>>) => {
      onStatus.onSuccess(s);
      void qc.invalidateQueries({ queryKey: qk.settings });
    },
  });
  const [confirmingConnect, setConfirmingConnect] = useState(false);
  const [cancelNote, setCancelNote] = useState<string | null>(null);
  const cancelConnect = () => {
    void api
      .openrouterConnectCancel()
      .then((cancelled) => {
        if (!cancelled) setCancelNote('A chave já está sendo salva; não dá mais para cancelar.');
      })
      .catch(() => undefined);
  };
  // Closing Configurações mid-flow stops the flow in the backend too, so no
  // hidden listener is left to save a key without this screen.
  const pending = useRef(false);
  useEffect(() => {
    pending.current = connect.isPending;
  }, [connect.isPending]);
  useEffect(
    () => () => {
      if (pending.current) void api.openrouterConnectCancel().catch(() => undefined);
    },
    [],
  );
  const startConnect = () => {
    if (settings.cloud.enabled) connect.mutate(true);
    else setConfirmingConnect(true);
  };
  const connectError =
    connect.error && !(isCommandError(connect.error) && connect.error.code === 'cancelled') ? connect.error : null;
  const oauth = p.id === 'openrouter';
  const ready = p.baseUrl !== null && (p.hasKey || !p.requiresKey);
  const help = PROVIDER_HELP[p.id];
  return (
    <div className="field cloud-provider">
      <div>
        <div className="field-label">
          {p.label} {p.hasKey && !oauth && <span className="badge local">chave salva</span>}
        </div>
        <div className="field-help">
          {help}
          {p.keysUrl
            ? ` Crie a chave em ${p.keysUrl.replace('https://', '')}; ela fica no cofre de senhas do sistema.`
            : ''}
          {p.modelCount > 0 && p.fetchedAt
            ? ` ${p.modelCount} modelos na lista (atualizada em ${new Date(p.fetchedAt).toLocaleDateString('pt-BR')}).`
            : ''}
        </div>
        {oauth && (
          <p className="field-help">
            Com o OpenRouter você usa Claude, GPT, Gemini e outros com uma conta só; o gasto sai dos seus créditos no
            OpenRouter e respeita os limites do BURO. &quot;Conectar com OpenRouter&quot; abre o navegador para você
            autorizar e liga os modelos de nuvem; a conversa só sai deste computador quando um modelo ☁ responde.
          </p>
        )}
        {p.id === 'custom' && (
          <input
            className="text-input"
            placeholder="https://api.exemplo.com/v1"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            onBlur={() => onSaveUrl(url.trim() || null)}
            aria-label="Endereço do provedor compatível"
          />
        )}
      </div>
      <div className="cloud-provider-actions">
        {oauth && p.hasKey && <span className="badge local">Conectado</span>}
        {oauth && !p.hasKey && connect.isPending && (
          <div className="oauth-wait" role="status">
            <span className="oauth-spinner" aria-hidden="true" />
            Aguardando autorização no navegador…
            <button type="button" className="ghost-btn small" onClick={cancelConnect}>
              Cancelar
            </button>
          </div>
        )}
        {oauth && !p.hasKey && !connect.isPending && (
          <button type="button" className="primary-btn small" onClick={startConnect}>
            Conectar com OpenRouter
          </button>
        )}
        {p.hasKey ? (
          <button
            type="button"
            className="ghost-btn small"
            disabled={saveKey.isPending}
            onClick={() => saveKey.mutate(null)}
          >
            {oauth ? 'Desconectar' : 'Remover a chave'}
          </button>
        ) : (
          <form
            className="memory-add"
            onSubmit={(e) => {
              e.preventDefault();
              saveKey.mutate(key);
            }}
          >
            <input
              type="password"
              className="text-input"
              placeholder={oauth ? 'Ou cole uma chave da API' : 'Chave da API'}
              value={key}
              autoComplete="off"
              onChange={(e) => setKey(e.target.value)}
              aria-label={`Chave do ${p.label}`}
            />
            <button type="submit" className="primary-btn small" disabled={!key.trim() || saveKey.isPending}>
              Salvar
            </button>
          </form>
        )}
        <button
          type="button"
          className="ghost-btn small"
          disabled={!ready || refresh.isPending}
          onClick={() => refresh.mutate(p.id)}
          title={settings.internet === 'off' ? 'Ligue a internet primeiro' : undefined}
        >
          {refresh.isPending ? 'Buscando…' : 'Atualizar lista de modelos'}
        </button>
      </div>
      {oauth && confirmingConnect && !p.hasKey && !connect.isPending && (
        <div className="cloud-confirm" role="alertdialog" aria-label="Confirmar conexão com o OpenRouter">
          <CloudNotice />
          <div className="remote-actions">
            <button
              type="button"
              className="primary-btn small"
              onClick={() => {
                setConfirmingConnect(false);
                connect.mutate(true);
              }}
            >
              Entendi, conectar e ligar
            </button>
            <button
              type="button"
              className="ghost-btn small"
              onClick={() => {
                setConfirmingConnect(false);
                connect.mutate(false);
              }}
            >
              Só conectar, sem ligar
            </button>
            <button type="button" className="ghost-btn small" onClick={() => setConfirmingConnect(false)}>
              Cancelar
            </button>
          </div>
        </div>
      )}
      {cancelNote && connect.isPending && <div className="field-help">{cancelNote}</div>}
      {(saveKey.error ?? refresh.error ?? connectError) && (
        <div className="error-text">{errorMessage(saveKey.error ?? refresh.error ?? connectError)}</div>
      )}
    </div>
  );
}

function ModelList({ settings, onPin }: { settings: AppSettings; onPin: (pinned: string[]) => void }) {
  const models = useQuery({ queryKey: CLOUD_ALL, queryFn: () => api.listCloudModels(true) });
  const [query, setQuery] = useState('');
  const list = useMemo(() => {
    const q = query.trim().toLowerCase();
    const all = models.data?.models ?? [];
    const filtered = q
      ? all.filter((m) => m.displayName.toLowerCase().includes(q) || m.id.toLowerCase().includes(q))
      : all.filter((m) => m.curated || m.pinned);
    return filtered.slice(0, 100);
  }, [models.data, query]);
  const pinned = settings.cloud.pinned;
  const toggle = (m: CloudModelView) =>
    onPin(m.pinned ? pinned.filter((r) => r !== m.reference) : [...pinned, m.reference]);

  if (models.data && models.data.models.length === 0) {
    return (
      <div className="muted small">
        Salve a chave de um provedor e clique em &quot;Atualizar lista de modelos&quot; para ver as fichas.
      </div>
    );
  }
  return (
    <>
      <p className="field-help">
        Os recomendados pelo BURO aparecem sempre no seletor. Procure outros pelo nome e marque &quot;No seletor&quot;
        para usá-los também.
      </p>
      <input
        className="text-input"
        placeholder="Procurar modelo (ex.: qwen, llama, mistral)"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        aria-label="Procurar modelo de nuvem"
      />
      {models.error && <div className="error-text">{errorMessage(models.error)}</div>}
      <ul className="cloud-models">
        {list.map((m) => (
          <li key={m.reference} className="cloud-model">
            <div className="cloud-model-head">
              <b>☁ {m.displayName}</b>
              <span className="muted small">
                {[
                  PROVIDER_SHORT[m.provider],
                  sizeLabel(m.parametersB),
                  m.contextLength ? `contexto ${contextLabel(m.contextLength)}` : null,
                  m.priceLabel,
                ]
                  .filter(Boolean)
                  .join(' · ')}
              </span>
            </div>
            <div className="muted small">
              {[
                m.tools && 'ferramentas',
                m.input.image && 'imagens',
                m.input.audio && 'áudio',
                m.reasoning && 'raciocínio',
              ]
                .filter(Boolean)
                .join(', ')}
            </div>
            {m.curated ? (
              <div className="small">
                {m.curated.summary}
                {m.curated.bestFor.length > 0 && <div>Bom para: {m.curated.bestFor.join('; ')}.</div>}
                {m.curated.cautions.length > 0 && (
                  <div className="muted">Cuidado: {m.curated.cautions.join('; ')}.</div>
                )}
              </div>
            ) : (
              <label className="toggle-inline small">
                <input type="checkbox" checked={m.pinned} onChange={() => toggle(m)} />
                No seletor
              </label>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}
