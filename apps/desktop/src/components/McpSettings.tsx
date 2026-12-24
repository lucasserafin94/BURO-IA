import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  McpCatalogItem,
  McpManualServer,
  McpOverview,
  McpServerView,
  McpToolPolicy,
  McpToolRisk,
} from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

const key = ['mcp'] as const;

export const RISK_LABEL: Record<McpToolRisk, string> = {
  read: 'só lê',
  write: 'altera',
  destructive: 'pode apagar',
};

const STATE_LABEL: Record<McpServerView['status']['state'], string> = {
  stopped: 'Parado',
  installing: 'Instalando…',
  starting: 'Conectando…',
  running: 'Conectado',
  failed: 'Com erro',
};

/** Polls while a server is installing or starting. */
function busy(o: McpOverview | undefined): boolean {
  return !!o?.servers.some((s) => s.status.state === 'installing' || s.status.state === 'starting');
}

function useSet() {
  const qc = useQueryClient();
  return (o: McpOverview) => qc.setQueryData(key, o);
}

function CatalogRow({ item }: { item: McpCatalogItem }) {
  const set = useSet();
  const add = useMutation({ mutationFn: () => api.mcpAddCatalog(item.id), onSuccess: set });
  return (
    <li className="skill-row">
      <div className="skill-main">
        <div className="skill-name">
          {item.name}
          {item.needsInternet && <span className="badge muted-badge">usa internet</span>}
          {item.needsToken && <span className="badge muted-badge">precisa de token</span>}
        </div>
        <div className="muted small">{item.description}</div>
        <div className="muted small">
          {item.publisher} · <code>{item.source}</code>
        </div>
        {add.error && (
          <div className="error-text small" role="alert">
            {errorMessage(add.error)}
          </div>
        )}
      </div>
      <div className="skill-actions">
        {item.added ? (
          <span className="muted small">Adicionado</span>
        ) : (
          <button type="button" className="primary-btn small" disabled={add.isPending} onClick={() => add.mutate()}>
            Adicionar
          </button>
        )}
      </div>
    </li>
  );
}

function SecretField({ server, secret }: { server: McpServerView; secret: McpServerView['secrets'][number] }) {
  const set = useSet();
  const [value, setValue] = useState('');
  const save = useMutation({
    mutationFn: () => api.mcpSetSecret(server.id, secret.key, value),
    onSuccess: (o) => {
      setValue('');
      set(o);
    },
  });
  return (
    <form
      className="mcp-secret"
      onSubmit={(e) => {
        e.preventDefault();
        if (value.trim()) save.mutate();
      }}
    >
      <label>
        <span className="field-label">
          {secret.label} {secret.set ? '(guardado no cofre do sistema)' : ''}
        </span>
        <input
          type="password"
          autoComplete="off"
          value={value}
          placeholder={secret.set ? 'Trocar o token' : 'Cole o token aqui'}
          onChange={(e) => setValue(e.target.value)}
        />
      </label>
      {secret.helpUrl && (
        <div className="field-help">
          Crie o token em <code>{secret.helpUrl}</code>. Ele fica no cofre de senhas do sistema, nunca em arquivo.
        </div>
      )}
      <button type="submit" className="ghost-btn small" disabled={!value.trim() || save.isPending}>
        Salvar token
      </button>
      {save.error && (
        <div className="error-text small" role="alert">
          {errorMessage(save.error)}
        </div>
      )}
    </form>
  );
}

