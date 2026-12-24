import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ApiServerStatus, CodingToolView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';

const key = ['api-server-status'] as const;

function Copy({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      className="ghost-btn small"
      aria-label={`Copiar ${label}`}
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        });
      }}
    >
      {done ? 'Copiado' : 'Copiar'}
    </button>
  );
}

function Line({ label, value }: { label: string; value: string }) {
  return (
    <div className="api-line">
      <span className="muted small">{label}</span>
      <code>{value}</code>
      <Copy text={value} label={label} />
    </div>
  );
}

/** "Usar com Claude Code, Codex e OpenCode": opens the tool in a terminal, on a local model. */
function CodingTools({ running, models }: { running: boolean; models: string[] }) {
  const tools = useQuery({ queryKey: ['coding-tools'], queryFn: api.listCodingTools });
  const [model, setModel] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const chosen = model || models[0] || '';
  const launch = useMutation({
    mutationFn: (t: CodingToolView) => api.launchCodingTool(t.tool, chosen),
    onMutate: () => {
      setError(null);
      setOpened(null);
    },
    onSuccess: (done, t) => done && setOpened(`${t.label} aberto num terminal, com ${chosen}.`),
    onError: (e: unknown) => setError(errorMessage(e)),
  });
  return (
    <>
      <h3 className="sub">Usar com Claude Code, Codex e OpenCode</h3>
      <p className="field-help">
        Abre o agente de código num terminal, na pasta que você escolher, já usando um modelo deste computador pelo
        servidor local. Nada sai para a internet e nenhuma configuração sua desses programas é alterada. Modelos maiores
        e feitos para código (Qwen3 Coder, Devstral, GPT-OSS) usam as ferramentas bem melhor.
      </p>
      {!running && <div className="muted small">Ligue o servidor local acima para usar.</div>}
      <div className="field-row">
        <label className="field-label" htmlFor="coding-model">
          Modelo
        </label>
        <select
          id="coding-model"
          className="text-input small"
          value={chosen}
          onChange={(e) => setModel(e.target.value)}
          disabled={models.length === 0}
        >
          {models.length === 0 && <option value="">Nenhum modelo de conversa instalado</option>}
          {models.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      </div>
      <div className="coding-tools">
        {(tools.data ?? []).map((t) => (
          <div key={t.tool} className="api-line">
            <span>
              <b>{t.label}</b>
            </span>
            {t.installed ? (
              <button
                type="button"
                className="primary-btn small"
                disabled={!running || !chosen || launch.isPending}
                onClick={() => launch.mutate(t)}
              >
                Abrir numa pasta…
              </button>
            ) : (
              <>
                <span className="muted small">Não instalado. Instale com</span>
                <code>{t.installCommand}</code>
                <Copy text={t.installCommand} label={`comando para instalar o ${t.label}`} />
              </>
            )}
          </div>
        ))}
      </div>
      {opened && <div className="muted small">{opened}</div>}
      {error && (
        <div className="error-text" role="alert">
          {error}
        </div>
      )}
    </>
  );
}

/** "Servidor local": the models installed in BURO for editors and other apps. */
export function ApiServerSettings() {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: key, queryFn: api.apiServerStatus });
  const models = useQuery({ queryKey: ['installed-models'], queryFn: api.listInstalledModels });
  const set = (s: ApiServerStatus) => qc.setQueryData(key, s);
  const save = useMutation({
    mutationFn: (v: { enabled: boolean; port: number; requireKey: boolean }) =>
      api.setApiServer(v.enabled, v.port, v.requireKey),
    onSuccess: set,
  });
  const rotate = useMutation({ mutationFn: api.newApiServerKey, onSuccess: set });
  const lan = useMutation({ mutationFn: api.setApiServerLan, onSuccess: set });
  const manage = useMutation({ mutationFn: api.setApiServerManage, onSuccess: set });
  const parallel = useMutation({ mutationFn: api.setApiServerParallel, onSuccess: set });
  const s = status.data;
  const [port, setPort] = useState('');
  useEffect(() => {
    if (s) setPort(String(s.port));
  }, [s?.port]); // eslint-disable-line react-hooks/exhaustive-deps
  const err = save.error ?? rotate.error ?? lan.error ?? manage.error ?? parallel.error ?? status.error;
  const local = (models.data ?? []).filter((m) => m.runtime === 'llamaCpp');
  const ids = local.filter((m) => m.capabilities.includes('CHAT')).map((m) => m.name.replace(/^llamacpp:/, ''));
  const embeds = local
    .filter((m) => m.capabilities.includes('EMBEDDINGS'))
    .map((m) => m.name.replace(/^llamacpp:/, ''));
  const base = s?.url ?? `http://127.0.0.1:${s?.port ?? 11434}`;
  const sample = ids[0] ?? 'gemma3-12b/q4_k_m';
  const apply = (patch: Partial<{ enabled: boolean; port: number; requireKey: boolean }>) => {
    if (!s) return;
    save.mutate({ enabled: s.enabled, port: Number(port) || s.port, requireKey: s.requireKey, ...patch });
  };

  return (
    <div className="settings-body">
      <h2>Servidor local (API)</h2>
      <p className="field-help">
        Deixa outros programas deste computador usarem os modelos instalados no BURO, do mesmo jeito que usam o Ollama
        ou o LM Studio: VS Code (Continue, Cline), Cursor, Open WebUI, Obsidian, scripts em Python. A API é compatível
        com OpenAI, com Ollama e com a API de mensagens da Anthropic.
      </p>
      <ul className="agent-rules">
        <li>
          {s?.lan
            ? 'Este computador e os aparelhos da sua rede local (com a chave) acessam.'
            : 'Só este computador acessa (127.0.0.1).'}{' '}
          Páginas da web abertas no navegador são recusadas, para nenhum site usar seus modelos.
        </li>
        <li>
          A API não chega ao agente, aos arquivos nem ao terminal. Instalar e apagar modelos só com a opção abaixo. Cada
          pedido fica na auditoria.
        </li>
        <li>O modelo pedido é carregado sozinho, com as mesmas otimizações de velocidade do chat do BURO.</li>
        <li>
          Programas em Docker neste computador usam <code>{base.replace('127.0.0.1', 'host.docker.internal')}</code>.
        </li>
      </ul>

      <div className="connector-card">
        <div className="connector-head">
          <div>
            <div className="connector-title">Servidor local</div>
            <div className="muted small">
              {s?.running ? `Ligado em ${s.url}` : s?.enabled ? 'Não iniciou' : 'Desligado'}
            </div>
          </div>
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked={!!s?.enabled}
              disabled={!s || save.isPending}
              onChange={(e) => apply({ enabled: e.target.checked })}
              aria-label="Ligar o servidor local"
            />
          </label>
        </div>
        {s?.error && <div className="error-text">{s.error}</div>}
        <div className="field-row">
          <label className="field-label" htmlFor="api-port">
            Porta
          </label>
          <input
            id="api-port"
            className="text-input small"
            inputMode="numeric"
            value={port}
            onChange={(e) => setPort(e.target.value.replace(/\D/g, '').slice(0, 5))}
          />
          <button
            type="button"
            className="ghost-btn small"
            disabled={!s || Number(port) === s.port}
            onClick={() => apply({ port: Number(port) })}
          >
            Salvar porta
          </button>
        </div>
        <p className="field-help">
          11434 é a porta do Ollama: programas feitos para ele encontram o BURO sem mudar nada. Se o Ollama estiver
          aberto, feche-o ou escolha outra porta.
        </p>
        <label className="check-row">
          <input
            type="checkbox"
            checked={!!s?.requireKey}
            disabled={!s || save.isPending || s.lan}
            onChange={(e) => apply({ requireKey: e.target.checked })}
          />
          Exigir chave (Authorization: Bearer ou x-api-key). Alguns programas feitos para o Ollama não enviam chave.
          {s?.lan ? ' Obrigatória com o acesso na rede local.' : ''}
        </label>
        <label className="check-row">
          <input
            type="checkbox"
            checked={!!s?.lan}
            disabled={!s || lan.isPending}
            onChange={(e) => lan.mutate(e.target.checked)}
          />
          Permitir acesso na rede local
        </label>
        <p className="field-help">
          Deixa outros aparelhos do seu Wi-Fi ou da sua rede (outro computador, um servidor de casa) usarem os modelos.
          A chave passa a ser obrigatória e é criada sozinha. Use só em redes de confiança: a conexão não é cifrada
          (HTTP), então quem estiver na mesma rede pode ver as perguntas e a chave. O Firewall do Windows pode pedir
          permissão.
        </p>
        <label className="check-row">
          <input
            type="checkbox"
            checked={!!s?.manage}
            disabled={!s || manage.isPending}
            onChange={(e) => manage.mutate(e.target.checked)}
          />
          Permitir instalar e apagar modelos
        </label>
        <p className="field-help">
          Deixa outros programas e o comando <code>buro</code> baixarem modelos do catálogo do BURO e dos que você
          adicionou, com o acesso à internet ligado em Privacidade. Para apagar, o BURO pergunta nesta janela toda vez;
          sem resposta em 2 minutos, nada é apagado.
          {s?.lan ? ' Vale também para os aparelhos da rede local que têm a chave.' : ''}
        </p>
        <div className="field-row">
          <label className="field-label" htmlFor="api-parallel">
            Respostas ao mesmo tempo
          </label>
          <select
            id="api-parallel"
            className="text-input small"
            value={s?.parallel ?? 1}
            disabled={!s || parallel.isPending}
            onChange={(e) => parallel.mutate(Number(e.target.value))}
          >
            <option value={1}>1 (padrão)</option>
            <option value={2}>2</option>
            <option value={3}>3</option>
            <option value={4}>4</option>
          </select>
        </div>
        <p className="field-help">
          Com 1, os pedidos esperam a vez. Com mais, o chat do BURO tem um lugar só dele e os outros programas dividem
          os demais, sem esperar. Todos dividem o mesmo contexto e a mesma placa, então cada resposta fica mais lenta.
          Experimental: ainda não medido num computador real. Vale a partir do próximo pedido, que recarrega o modelo.
        </p>
        {s?.lan && s.running && (
          <div className="api-lan">
            {s.lanUrls.length === 0 ? (
              <div className="muted small">Nenhum endereço de rede local encontrado neste computador.</div>
            ) : (
              s.lanUrls.map((u) => <Line key={u} label="Na rede local" value={u} />)
            )}
          </div>
        )}
        {s?.requireKey && s.key && (
          <div className="api-line">
            <span className="muted small">Chave</span>
            <code>{s.key}</code>
            <Copy text={s.key} label="chave" />
            <button type="button" className="ghost-btn small" onClick={() => rotate.mutate()}>
              Gerar outra
            </button>
          </div>
        )}
      </div>

      <h3 className="sub">Como conectar</h3>
      <Line label="OpenAI (base URL)" value={`${base}/v1`} />
      <Line label="Ollama" value={base} />
      <Line label="Anthropic (base URL)" value={base} />
      <ul className="agent-rules">
        <li>
          <b>VS Code (Continue)</b>: provedor &quot;Ollama&quot;, endereço {base}, modelo {sample}.
        </li>
        <li>
          <b>Cursor, Cline e outros com OpenAI</b>: base URL {base}/v1, qualquer chave
          {s?.requireKey ? ' (use a chave acima)' : ''}, modelo {sample}.
        </li>
        <li>
          <b>Open WebUI</b>: conexão Ollama em {base}.
        </li>
        <li>
          <b>SDKs da Anthropic e Claude Code</b>: base URL {base}, modelo {sample}
          {s?.requireKey ? ', com a chave acima' : ''}. Texto, imagens, ferramentas (tools) e saídas em JSON com
          esquema.
        </li>
        <li>
          <b>Codex e a API Responses da OpenAI</b>: base URL {base}/v1 (<code>/v1/responses</code>), modelo {sample}.
        </li>
        <li>
          <b>Saídas em JSON com esquema</b>: <code>response_format</code> (OpenAI), <code>format</code> (Ollama),{' '}
          <code>output_format</code> (Anthropic) ou <code>text.format</code> (Responses). O motor só gera JSON que segue
          o esquema.
        </li>
        <li>
          Pedidos podem escolher o tamanho do contexto (<code>options.num_ctx</code>, limitado ao máximo do modelo e à
          memória livre; o modelo recarrega com ele). Nas rotas do Ollama, <code>keep_alive</code> diz quanto tempo o
          modelo fica na memória sem uso (<code>0</code> tira logo depois da resposta), até o limite de Liberar a placa,
          em Configurações. Os modelos carregados aparecem em <code>/api/ps</code> (<code>ollama ps</code>).
        </li>
      </ul>
      <Line
        label="Teste no terminal"
        value={`curl ${base}/v1/chat/completions -H "Content-Type: application/json"${s?.requireKey && s.key ? ` -H "Authorization: Bearer ${s.key}"` : ''} -d "{\\"model\\":\\"${sample}\\",\\"messages\\":[{\\"role\\":\\"user\\",\\"content\\":\\"oi\\"}]}"`}
      />
      {s?.cli && (
        <>
          <h3 className="sub">Comando buro no terminal</h3>
          <Line label="Abrir a ajuda" value={`${s.cli} --help`} />
          <p className="field-help">
            Conversa com os modelos, mostra os instalados e os carregados, instala e apaga. Troque <code>--help</code>{' '}
            por, por exemplo, <code>run {sample}</code>.
            {s.cli.startsWith('&') ? ' Use o PowerShell: no Prompt de Comando, tire o & do começo.' : ''}
            {s.requireKey ? ' Com a chave ligada, ponha-a na variável BURO_API_KEY do terminal.' : ''}
          </p>
        </>
      )}
      <CodingTools running={!!s?.running} models={ids} />
      <h3 className="sub">Modelos disponíveis na API</h3>
      {ids.length === 0 ? (
        <div className="muted small">Nenhum modelo de conversa instalado.</div>
      ) : (
        <ul className="api-models">
          {ids.map((id) => (
            <li key={id}>
              <code>{id}</code>
            </li>
          ))}
        </ul>
      )}
      <h3 className="sub">Embeddings (busca em documentos e no código)</h3>
      {embeds.length === 0 ? (
        <div className="muted small">
          Nenhum modelo de embeddings instalado. Instale em Configurações → Modelos → Embeddings (API); para português,
          o Nomic Embed Text v2 (multilíngue).
        </div>
      ) : (
        <ul className="api-models">
          {embeds.map((id) => (
            <li key={id}>
              <code>{id}</code>
            </li>
          ))}
        </ul>
      )}
      <p className="field-help">
        Rodam num motor separado e pequeno: o modelo de conversa continua carregado. OpenAI: <code>/v1/embeddings</code>
        ; Ollama: <code>/api/embed</code>.
      </p>
      <h3 className="sub">Voz</h3>
      <p className="field-help">
        Áudio para texto: <code>/v1/audio/transcriptions</code> (WAV, MP3, FLAC ou OGG). Texto para voz:{' '}
        <code>/v1/audio/speech</code> (WAV, Opus ou PCM; não gera MP3). Usam o reconhecimento de voz e a voz natural
        instalados no BURO; sem eles, a resposta é um erro.
      </p>
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}
