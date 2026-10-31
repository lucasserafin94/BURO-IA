import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { RemoteStatus, TelegramStatus } from '@buro/shared-types';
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
      {err && <div className="error-text">{errorMessage(err)}</div>}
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
            Relay: <code>{s.relayUrl}</code>. Este computador só faz conexões de saída. O relay repassa mensagens
            cifradas (Noise) e não consegue lê-las. Toda resposta e toda ação acontecem aqui; ações no computador pedem
            sua autorização no celular ou aqui.
          </p>
        </>
      )}
      {s?.lastError && <div className="error-text">{s.lastError}</div>}
      {err && <div className="error-text">{errorMessage(err)}</div>}
    </div>
  );
}

export function ConnectionsSettings() {
  return (
    <div className="settings-body">
      <h2>Conexões</h2>
      <p className="field-help">
        Use o BURO fora do computador. Tudo continua rodando aqui; o BURO só faz conexões de saída e não abre portas.
      </p>
      <RemoteCard />
      <TelegramCard />
      <div className="connector-card muted-card">
        <div className="connector-title">WhatsApp</div>
        <p className="field-help">
          Não disponível. A API oficial exige um servidor público recebendo conexões da Meta e uma conta empresarial, e
          as alternativas não oficiais violam os termos do WhatsApp e podem bloquear seu número. Use o Telegram.
        </p>
      </div>
      <div className="connector-card muted-card">
        <span className="badge muted-badge">Ainda não implementado</span>
        <div className="connector-title">Discord</div>
        <p className="field-help">Planejado: bot pessoal com a mesma regra de pareamento do Telegram.</p>
      </div>
    </div>
  );
}
