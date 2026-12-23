import { useState } from 'react';
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { Conversation, MessageHit, SearchHit } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { PALETTE_KEYS } from '../lib/commands';
import { forgetConversation } from '../lib/conversations';
import { chatResultLabel, useChat, useUi } from '../store/ui';
import { hasDraft, useDrafts } from '../store/drafts';
import { LoadError } from './ErrorBoundary';
import { Icon, Logo } from './Icon';
import { Snippet } from './Snippet';

const WROTE: Partial<Record<MessageHit['role'], string>> = { user: 'Você', assistant: 'BURO' };

function groupLabel(iso: string): string {
  const d = new Date(iso);
  const now = new Date();
  const days = Math.floor((now.setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 86_400_000);
  if (days <= 0) return 'Hoje';
  if (days === 1) return 'Ontem';
  if (days < 7) return 'Últimos 7 dias';
  return 'Anteriores';
}

function ConversationRow({
  c,
  active,
  onProblem,
}: {
  c: Conversation;
  active: boolean;
  /** Something asked here was not done (null = asking again). */
  onProblem: (text: string | null) => void;
}) {
  const qc = useQueryClient();
  const setActive = useUi((s) => s.setActiveConversation);
  const [mode, setMode] = useState<'view' | 'rename' | 'confirm'>('view');
  const [title, setTitle] = useState(c.title);
  // Work in the background shows here, so a request for authorization is not missed.
  const waiting = useChat((s) => !!s.streams[c.id]?.approval);
  const answering = useChat((s) => {
    const stream = s.streams[c.id];
    return !!stream && (stream.pendingUserText !== null || stream.assistantId !== null);
  });
  const result = useUi((s) => s.unreadChatResults[c.id]);
  const draft = useDrafts((s) => hasDraft(s.drafts[c.id]));
  const draftOnDisk = useDrafts((s) => !!s.onDisk[c.id]);

  const rename = useMutation({
    mutationFn: (t: string) => api.renameConversation(c.id, t),
    onMutate: () => onProblem(null),
    onError: (e) => onProblem(`Não consegui renomear a conversa: ${errorMessage(e)}`),
    onSettled: () => qc.invalidateQueries({ queryKey: ['conversations'] }),
  });
  const remove = useMutation({
    mutationFn: () => api.deleteConversation(c.id),
    onMutate: () => onProblem(null),
    onError: (e) => {
      setMode('view');
      onProblem(`Não consegui excluir a conversa: ${errorMessage(e)}`);
    },
    onSuccess: () => forgetConversation(qc, c.id),
    onSettled: () => qc.invalidateQueries({ queryKey: ['conversations'] }),
  });

  if (mode === 'rename') {
    return (
      <form
        className="conv-row editing"
        onSubmit={(e) => {
          e.preventDefault();
          const t = title.trim();
          if (t) rename.mutate(t);
          setMode('view');
        }}
      >
        <input
          autoFocus
          value={title}
          maxLength={120}
          onChange={(e) => setTitle(e.target.value)}
          onBlur={() => setMode('view')}
          onKeyDown={(e) => e.key === 'Escape' && setMode('view')}
          aria-label="Novo título"
        />
      </form>
    );
  }
  if (mode === 'confirm') {
    return (
      <div className="conv-row confirm">
        <span>Excluir conversa?</span>
        <button
          type="button"
          className="ghost-btn small danger"
          onClick={() => remove.mutate()}
          disabled={remove.isPending}
        >
          Excluir
        </button>
        <button type="button" className="ghost-btn small" onClick={() => setMode('view')}>
          Cancelar
        </button>
      </div>
    );
  }
  return (
    <div className={`conv-row${active ? ' active' : ''}`}>
      <button
        type="button"
        className="conv-title"
        onClick={() => setActive(c.id)}
        title={c.title}
        aria-current={active ? 'page' : undefined}
      >
        {c.parentId && <Icon name="branch" size={13} className="conv-branch-icon" />}
        {c.title}
      </button>
      {waiting ? (
        <span className="conv-state waiting" title="Aguardando sua autorização">
          autorizar?
        </span>
      ) : answering ? (
        <span className="conv-state" role="img" title="Respondendo…" aria-label="Respondendo…" />
      ) : result ? (
        <span
          className={`conv-state result ${result}`}
          role="img"
          title={chatResultLabel[result]}
          aria-label={chatResultLabel[result]}
        >
          <Icon name={result === 'complete' ? 'check' : result === 'cancelled' ? 'x' : 'alert'} size={14} />
        </span>
      ) : draft && !active ? (
        <span
          className="conv-state draft"
          title={
            draftOnDisk
              ? 'Você começou uma mensagem e não enviou'
              : 'Você começou uma mensagem e não enviou. Ela some se o BURO fechar'
          }
        >
          Rascunho
        </span>
      ) : null}
      <div className="conv-actions">
        <button
          type="button"
          className="icon-btn tiny"
          aria-label="Renomear"
          onClick={() => {
            setTitle(c.title);
            setMode('rename');
          }}
        >
          <Icon name="edit" size={14} />
        </button>
        <button type="button" className="icon-btn tiny" aria-label="Excluir" onClick={() => setMode('confirm')}>
          <Icon name="trash" size={14} />
        </button>
      </div>
    </div>
  );
}

export function Sidebar() {
  const qc = useQueryClient();
  const [query, setQuery] = useState('');
  const asked = query.trim();
  const activeId = useUi((s) => s.activeConversationId);
  const startConversation = useUi((s) => s.startConversation);
  const openSettings = useUi((s) => s.openSettings);
  const openMessage = useUi((s) => s.openMessage);
  const setPaletteOpen = useUi((s) => s.setPaletteOpen);

  const list = useQuery({
    queryKey: asked ? qk.search(asked) : qk.conversations(),
    queryFn: (): Promise<(Conversation | SearchHit)[]> =>
      asked ? api.searchConversations(asked) : api.listConversations(),
    // While a search runs the list stays, instead of blinking empty.
    placeholderData: keepPreviousData,
  });
  const hits = (list.data ?? []).map((c): SearchHit => ('conversation' in c ? c : { conversation: c, messages: [] }));
  const [problem, setProblem] = useState<string | null>(null);

  const create = useMutation({
    mutationFn: api.createConversation,
    onMutate: () => setProblem(null),
    onError: (e) => setProblem(`Não consegui criar a conversa: ${errorMessage(e)}`),
    onSuccess: (c) => {
      // What was written on the new-chat screen goes along.
      startConversation(c.id);
      void qc.invalidateQueries({ queryKey: ['conversations'] });
    },
  });

  const groups: [string, SearchHit[]][] = [];
  for (const hit of hits) {
    const label = groupLabel(hit.conversation.updatedAt);
    const g = groups.find(([l]) => l === label);
    if (g) g[1].push(hit);
    else groups.push([label, [hit]]);
  }

  return (
    <aside className="sidebar">
      <div className="sidebar-head">
        <div className="brand">
          <Logo size={26} />
          <span>BURO</span>
        </div>
      </div>
      <button type="button" className="new-chat" onClick={() => create.mutate()} disabled={create.isPending}>
        <Icon name="plus" size={16} />
        Nova conversa
      </button>
      <div className="search">
        <Icon name="search" size={15} />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Buscar conversas"
          aria-label="Buscar conversas"
        />
        <button
          type="button"
          className="palette-key"
          title="Abrir conversas, comandos e configurações pelo teclado"
          aria-label={`Abrir comandos (${PALETTE_KEYS})`}
          onClick={() => setPaletteOpen(true)}
        >
          {PALETTE_KEYS}
        </button>
      </div>
      <div className="sr-only" role="status">
        {asked && list.isSuccess && !list.isPlaceholderData
          ? `${hits.length} ${hits.length === 1 ? 'conversa encontrada' : 'conversas encontradas'}`
          : ''}
      </div>
      {problem && (
        <div className="error-text conv-problem" role="alert">
          {problem}
          <button type="button" className="icon-btn tiny" aria-label="Fechar" onClick={() => setProblem(null)}>
            <Icon name="x" size={12} />
          </button>
        </div>
      )}
      <nav className="conv-list" aria-label="Histórico">
        {list.isError && (
          <LoadError
            text={asked ? 'Não consegui buscar.' : 'Não consegui carregar suas conversas.'}
            error={list.error}
            retrying={list.isFetching}
            onRetry={() => void list.refetch()}
          />
        )}
        {list.isPending && (
          <div className="conv-empty late" role="status">
            Carregando…
          </div>
        )}
        {groups.map(([label, items]) => (
          <div key={label} className="conv-group">
            <div className="conv-group-label">{label}</div>
            {items.map(({ conversation: c, messages }) => (
              <div key={c.id}>
                <ConversationRow c={c} active={c.id === activeId} onProblem={setProblem} />
                {messages.map((m) => (
                  <button
                    key={m.messageId}
                    type="button"
                    className="conv-hit"
                    title="Abrir a conversa nesta mensagem"
                    onClick={() => openMessage(c.id, m.messageId)}
                  >
                    {WROTE[m.role] && <span className="conv-hit-who">{WROTE[m.role]}: </span>}
                    <Snippet parts={m.snippet} />
                  </button>
                ))}
              </div>
            ))}
          </div>
        ))}
        {list.isSuccess && !list.isPlaceholderData && hits.length === 0 && (
          <div className="conv-empty">{asked ? 'Nada encontrado.' : 'Suas conversas aparecem aqui.'}</div>
        )}
      </nav>
      <div className="sidebar-foot">
        <button type="button" className="foot-btn" title="Tarefas" onClick={() => openSettings('tasks')}>
          <Icon name="bolt" size={16} />
          <span className="foot-label">Tarefas</span>
        </button>
        <button type="button" className="foot-btn" title="Skills" onClick={() => openSettings('skills')}>
          <Icon name="chip" size={16} />
          <span className="foot-label">Skills</span>
        </button>
        <button type="button" className="foot-btn" title="Configurações" onClick={() => openSettings('general')}>
          <Icon name="settings" size={16} />
          <span className="foot-label">Configurações</span>
        </button>
        <span className="badge local" title="Tudo roda neste computador">
          <Icon name="lock" size={12} /> LOCAL
        </span>
      </div>
    </aside>
  );
}
