import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { TelegramStatus } from '@buro/shared-types';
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

export function ConnectionsSettings() {
  return (
    <div className="settings-body">
      <h2>Conexões</h2>
      <p className="field-help">
        Use o BURO fora do computador. Tudo continua rodando aqui; o BURO só faz conexões de saída e não abre portas.
      </p>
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