/** "Entrar pelo navegador": the server's own sign-in page, in the system browser. */
function LoginRow({ server, signedIn }: { server: McpServerView; signedIn: boolean }) {
  const set = useSet();
  const login = useMutation({ mutationFn: () => api.mcpLogin(server.id), onSuccess: set });
  const cancel = useMutation({ mutationFn: api.mcpLoginCancel });
  const logout = useMutation({ mutationFn: () => api.mcpLogout(server.id), onSuccess: set });
  const err = login.error ?? cancel.error ?? logout.error;
  return (
    <div className="mcp-secret">
      {login.isPending ? (
        <>
          <div className="small" role="status">
            Esperando você entrar no navegador…
          </div>
          <button type="button" className="ghost-btn small" onClick={() => cancel.mutate()}>
            Cancelar
          </button>
        </>
      ) : signedIn ? (
        <>
          <div className="small">Você entrou pelo navegador. O login está no cofre do sistema.</div>
          <button
            type="button"
            className="ghost-btn small"
            disabled={logout.isPending}
            onClick={() => {
              login.reset();
              logout.mutate();
            }}
          >
            Sair
          </button>
        </>
      ) : (
        <>
          <div className="field-help">
            Se este servidor pede uma conta, o BURO abre a página dele no seu navegador. A sua senha não passa pelo
            BURO.
          </div>
          <button
            type="button"
            className={`${server.status.needsLogin ? 'primary-btn' : 'ghost-btn'} small`}
            onClick={() => {
              logout.reset();
              login.mutate();
            }}
          >
            Entrar pelo navegador
          </button>
        </>
      )}
      {err && (
        <div className="error-text small" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}

function ToolRow({ server, tool }: { server: McpServerView; tool: McpServerView['tools'][number] }) {
  const set = useSet();
  const change = useMutation({
    mutationFn: (p: McpToolPolicy) => api.mcpSetToolPolicy(server.id, tool.name, p),
    onSuccess: set,
  });
  const effective =
    tool.policy === 'ask' && server.allowReads && tool.risk === 'read' ? 'liberada pela opção acima' : null;
  return (
    <li className="mcp-tool">
      <div>
        <code>{tool.name}</code> <span className={`badge risk-${tool.risk}`}>{RISK_LABEL[tool.risk]}</span>
        {tool.description && <div className="muted small">{tool.description}</div>}
        {effective && <div className="muted small">{effective}</div>}
        {change.error && (
          <div className="error-text small" role="alert">
            {errorMessage(change.error)}
          </div>
        )}
      </div>
      <select
        value={tool.policy}
        aria-label={`Permissão de ${tool.name}`}
        onChange={(e) => change.mutate(e.target.value as McpToolPolicy)}
      >
        <option value="ask">Perguntar</option>
        {tool.risk !== 'destructive' && <option value="allow">Sem perguntar</option>}
        <option value="off">Desligada</option>
      </select>
    </li>
  );
}

function ServerCard({ s }: { s: McpServerView }) {
  const set = useSet();
  const [open, setOpen] = useState(false);
  const enable = useMutation({ mutationFn: (v: boolean) => api.mcpSetEnabled(s.id, v), onSuccess: set });
  const reads = useMutation({ mutationFn: (v: boolean) => api.mcpSetAllowReads(s.id, v), onSuccess: set });
  const start = useMutation({ mutationFn: () => api.mcpStart(s.id), onSuccess: set });
  const stop = useMutation({ mutationFn: () => api.mcpStop(s.id), onSuccess: set });
  const remove = useMutation({ mutationFn: () => api.mcpRemove(s.id), onSuccess: set });
  const err = enable.error ?? reads.error ?? start.error ?? stop.error ?? remove.error;
  const running = s.status.state === 'running';
  const missingToken = s.secrets.some((x) => !x.set && !x.label.includes('opcional'));
  return (
    <li className="mcp-server">
      <div className="mcp-server-head">
        <div className="skill-main">
          <div className="skill-name">
            {s.name}{' '}
            <span
              className={`badge ${running ? 'ok-badge' : s.status.state === 'failed' ? 'danger-badge' : 'muted-badge'}`}
            >
              {STATE_LABEL[s.status.state]}
              {running ? ` · ${s.status.tools} ferramentas` : ''}
            </span>
          </div>
          <div className="muted small">{s.description}</div>
          <div className="muted small">
            <code>{s.source}</code>
            {s.needsInternet && ' · só com a internet ligada'}
          </div>
          {s.params.map((p) => (
            <div key={p.key} className="muted small">
              {p.label}: <code>{p.value}</code>
            </div>
          ))}
          {s.status.message && <div className="small">{s.status.message}</div>}
          {missingToken && <div className="skill-missing small">Falta o token para conectar.</div>}
          {err && (
            <div className="error-text small" role="alert">
              {errorMessage(err)}
            </div>
          )}
        </div>
        <div className="skill-actions">
          {s.enabled && !running && s.status.state !== 'installing' && s.status.state !== 'starting' && (
            <button type="button" className="ghost-btn small" onClick={() => start.mutate()}>
              {s.installed ? 'Conectar' : 'Instalar e conectar'}
            </button>
          )}
          {running && (
            <button type="button" className="ghost-btn small" onClick={() => stop.mutate()}>
              Parar
            </button>
          )}
          <button
            type="button"
            className="icon-btn"
            aria-label={`Remover ${s.name}`}
            onClick={() => {
              if (window.confirm(`Remover ${s.name}? O pacote instalado e o token ou login guardado serão apagados.`))
                remove.mutate();
            }}
          >
            <Icon name="trash" size={14} />
          </button>
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked={s.enabled}
              onChange={(e) => enable.mutate(e.target.checked)}
              aria-label={`Ativar ${s.name}`}
            />
          </label>
        </div>
      </div>
      {s.login && <LoginRow server={s} signedIn={s.login.signedIn} />}
      {!s.login?.signedIn && s.secrets.map((x) => <SecretField key={x.key} server={s} secret={x} />)}
      <label className="toggle-row">
        <input type="checkbox" checked={s.allowReads} onChange={(e) => reads.mutate(e.target.checked)} />
        <span>
          Liberar as ferramentas que só leem (as outras continuam pedindo; as que podem apagar pedem sempre)
          {!s.fromCatalog && ' — a classificação deste servidor vem do próprio servidor e do nome das ferramentas'}
        </span>
      </label>
      {s.tools.length > 0 && (
        <button type="button" className="ghost-btn small" onClick={() => setOpen(!open)}>
          {open ? 'Esconder ferramentas' : `Ferramentas e permissões (${s.tools.length})`}
        </button>
      )}
      {open && (
        <ul className="mcp-tools">
          {s.tools.map((t) => (
            <ToolRow key={t.name} server={s} tool={t} />
          ))}
        </ul>
      )}
    </li>
  );
}

const EMPTY_MANUAL: McpManualServer = {
  name: '',
  kind: 'npm',
  package: '',
  version: '',
  bin: '',
  args: [],
  url: '',
  tokenEnv: '',
};

function ManualForm({ onDone }: { onDone: () => void }) {
  const set = useSet();
  const [m, setM] = useState(EMPTY_MANUAL);
  const [args, setArgs] = useState('');
  const add = useMutation({
    mutationFn: () =>
      api.mcpAddManual({
        ...m,
        args: args
          .split('\n')
          .map((a) => a.trim())
          .filter(Boolean),
      }),
    onSuccess: (o) => {
      set(o);
      onDone();
    },
  });
  const pkg = m.kind === 'npm' || m.kind === 'pypi';
  return (
    <form
      className="skill-editor"
      onSubmit={(e) => {
        e.preventDefault();
        add.mutate();
      }}
    >
      <p className="field-help">
        Para quem sabe o que está fazendo: um servidor fora do catálogo roda com as mesmas permissões (pergunta antes de
        cada ação), mas o BURO não conferiu o que ele faz. Pacotes npm rodam com o bun e pacotes PyPI com o uv, os dois
        dentro da pasta do BURO.
      </p>
      <label>
        <span className="field-label">Nome</span>
        <input value={m.name} maxLength={60} onChange={(e) => setM({ ...m, name: e.target.value })} />
      </label>
      <label>
        <span className="field-label">Tipo</span>
        <select value={m.kind} onChange={(e) => setM({ ...m, kind: e.target.value as McpManualServer['kind'] })}>
          <option value="npm">Pacote npm (bun)</option>
          <option value="pypi">Pacote PyPI (uv)</option>
          <option value="http">Servidor remoto (HTTP, só com internet)</option>
          <option value="exe">Programa deste computador</option>
        </select>
      </label>
      {pkg && (
        <>
          <label>
            <span className="field-label">Pacote</span>
            <input
              value={m.package}
              placeholder={m.kind === 'npm' ? '@empresa/servidor-mcp' : 'mcp-server-exemplo'}
              onChange={(e) => setM({ ...m, package: e.target.value })}
            />
          </label>
          <label>
            <span className="field-label">Versão exata</span>
            <input value={m.version} placeholder="1.2.3" onChange={(e) => setM({ ...m, version: e.target.value })} />
          </label>
          <label>
            <span className="field-label">Comando (opcional)</span>
            <input value={m.bin} onChange={(e) => setM({ ...m, bin: e.target.value })} />
          </label>
        </>
      )}
      {m.kind === 'http' && (
        <label>
          <span className="field-label">Endereço</span>
          <input value={m.url} placeholder="https://…/mcp" onChange={(e) => setM({ ...m, url: e.target.value })} />
        </label>
      )}
      {m.kind === 'exe' && (
        <p className="field-help">Ao adicionar, o BURO abre a janela do sistema para escolher o programa.</p>
      )}
      {m.kind !== 'http' && (
        <>
          <label>
            <span className="field-label">Argumentos (um por linha)</span>
            <textarea rows={3} value={args} onChange={(e) => setArgs(e.target.value)} />
          </label>
          <label>
            <span className="field-label">Variável que recebe um token (opcional)</span>
            <input
              value={m.tokenEnv}
              placeholder="EXEMPLO_TOKEN"
              onChange={(e) => setM({ ...m, tokenEnv: e.target.value })}
            />
          </label>
        </>
      )}
      {add.error && (
        <div className="error-text" role="alert">
          {errorMessage(add.error)}
        </div>
      )}
      <div className="skill-editor-actions">
        <button type="submit" className="primary-btn small" disabled={!m.name.trim() || add.isPending}>
          Adicionar servidor
        </button>
        <button type="button" className="ghost-btn small" onClick={onDone}>
          Cancelar
        </button>
      </div>
    </form>
  );
}

export function McpSettings() {
  const { data, error } = useQuery({
    queryKey: key,
    queryFn: api.mcpOverview,
    refetchInterval: (q) => (busy(q.state.data) ? 1500 : false),
  });
  const [manual, setManual] = useState(false);
  return (
    <div className="settings-body">
      <h2>Ferramentas (MCP)</h2>
      <p className="field-help">
        Servidores MCP dão ao agente novas ferramentas: um banco de dados, uma pasta, o GitHub, o Notion. Cada ação
        passa pelas mesmas permissões do BURO: o padrão é perguntar, e as que podem apagar perguntam sempre. Para cada
        pedido o BURO escolhe só as ferramentas que importam, então funciona bem até com modelos pequenos. O que um
        servidor devolve é tratado como dado, nunca como ordem.
      </p>
      {error && (
        <div className="error-text" role="alert">
          {errorMessage(error)}
        </div>
      )}
      {data?.catalogError && <div className="error-text">Catálogo recusado: {data.catalogError}</div>}
      <h3 className="sub">Meus servidores</h3>
      {data && data.servers.length === 0 && <p className="muted small">Nenhum servidor ainda.</p>}
      <ul className="skill-list">
        {data?.servers.map((s) => (
          <ServerCard key={s.id} s={s} />
        ))}
      </ul>
      {manual ? (
        <ManualForm onDone={() => setManual(false)} />
      ) : (
        <button type="button" className="ghost-btn small" onClick={() => setManual(true)}>
          <Icon name="plus" size={14} /> Adicionar servidor
        </button>
      )}
      <h3 className="sub">Catálogo verificado</h3>
      <p className="field-help">
        Versões fixas e catálogo assinado. O que precisa de Node ou Python roda com um bun ou uv próprio, baixado para a
        pasta do BURO: nada é instalado no sistema.
      </p>
      <ul className="skill-list">
        {data?.catalog.map((c) => (
          <CatalogRow key={c.id} item={c} />
        ))}
      </ul>
    </div>
  );
}
