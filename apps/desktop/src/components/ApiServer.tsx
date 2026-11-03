import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ApiServerStatus } from '@buro/shared-types';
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
  const s = status.data;
  const [port, setPort] = useState('');
  useEffect(() => {
    if (s) setPort(String(s.port));
  }, [s?.port]); // eslint-disable-line react-hooks/exhaustive-deps
  const err = save.error ?? rotate.error ?? status.error;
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
        com OpenAI e com Ollama.
      </p>
      <ul className="agent-rules">
        <li>
          Só este computador acessa (127.0.0.1). Páginas da web abertas no navegador são recusadas, para nenhum site
          usar seus modelos.
        </li>
        <li>Só conversa: a API não chega ao agente, aos arquivos nem ao terminal. Cada pedido fica na auditoria.</li>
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
            disabled={!s || save.isPending}
            onChange={(e) => apply({ requireKey: e.target.checked })}
          />
          Exigir chave (Authorization: Bearer). Alguns programas feitos para o Ollama não enviam chave.
        </label>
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
      </ul>
      <Line
        label="Teste no terminal"
        value={`curl ${base}/v1/chat/completions -H "Content-Type: application/json"${s?.requireKey && s.key ? ` -H "Authorization: Bearer ${s.key}"` : ''} -d "{\\"model\\":\\"${sample}\\",\\"messages\\":[{\\"role\\":\\"user\\",\\"content\\":\\"oi\\"}]}"`}
      />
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
      <p className="field-help">
        Ainda não implementado pela API: instalar ou apagar modelos (use Configurações → Modelos).
      </p>
      {err && <div className="error-text">{errorMessage(err)}</div>}
    </div>
  );
}
