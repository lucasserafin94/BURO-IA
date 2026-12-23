import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { RemoteStatus, TelegramStatus, WhatsAppScope, WhatsAppStatus } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

const key = ['telegram-status'] as const;

function TelegramCard() {
  const qc = useQueryClient();
  const status = useQuery({
    queryKey: key,
    queryFn: api.telegramStatus,
    // While a pairing code is active, watch for the chat to appear.
    refetchInterval: (q) => (q.state.data?.pairingCode ? 2000 : 15000),
  });
  const [token, setToken] = useState('');
  const set = (s: TelegramStatus) => qc.setQueryData(key, s);
  const connect = useMutation({ mutationFn: api.telegramConnect, onSuccess: (s) => (set(s), setToken('')) });
  const toggle = useMutation({ mutationFn: api.telegramSetEnabled, onSuccess: set });
  const pair = useMutation({ mutationFn: api.telegramStartPairing, onSuccess: set });
  const removeChat = useMutation({ mutationFn: api.telegramRemoveChat, onSuccess: set });
  const disconnect = useMutation({ mutationFn: api.telegramDisconnect, onSuccess: set });
  const s = status.data;
  const err = connect.error ?? toggle.error ?? pair.error ?? removeChat.error ?? disconnect.error ?? status.error;

  return (
    <div className="connector-card">
      <div className="connector-head">
        <div>
          <div className="connector-title">Telegram</div>
          <div className="muted small">
            {s?.configured
              ? s.running
                ? `Ativo como @${s.botUsername ?? 'bot'}`
                : s.enabled
                  ? 'Conectando…'
                  : 'Pausado'
              : 'Converse com o BURO pelo celular, de qualquer lugar.'}
          </div>
        </div>
        {s?.configured && (
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked={s.enabled}
              onChange={(e) => toggle.mutate(e.target.checked)}
              aria-label="Ativar Telegram"
            />
            Ativo
          </label>
        )}
      </div>

      {s && !s.configured && (
        <>
          <ol className="connector-steps">
            <li>
              No Telegram, abra o <b>@BotFather</b>, envie <code>/newbot</code> e escolha um nome.
            </li>
            <li>Copie o token que ele enviar e cole aqui. Ele fica no cofre de senhas do sistema.</li>
          </ol>
          <form
            className="memory-add"
            onSubmit={(e) => {
              e.preventDefault();
              connect.mutate(token);
            }}
          >
            <input
              type="password"
              value={token}
              autoComplete="off"
              placeholder="123456789:AA…"
              onChange={(e) => setToken(e.target.value)}
              aria-label="Token do bot do Telegram"
            />
            <button type="submit" className="primary-btn small" disabled={!token.trim() || connect.isPending}>
              {connect.isPending ? 'Verificando…' : 'Conectar'}
            </button>
          </form>
        </>
      )}

      {s?.configured && (
        <>
          <h3 className="sub">Chats autorizados</h3>
          {s.chats.length === 0 ? (
            <div className="muted small">Nenhum ainda. Gere um código e envie ao bot.</div>
          ) : (
            <ul className="memory-list">
              {s.chats.map((c) => (
                <li key={c.chatId}>
                  <span>{c.name}</span>
                  <span className="muted small">{new Date(c.pairedAt).toLocaleDateString('pt-BR')}</span>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label={`Remover ${c.name}`}
                    onClick={() => removeChat.mutate(c.chatId)}
                  >
                    <Icon name="x" size={14} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {s.pairingCode ? (
            <div className="pairing-code">
              <div className="muted small">
                Envie este código para <b>@{s.botUsername}</b> no Telegram (vale por{' '}
                {Math.ceil((s.pairingSecondsLeft ?? 0) / 60)} min):
              </div>
              <div className="pairing-digits">{s.pairingCode}</div>
            </div>
          ) : (
            <button type="button" className="ghost-btn small" onClick={() => pair.mutate()}>
              Conectar um chat
            </button>
          )}
          <p className="field-help">
            As mensagens passam pelos servidores do Telegram (bots não têm criptografia de ponta a ponta). O BURO só
            responde aos chats autorizados; ações no computador pedem sua autorização por botões.
          </p>
          <button type="button" className="ghost-btn small danger" onClick={() => disconnect.mutate()}>
            Desconectar e apagar o token
          </button>
        </>
      )}
      {s?.lastError && <div className="error-text">{s.lastError}</div>}
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}

const remoteKey = ['remote-status'] as const;

const SCOPE_LABELS: Record<string, string> = {
  settings: 'Configurações (internet, instalação automática, modelo)',
  models: 'Modelos (instalar, remover, carregar)',
  tasks: 'Tarefas e lembretes',
  memory: 'Memória',
  skills: 'Skills',
  conversations: 'Renomear, apagar e exportar conversas',
  browser: 'Ver e usar o navegador do BURO',
};

function QrCode({ rows }: { rows: string[] }) {
  const n = rows.length;
  if (n === 0) return null;
  const q = 4; // quiet zone
  const size = n + 2 * q;
  return (
    <svg
      className="remote-qr"
      viewBox={`0 0 ${size} ${size}`}
      role="img"
      aria-label="QR code de pareamento"
      shapeRendering="crispEdges"
    >
      <rect width={size} height={size} fill="#fff" />
      {rows.flatMap((row, y) =>
        [...row].map((c, x) =>
          c === '1' ? <rect key={`${x}-${y}`} x={x + q} y={y + q} width={1} height={1} fill="#000" /> : null,
        ),
      )}
    </svg>
  );
}

function RemoteCard() {
  const qc = useQueryClient();
  const status = useQuery({
    queryKey: remoteKey,
    queryFn: api.remoteStatus,
    refetchInterval: (q) => (q.state.data?.pairing || q.state.data?.pending ? 1500 : 5000),
  });
  const [relay, setRelay] = useState('');
  const set = (s: RemoteStatus) => qc.setQueryData(remoteKey, s);
  const configure = useMutation({
    mutationFn: (v: { enabled: boolean; relayUrl: string }) => api.remoteConfigure(v.enabled, v.relayUrl),
    onSuccess: set,
  });
  const pair = useMutation({ mutationFn: api.remoteStartPairing, onSuccess: set });
  // One click at home: BURO starts its own relay on the Wi-Fi and shows the
  // QR code as soon as it is connected to it.
  const home = useMutation({
    mutationFn: async () => {
      let st = await api.remoteEnableHome();
      for (let i = 0; i < 20 && !st.connected; i++) {
        await new Promise((r) => setTimeout(r, 300));
        st = await api.remoteStatus();
      }
      return st.connected ? api.remoteStartPairing() : st;
    },
    onSuccess: set,
  });
  const confirm = useMutation({ mutationFn: api.remoteConfirmPairing, onSuccess: set });
  const revoke = useMutation({ mutationFn: api.remoteRevokeDevice, onSuccess: set });
  const setScope = useMutation({
    mutationFn: (v: { deviceId: string; scope: string; allowed: boolean }) =>
      api.remoteSetDeviceScope(v.deviceId, v.scope, v.allowed),
    onSuccess: set,
  });
  const s = status.data;
  const err =
    home.error ?? configure.error ?? pair.error ?? confirm.error ?? revoke.error ?? setScope.error ?? status.error;
  const relayValue = relay || s?.relayUrl || '';

  return (
    <div className="connector-card">
      <div className="connector-head">
        <div>
          <div className="connector-title">App BURO no celular</div>
          <div className="muted small">
            {s?.enabled
              ? s.connected
                ? 'Ligado: celulares pareados alcançam este computador'
                : 'Conectando ao relay…'
              : 'Converse e mande o BURO trabalhar aqui, de qualquer lugar. Cifrado de ponta a ponta.'}
          </div>
        </div>
        {s?.enabled && (
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked
              onChange={() => configure.mutate({ enabled: false, relayUrl: s.relayUrl })}
              aria-label="Desligar acesso pelo celular"
            />
            Ativo
          </label>
        )}
      </div>

      {s && !s.enabled && (
        <>
          <div className="remote-actions">
            <button type="button" className="primary-btn" disabled={home.isPending} onClick={() => home.mutate()}>
              {home.isPending ? 'Preparando…' : 'Usar em casa (mesmo Wi-Fi)'}
            </button>
          </div>
          <p className="field-help">
            O celular precisa estar no mesmo Wi-Fi deste computador. Se o Windows perguntar se libera o BURO na rede,
            permita só em <b>redes privadas</b>.
          </p>
          <details className="remote-advanced">
            <summary className="muted small">Usar de qualquer lugar (trabalho, 4G)</summary>
            <p className="field-help">
              Precisa de um BURO Relay na internet, com <code>wss://</code>. O guia passo a passo está em{' '}
              <code>docs/remote/DEPLOY.md</code>.
            </p>
            <form
              className="memory-add"
              onSubmit={(e) => {
                e.preventDefault();
                configure.mutate({ enabled: true, relayUrl: relayValue });
              }}
            >
              <input
                value={relayValue}
                autoComplete="off"
                placeholder="wss://relay.seu-dominio.com"
                onChange={(e) => setRelay(e.target.value)}
                aria-label="Endereço do BURO Relay"
              />
              <button type="submit" className="primary-btn small" disabled={!relayValue.trim() || configure.isPending}>
                Ativar
              </button>
            </form>
          </details>
        </>
      )}

      {s?.enabled && (
        <>
          {s.pending && (
            <div className="pairing-code">
              <div>
                <b>{s.pending.deviceName}</b> quer se conectar. Confira se o celular mostra o mesmo código:
              </div>
              <div className="pairing-digits">
                {s.pending.sas.slice(0, 3)} {s.pending.sas.slice(3)}
              </div>
              <div className="remote-actions">
                <button type="button" className="primary-btn small" onClick={() => confirm.mutate(true)}>
                  É o mesmo código: permitir
                </button>
                <button type="button" className="ghost-btn small danger" onClick={() => confirm.mutate(false)}>
                  Recusar
                </button>
              </div>
            </div>
          )}

          <h3 className="sub">Celulares pareados</h3>
          {s.devices.length === 0 ? (
            <div className="muted small">Nenhum ainda.</div>
          ) : (
            <ul className="memory-list">
              {s.devices.map((d) => (
                <li key={d.deviceId}>
                  <span>
                    {d.name} {d.online && <span className="badge">online</span>}
                  </span>
                  <span className="muted small">{new Date(d.pairedAt).toLocaleDateString('pt-BR')}</span>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label={`Remover ${d.name}`}
                    onClick={() => revoke.mutate(d.deviceId)}
                  >
                    <Icon name="x" size={14} />
                  </button>
                  <details className="remote-scopes">
                    <summary className="muted small">O que este celular pode fazer</summary>
                    <div className="muted small">
                      Conversar e pedir ações ao agente é sempre permitido (cada ação pede autorização). Ligar a
                      internet, a instalação automática ou apagar algo pede biometria no celular.
                    </div>
                    {d.scopes.map((sc) => (
                      <label key={sc.scope} className="toggle-inline">
                        <input
                          type="checkbox"
                          checked={sc.allowed}
                          onChange={(e) =>
                            setScope.mutate({ deviceId: d.deviceId, scope: sc.scope, allowed: e.target.checked })
                          }
                        />
                        {SCOPE_LABELS[sc.scope] ?? sc.scope}
                      </label>
                    ))}
                  </details>
                </li>
              ))}
            </ul>
          )}

          {s.pairing && !s.pending ? (
            <div className="pairing-code">
              <div className="muted small">
                No app BURO do celular, toque em <b>Parear</b> e leia este código (vale por{' '}
                {Math.ceil(s.pairing.secondsLeft / 60)} min, uma vez só):
              </div>
              <QrCode rows={s.pairing.qr} />
              <details>
                <summary className="muted small">Sem câmera? Copie o link de pareamento</summary>
                <input
                  readOnly
                  value={s.pairing.link}
                  aria-label="Link de pareamento"
                  onFocus={(e) => e.target.select()}
                />
              </details>
            </div>
          ) : (
            !s.pending && (
              <button type="button" className="ghost-btn small" disabled={!s.connected} onClick={() => pair.mutate()}>
                Parear um celular
              </button>
            )
          )}
          {s.relayUrl.startsWith('ws://') && (
            <p className="field-help">
              <b>Em casa:</b> o celular precisa estar no mesmo Wi-Fi deste computador.
            </p>
          )}
          <p className="field-help">
            Relay: <code>{s.relayUrl}</code>. {relayReach(s.relayUrl)} O relay repassa mensagens cifradas (Noise) e não
            consegue lê-las. Toda resposta e toda ação acontecem aqui; ações no computador pedem sua autorização no
            celular ou aqui.
          </p>
        </>
      )}
      {s?.lastError && <div className="error-text">{s.lastError}</div>}
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}

const waKey = ['whatsapp-status'] as const;

const WA_SCOPES: { scope: WhatsAppScope; label: string; help: string }[] = [
  {
    scope: 'selfOnly',
    label: 'Só comigo (recomendado)',
    help: 'O BURO responde apenas na conversa “Mensagem para você”, do seu próprio número.',
  },
  {
    scope: 'allowlist',
    label: 'Comigo e os números da lista',
    help: 'Além de você, só os números que você adicionar abaixo.',
  },
  {
    scope: 'allContacts',
    label: 'Qualquer conversa individual',
    help: 'Qualquer pessoa que mandar mensagem para este número recebe resposta do BURO.',
  },
];

const plus = (n: string | null) => (n ? `+${n}` : '');

function WhatsAppCard() {
  const qc = useQueryClient();
  const status = useQuery({
    queryKey: waKey,
    queryFn: api.whatsappStatus,
    // While waiting for the QR scan, watch closely.
    refetchInterval: (q) => {
      const p = q.state.data?.phase;
      return p === 'qr' || p === 'starting' ? 1500 : q.state.data?.enabled ? 5000 : 15000;
    },
  });
  const [number, setNumber] = useState('');
  const [name, setName] = useState('');
  const [confirmForget, setConfirmForget] = useState(false);
  const set = (s: WhatsAppStatus) => qc.setQueryData(waKey, s);
  const toggle = useMutation({ mutationFn: api.whatsappSetEnabled, onSuccess: set });
  const scope = useMutation({ mutationFn: api.whatsappSetScope, onSuccess: set });
  const add = useMutation({
    mutationFn: (c: { number: string; name: string }) => api.whatsappAddContact(c.number, c.name),
    onSuccess: (s) => (set(s), setNumber(''), setName('')),
  });
  const remove = useMutation({ mutationFn: api.whatsappRemoveContact, onSuccess: set });
  const forget = useMutation({
    mutationFn: api.whatsappForget,
    onSuccess: (s) => (set(s), setConfirmForget(false)),
  });
  const s = status.data;
  const err = toggle.error ?? scope.error ?? add.error ?? remove.error ?? forget.error ?? status.error;
  const linked = s?.hasSession ?? false;
  const pairing = !linked && (s?.phase === 'starting' || s?.phase === 'qr');

  const line = !s
    ? ''
    : s.phase === 'connected'
      ? `Conectado como ${plus(s.account)}`
      : s.phase === 'qr'
        ? 'Escaneie o QR com o celular'
        : s.phase === 'starting'
          ? 'Conectando…'
          : s.phase === 'reconnecting'
            ? 'Reconectando…'
            : linked
              ? `Pausado (${plus(s.account)})`
              : 'Converse com o BURO pela conversa “Mensagem para você”.';

  return (
    <div className="connector-card">
      <div className="connector-head">
        <div>
          <div className="connector-title">
            WhatsApp <span className="badge warn">Não oficial</span>
          </div>
          <div className="muted small">{line}</div>
        </div>
        {s && linked && (
          <label className="toggle-inline">
            <input
              type="checkbox"
              checked={s.enabled}
              onChange={(e) => toggle.mutate(e.target.checked)}
              aria-label="Ativar WhatsApp"
            />
            Ativo
          </label>
        )}
      </div>

      <div className="notice-card">
        <b>Método não oficial.</b> O BURO entra no seu WhatsApp como um aparelho conectado, do mesmo jeito que o
        WhatsApp Web. O WhatsApp não autoriza programas de terceiros e pode restringir ou banir a conta. Se puder, use
        um número dedicado ao BURO.
      </div>

      {s && !linked && !pairing && (
        <>
          <ol className="connector-steps">
            <li>Clique em Conectar: o BURO mostra um QR code.</li>
            <li>
              No celular, abra o WhatsApp → <b>Configurações</b> → <b>Aparelhos conectados</b> →{' '}
              <b>Conectar um aparelho</b> e aponte para o QR.
            </li>
            <li>
              Mande uma mensagem para você mesmo (conversa <b>“Mensagem para você”</b>) e o BURO responde.
            </li>
          </ol>
          <button
            type="button"
            className="primary-btn small"
            onClick={() => toggle.mutate(true)}
            disabled={toggle.isPending}
          >
            Conectar
          </button>
        </>
      )}

      {s && pairing && (
        <div className="pairing-code">
          {s.qr.length > 0 ? (
            <>
              <QrCode rows={s.qr} />
              <div className="muted small">
                WhatsApp → Configurações → Aparelhos conectados → Conectar um aparelho. O código muda sozinho
                {s.qrSecondsLeft != null ? ` (este vale mais ${s.qrSecondsLeft} s)` : ''}.
              </div>
            </>
          ) : (
            <div className="muted small">Preparando o QR code…</div>
          )}
          <button type="button" className="ghost-btn small" onClick={() => toggle.mutate(false)}>
            Cancelar
          </button>
        </div>
      )}

      {s && linked && (
        <>
          <h3 className="sub">Quem o BURO responde</h3>
          {WA_SCOPES.map((o) => (
            <label key={o.scope} className="toggle-inline">
              <input
                type="radio"
                name="whatsapp-scope"
                checked={s.scope === o.scope}
                onChange={() => scope.mutate(o.scope)}
              />
              <span>
                {o.label}
                <span className="muted small"> — {o.help}</span>
              </span>
            </label>
          ))}
          {s.scope !== 'selfOnly' && (
            <p className="field-help">
              Outros contatos recebem só respostas de conversa: com eles o BURO não mexe no computador, não usa a
              internet, não cria lembretes e não vê sua memória nem seus arquivos. Grupos nunca são respondidos.
            </p>
          )}

          {s.scope === 'allowlist' && (
            <>
              <h3 className="sub">Números liberados</h3>
              {s.allowed.length === 0 ? (
                <div className="muted small">Nenhum ainda.</div>
              ) : (
                <ul className="memory-list">
                  {s.allowed.map((a) => (
                    <li key={a.number}>
                      <span>{a.name || plus(a.number)}</span>
                      <span className="muted small">{plus(a.number)}</span>
                      <button
                        type="button"
                        className="icon-btn"
                        aria-label={`Remover ${a.name || a.number}`}
                        onClick={() => remove.mutate(a.number)}
                      >
                        <Icon name="x" size={14} />
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              <form
                className="memory-add"
                onSubmit={(e) => {
                  e.preventDefault();
                  add.mutate({ number, name });
                }}
              >
                <input
                  value={number}
                  inputMode="tel"
                  placeholder="+55 11 91234-5678"
                  onChange={(e) => setNumber(e.target.value)}
                  aria-label="Número do WhatsApp com código do país"
                />
                <input
                  value={name}
                  placeholder="Nome (opcional)"
                  onChange={(e) => setName(e.target.value)}
                  aria-label="Nome do contato"
                />
                <button type="submit" className="primary-btn small" disabled={!number.trim() || add.isPending}>
                  Adicionar
                </button>
              </form>
            </>
          )}

          <p className="field-help">
            Escreva para você mesmo no WhatsApp. As respostas começam com <code>[BURO]</code>; <code>/parar</code>{' '}
            interrompe. Ações no computador pedem autorização aqui no PC ou no app BURO do celular, nunca pelo WhatsApp.
            As chaves da sessão ficam só neste computador.
          </p>
          {confirmForget ? (
            <div className="remote-actions">
              <span className="small">Desconectar o aparelho e apagar a sessão deste computador?</span>
              <button
                type="button"
                className="ghost-btn small danger"
                onClick={() => forget.mutate()}
                disabled={forget.isPending}
              >
                {forget.isPending ? 'Apagando…' : 'Sim, apagar'}
              </button>
              <button type="button" className="ghost-btn small" onClick={() => setConfirmForget(false)}>
                Cancelar
              </button>
            </div>
          ) : (
            <button type="button" className="ghost-btn small danger" onClick={() => setConfirmForget(true)}>
              Desconectar e apagar a sessão
            </button>
          )}
        </>
      )}
      {s?.lastError && <div className="error-text">{s.lastError}</div>}
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
    </div>
  );
}

/**
 * How this computer reaches the relay. The home relay (`ws://`) listens on
 * a port of the local network, so "outgoing only" is not true there.
 */
export function relayReach(relayUrl: string): string {
  if (!relayUrl.startsWith('ws://')) return 'Este computador só faz conexões de saída.';
  let port = '';
  try {
    port = new URL(relayUrl).port;
  } catch {
    // Not a valid URL: describe it without the port.
  }
  return port
    ? `O BURO abriu a porta ${port} só na rede local deste computador para o celular se conectar.`
    : 'O BURO abriu uma porta só na rede local deste computador para o celular se conectar.';
}

export function ConnectionsSettings() {
  return (
    <div className="settings-body">
      <h2>Conexões</h2>
      <p className="field-help">
        Use o BURO fora do computador. Tudo continua rodando aqui. Pela internet, o BURO só faz conexões de saída; no
        modo em casa, ele abre uma porta só na rede local (Wi-Fi).
      </p>
      <RemoteCard />
      <TelegramCard />
      <WhatsAppCard />
      <div className="connector-card muted-card">
        <span className="badge muted-badge">Ainda não implementado</span>
        <div className="connector-title">Discord</div>
        <p className="field-help">Planejado: bot pessoal com a mesma regra de pareamento do Telegram.</p>
      </div>
    </div>
  );
}
