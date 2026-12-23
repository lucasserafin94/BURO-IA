import { useEffect, useMemo, useState } from 'react';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ExportFormat, Message } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { editChat, lastAnswerId, qk, regenerateChat, sendChat, showVersion, sideEffectsAfter } from '../lib/chat';
import { isCloudRef } from '../lib/cloud';
import { ModelControlsBar, ModelPicker } from './ModelControls';
import { ModelSwitchBar } from './ModelSwitchBar';
import { useChat, useJobs, useUi } from '../store/ui';
import { draftTarget, NEW_CHAT, useDrafts, type AgentMode, type Draft } from '../store/drafts';
import { useSettingsPatch } from '../lib/settings';
import { ErrorBoundary, LoadError } from './ErrorBoundary';
import { Composer, stage } from './Composer';
import { Activity } from './Activity';
import { DownloadsMenu } from './DownloadsMenu';
import { MessageItem } from './MessageItem';
import { switcherPlaces, VersionSwitcher } from './VersionSwitcher';
import { TeamMenu, useTeam } from './TeamMenu';
import { DiscardedChanges, ProjectMenu, useProject, useTerminal } from './ProjectMenu';
import { ProjectTerminal } from './ProjectTerminal';
import { useCanvas } from '../lib/canvas';
import { Icon, Logo } from './Icon';
import { FollowLatest } from './FollowLatest';
import { BranchDialog, conversationFamily } from './BranchDialog';

const SUGGESTIONS = [
  'Explique como funciona a IA local, em linguagem simples',
  'Escreva uma função em Python que remove duplicados de uma lista',
  'Me ajude a planejar uma semana de estudos',
];

function ExportMenu({ conversationId }: { conversationId: string }) {
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  const doExport = async (format: ExportFormat) => {
    setOpen(false);
    try {
      if (!(await api.exportConversation(conversationId, format))) return;
      setStatus('Exportado');
      void qc.invalidateQueries({ queryKey: qk.outputs(conversationId) });
    } catch (e) {
      setStatus(errorMessage(e));
    }
    setTimeout(() => setStatus(null), 2500);
  };
  return (
    <div className="menu-wrap">
      <button type="button" className="ghost-btn" onClick={() => setOpen((v) => !v)} aria-haspopup="menu">
        <Icon name="share" size={15} />
        {status ?? 'Exportar'}
      </button>
      {open && (
        <div className="menu" role="menu" onMouseLeave={() => setOpen(false)}>
          <button type="button" role="menuitem" onClick={() => doExport('markdown')}>
            Markdown (.md)
          </button>
          <button type="button" role="menuitem" onClick={() => doExport('html')}>
            Página web (.html)
          </button>
          <button type="button" role="menuitem" onClick={() => doExport('json')}>
            Dados (.json)
          </button>
        </div>
      )}
    </div>
  );
}

/** Brings back the conversation's Canvas draft (shown only when there is one). */
function CanvasButton({ conversationId }: { conversationId: string }) {
  const hasDraft = useCanvas((s) => !!s.docs[conversationId]);
  const open = useCanvas((s) => s.openFor === conversationId);
  const [stored, setStored] = useState(false);
  useEffect(() => {
    try {
      setStored(localStorage.getItem(`buro.canvas.${conversationId}`) !== null);
    } catch {
      setStored(false);
    }
  }, [conversationId, hasDraft]);
  if (!hasDraft && !stored) return null;
  return (
    <button
      type="button"
      className={`icon-btn${open ? ' active' : ''}`}
      aria-pressed={open}
      aria-label={open ? 'Fechar o Canvas' : 'Abrir o Canvas'}
      title="Canvas"
      onClick={() => {
        if (open) useCanvas.getState().close();
        else {
          useUi.getState().setBrowserOpen(false);
          useCanvas.getState().reopen(conversationId);
        }
      }}
    >
      <Icon name="edit" />
    </button>
  );
}

const NO_MESSAGES: Message[] = [];
/** How long a message opened from a search stays marked. */
const FOUND_MS = 2500;

/** Brings the message a search found into view once its conversation is read; returns the one to mark. */
function useFoundMessage(activeId: string | null, messages: Message[] | undefined, reading: boolean) {
  const focus = useUi((s) => s.focusMessage);
  const clear = useUi((s) => s.clearFocusMessage);
  const [found, setFound] = useState<string | null>(null);
  useEffect(() => {
    if (!focus || focus.conversationId !== activeId || !messages) return;
    if (messages.some((m) => m.id === focus.messageId)) {
      const el = document.getElementById(`msg-${focus.messageId}`);
      el?.scrollIntoView({ block: 'center' });
      el?.focus({ preventScroll: true });
      setFound(focus.messageId);
    } else if (reading) {
      // The list in memory is from before that message.
      return;
    }
    clear();
  }, [focus, activeId, messages, reading, clear]);
  useEffect(() => {
    if (!found) return;
    const timer = setTimeout(() => setFound(null), FOUND_MS);
    return () => clearTimeout(timer);
  }, [found]);
  return found;
}

/** A message that cannot be drawn: its text can still be copied, and the others stay. */
function MessageError({ text, onRetry }: { text: string; onRetry: () => void }) {
  const [status, setStatus] = useState<string | null>(null);
  const copy = () =>
    navigator.clipboard.writeText(text).then(
      () => setStatus('Copiado'),
      () => setStatus('Não consegui copiar'),
    );
  return (
    <div className="msg error-banner" role="alert">
      <Icon name="alert" size={16} />
      <span>Não consegui mostrar esta mensagem.</span>
      {text && (
        <button type="button" className="ghost-btn small" onClick={() => void copy()}>
          {status ?? 'Copiar texto'}
        </button>
      )}
      <button type="button" className="ghost-btn small" onClick={onRetry}>
        Tentar de novo
      </button>
    </div>
  );
}

export function ChatView() {
  const qc = useQueryClient();
  const activeId = useUi((s) => s.activeConversationId);
  const startConversation = useUi((s) => s.startConversation);
  const openSettings = useUi((s) => s.openSettings);
  const stream = useChat((s) => (activeId ? s.streams[activeId] : undefined));
  const clearError = useChat((s) => s.clearError);
  const jobs = useJobs((s) => s.jobs);
  const modelOverride = useUi((s) => s.modelOverride);
  const setModelOverride = useUi((s) => s.setModelOverride);
  const browserOpen = useUi((s) => s.browserOpen);
  const setBrowserOpen = useUi((s) => s.setBrowserOpen);
  const toggleInfoPanel = useUi((s) => s.toggleInfoPanel);
  // The browser and the activity cover the info panel: the button reflects what is on screen.
  const infoShown = useUi((s) => s.panelOpen && !s.browserOpen && !s.activityOpen);
  const sidebarOpen = useUi((s) => s.sidebarOpen);
  const toggleSidebar = useUi((s) => s.toggleSidebar);

  const { data: settings } = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const { data: conversations = [] } = useQuery({
    queryKey: qk.conversations(''),
    queryFn: () => api.listConversations(),
  });
  const history = useQuery({
    queryKey: qk.messages(activeId ?? ''),
    queryFn: () => api.getMessages(activeId ?? ''),
    enabled: !!activeId,
  });
  const messages = history.data ?? NO_MESSAGES;
  // Not read yet, or it failed: not the same as an empty conversation.
  const historyFailed = !!activeId && !history.data && history.isError;
  const historyLoading = !!activeId && !history.data && !history.isError;
  const found = useFoundMessage(activeId, history.data, history.isFetching);
  const { data: versions } = useQuery({
    queryKey: qk.versions(activeId ?? ''),
    queryFn: () => api.getVersions(activeId ?? ''),
    enabled: !!activeId,
  });
  const switchers = useMemo(() => switcherPlaces(messages, versions?.turns ?? []), [messages, versions]);
  const conversation = conversations.find((c) => c.id === activeId);
  // Guru: the team of this conversation, its @aliases and who wrote what.
  const team = useTeam(conversation ? (activeId ?? null) : null);
  const hasTeam = !!team && team.members.length > 0;
  const hasProject = !!useProject(conversation ? (activeId ?? null) : null).data;
  const terminalOpen = useTerminal((s) => s.open);
  const setTerminalOpen = useTerminal((s) => s.setOpen);
  const authorOf = (model: string | null | undefined) => {
    const m = model ? team?.members.find((x) => x.model === model) : undefined;
    return m ? `@${m.alias} · ${m.displayName} · ${m.cloud ? '☁ nuvem' : 'local'}` : undefined;
  };

  // What is written in a "só local" conversation is not saved on disk before it is sent.
  const localOnly = team?.localOnly;
  useEffect(() => {
    if (activeId && localOnly !== undefined) useDrafts.getState().setLocalOnly(activeId, localOnly);
  }, [activeId, localOnly]);

  const create = useMutation({ mutationFn: api.createConversation });
  const saveSettings = useSettingsPatch();
  const [dropError, setDropError] = useState<string | null>(null);

  const busy = !!stream && (stream.pendingUserText !== null || stream.assistantId !== null);

  const send = async (
    text: string,
    attachments: string[] = [],
    keepWorking = false,
    agentMode: AgentMode = 'auto',
    /** What was in the box, to put back if the conversation cannot be created. */
    written?: Draft,
  ) => {
    let id = activeId;
    if (!id) {
      // Effort chosen before the conversation existed goes with it.
      const draft = useUi.getState().controlsDraft;
      const c = await create.mutateAsync().catch(() => null);
      if (!c) {
        // The reason shows above the box (`create.error`).
        if (written)
          useDrafts.getState().update(NEW_CHAT, (d) => ({
            ...written,
            text: [written.text, d.text].filter(Boolean).join('\n\n'),
            files: [...written.files, ...d.files],
          }));
        return;
      }
      id = c.id;
      if (draft) await api.setModelControls(id, draft.model, draft.effort, draft.fast).catch(() => {});
      startConversation(id);
      qc.setQueryData<Message[]>(qk.messages(id), []);
    }
    await sendChat(qc, id, text, modelOverride, attachments, keepWorking, agentMode);
  };

  const stop = () => {
    if (activeId) void api.stopGeneration(activeId);
  };

  const rendered = messages;
  const firstStreaming = rendered.findIndex(
    (message) => message.status === 'streaming' || message.id === stream?.assistantId,
  );
  const branchEnd = firstStreaming < 0 ? rendered.length : firstStreaming;
  const lastAnswer = lastAnswerId(rendered);
  const [dragging, setDragging] = useState(false);
  const [branchFrom, setBranchFrom] = useState<{ conversationId: string; messageId: string | null } | null>(null);

  // Drag & drop files from the OS onto the chat. The webview event only
  // drives the hint; the backend records the dropped paths from the native
  // event and the UI just claims them (it never sends paths).
  useEffect(() => {
    let disposed = false;
    const unlisteners: (() => void)[] = [];
    const keep = (fn: () => void) => {
      if (disposed) fn();
      else unlisteners.push(fn);
    };
    void getCurrentWebview()
      .onDragDropEvent((e) => {
        if (e.payload.type === 'over' || e.payload.type === 'enter') setDragging(true);
        else setDragging(false);
      })
      .then(keep)
      .catch(() => {});
    void api
      .onFilesDropped(() => {
        // The conversation on screen now, even if another one is by the time they are read.
        const target = draftTarget(useUi.getState().activeConversationId ?? NEW_CHAT);
        setDropError(null);
        void api
          .attachDroppedFiles()
          .then((staged) => {
            if (staged.length) stage(target(), staged);
          })
          .catch((e: unknown) => setDropError(errorMessage(e)));
      })
      .then(keep)
      .catch(() => {});
    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, []);

  const showDetails = settings?.showDetails ?? false;
  const cloudChosen = isCloudRef(modelOverride) || (!!settings && !settings.autoMode && isCloudRef(settings.chatModel));
  const empty = rendered.length === 0 && !stream?.pendingUserText;
  // Creating only happens (and fails) on the new-chat screen.
  const problem =
    !activeId && create.error
      ? { text: `Não consegui criar a conversa: ${errorMessage(create.error)}`, clear: create.reset }
      : saveSettings.error
        ? {
            text: `Não consegui mudar esta configuração: ${errorMessage(saveSettings.error)}`,
            clear: saveSettings.reset,
          }
        : dropError
          ? { text: dropError, clear: () => setDropError(null) }
          : null;
  const assistantInList = stream?.assistantId ? rendered.some((m) => m.id === stream.assistantId) : false;

  return (
    <main className={`chat${dragging ? ' dragging' : ''}`}>
      <header className="chat-head">
        <div className="chat-head-start">
          <button
            type="button"
            className={`icon-btn${sidebarOpen ? ' active' : ''}`}
            onClick={toggleSidebar}
            aria-label={sidebarOpen ? 'Ocultar conversas' : 'Mostrar conversas'}
            aria-pressed={sidebarOpen}
            title={sidebarOpen ? 'Ocultar conversas' : 'Mostrar conversas'}
          >
            <Icon name="sidebar" />
          </button>
          {activeId && (
            <button
              type="button"
              className="icon-btn"
              title="Mostrar atividade do agente"
              aria-label="Mostrar atividade do agente"
              onClick={() => {
                useUi.getState().setBrowserOpen(false);
                useCanvas.getState().close();
                useUi.getState().showActivity(activeId);
              }}
            >
              <Icon name="bolt" size={15} />
            </button>
          )}
          <div className="chat-title">{conversation?.title ?? 'Nova conversa'}</div>
        </div>
        <div className="chat-head-actions">
          <ModelPicker value={modelOverride} onChange={setModelOverride} />
          {settings?.uncensoredMode && (
            <span className="uncensored-badge" title="Modo sem censura ativo — Configurações → Geral">
              <Icon name="sparkle" size={13} /> sem censura
            </span>
          )}
          {activeId && rendered.length > 0 && conversation && <ExportMenu conversationId={activeId} />}
          {conversation && (
            <button
              type="button"
              className="icon-btn"
              title="Ramificações da conversa"
              aria-label="Ramificações da conversa"
              onClick={() => setBranchFrom({ conversationId: conversation.id, messageId: null })}
            >
              <Icon name="branch" size={16} />
            </button>
          )}
          {activeId && conversation && <ProjectMenu conversationId={activeId} />}
          {activeId && conversation && <TeamMenu conversationId={activeId} />}
          {activeId && conversation && <CanvasButton conversationId={activeId} />}
          <DownloadsMenu />
          <button
            type="button"
            className={`icon-btn${browserOpen ? ' active' : ''}`}
            onClick={() => setBrowserOpen(!browserOpen)}
            aria-label={browserOpen ? 'Fechar navegador' : 'Abrir navegador'}
            aria-pressed={browserOpen}
            title="Navegador"
          >
            <Icon name="globe" />
          </button>
          <button
            type="button"
            className={`icon-btn${infoShown ? ' active' : ''}`}
            onClick={toggleInfoPanel}
            aria-label={infoShown ? 'Ocultar painel' : 'Mostrar painel'}
            aria-pressed={infoShown}
            title="Painel"
          >
            <Icon name="panel" />
          </button>
        </div>
      </header>

      <FollowLatest
        key={activeId ?? 'draft'}
        label="Mensagens da conversa"
        latestLabel="Ir para a mensagem mais recente"
      >
        {historyFailed ? (
          <LoadError
            text="Não consegui abrir as mensagens desta conversa."
            error={history.error}
            retrying={history.isFetching}
            onRetry={() => void history.refetch()}
          />
        ) : historyLoading && empty ? (
          <div className="loading-card late" role="status">
            Abrindo a conversa…
          </div>
        ) : empty ? (
          <div className="chat-empty">
            <Logo size={52} />
            <h1>O que vamos fazer hoje?</h1>
            <p>Escreva normalmente. O BURO escolhe e usa a IA certa, aqui no seu computador.</p>
            <div className="suggestions">
              {SUGGESTIONS.map((s) => (
                <button key={s} type="button" className="suggestion" onClick={() => void send(s)} disabled={busy}>
                  {s}
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className="messages">
            {rendered.flatMap((m, index) => {
              const live = stream?.assistantId === m.id;
              const job = jobs[m.id];
              const item = (
                <div
                  key={m.id}
                  id={`msg-${m.id}`}
                  className={`msg-slot${found === m.id ? ' found' : ''}`}
                  tabIndex={-1}
                >
                  <ErrorBoundary
                    name="MessageItem"
                    resetKey={m}
                    fallback={(retry) => <MessageError text={m.content} onRetry={retry} />}
                  >
                    <MessageItem
                      message={m}
                      liveText={live ? stream.text : undefined}
                      streaming={live}
                      showDetails={showDetails}
                      stream={job ?? stream}
                      author={hasTeam ? authorOf(m.execution?.model) : undefined}
                      historyBusy={busy}
                      onRegenerate={
                        activeId && m.id === lastAnswer
                          ? () => void regenerateChat(qc, activeId, m.id, modelOverride)
                          : undefined
                      }
                      onEdit={
                        activeId && m.role === 'user'
                          ? (text) => void editChat(qc, activeId, m.id, text, modelOverride)
                          : undefined
                      }
                      editKeepsEffects={m.role === 'user' && sideEffectsAfter(rendered, m.id)}
                      onFork={
                        activeId && index < branchEnd
                          ? () => setBranchFrom({ conversationId: activeId, messageId: m.id })
                          : undefined
                      }
                    />
                  </ErrorBoundary>
                </div>
              );
              const of = m.role === 'user' ? 'question' : 'answer';
              const turn = (of === 'question' ? switchers.questions : switchers.answers).get(m.id);
              if (!activeId || !turn) return [item];
              // Its key is the question's: the answers change beside it, and the keyboard stays on the button.
              return [
                item,
                <VersionSwitcher
                  key={`${of}-${turn.messageId}`}
                  turn={turn}
                  of={of}
                  busy={busy}
                  onShow={(version) => void showVersion(qc, activeId, turn.messageId, version)}
                />,
              ];
            })}
            {stream?.pendingUserText && (
              <div className="msg user pending">
                <div className="bubble">{stream.pendingUserText}</div>
              </div>
            )}
            {stream && stream.pendingUserText !== null && (
              <div className="msg assistant">
                <Activity label="Pensando" since={stream.startedAt} />
              </div>
            )}
            {stream?.assistantId && !assistantInList && (
              <ErrorBoundary
                name="MessageItem"
                resetKey={stream.assistantId}
                fallback={(retry) => <MessageError text={stream.text} onRetry={retry} />}
              >
                <MessageItem
                  message={{
                    id: stream.assistantId,
                    conversationId: activeId ?? '',
                    role: 'assistant',
                    content: '',
                    status: 'streaming',
                    createdAt: new Date().toISOString(),
                    execution: null,
                    meta: stream.media ? { type: stream.media, status: 'generating' } : null,
                  }}
                  liveText={stream.text}
                  streaming
                  showDetails={false}
                  stream={stream}
                  author={hasTeam ? authorOf(stream.model) : undefined}
                />
              </ErrorBoundary>
            )}
            {/* Only with the messages read: until then every answer would look discarded. */}
            {activeId && history.data && (
              <DiscardedChanges
                conversationId={activeId}
                answers={[...rendered.map((m) => m.id), stream?.assistantId ?? '']}
                archived={versions?.archived}
                busy={busy}
              />
            )}
            {stream?.error && (
              <div className="msg error-banner" role="alert">
                <Icon name="alert" size={16} />
                <span>{stream.error}</span>
                <button type="button" className="ghost-btn small" onClick={() => openSettings('models')}>
                  Ver modelos
                </button>
                <button
                  type="button"
                  className="icon-btn tiny"
                  aria-label="Fechar"
                  onClick={() => activeId && clearError(activeId)}
                >
                  <Icon name="x" size={14} />
                </button>
              </div>
            )}
          </div>
        )}
      </FollowLatest>

      {dragging && <div className="drop-hint">Solte para anexar</div>}
      <div className="composer-wrap">
        {activeId && conversation && terminalOpen && hasProject && (
          <ProjectTerminal conversationId={activeId} onClose={() => setTerminalOpen(false)} />
        )}
        {activeId && conversation && (
          <ModelSwitchBar conversationId={activeId} messages={rendered} picked={modelOverride} busy={busy} />
        )}
        {problem && (
          <div className="error-banner" role="alert">
            <Icon name="alert" size={16} />
            <span>{problem.text}</span>
            <button type="button" className="icon-btn tiny" aria-label="Fechar" onClick={problem.clear}>
              <Icon name="x" size={14} />
            </button>
          </div>
        )}
        <Composer
          busy={busy}
          disabled={historyFailed}
          onSend={(t, files, keepWorking, agentMode) =>
            void send(t, files, keepWorking, agentMode, useDrafts.getState().drafts[activeId ?? NEW_CHAT])
          }
          onStop={stop}
          conversationKey={activeId}
          controls={<ModelControlsBar conversationId={activeId} model={modelOverride} />}
          mentions={team?.members.map((m) => m.alias)}
          internet={settings?.internet ?? 'off'}
          // The buttons keep showing what is in force until the computer confirms the change.
          onInternetChange={(internet) => saveSettings.mutate({ internet })}
          permissions={settings?.agentPermissions ?? 'ask'}
          onPermissionsChange={(agentPermissions) => saveSettings.mutate({ agentPermissions })}
        />
        <div className="composer-hint">
          <Icon name="lock" size={11} />{' '}
          {cloudChosen
            ? '☁ Modelo de nuvem: esta conversa vai para o provedor escolhido.'
            : settings?.internet && settings.internet !== 'off'
              ? 'Modelo local · internet ligada para pesquisas.'
              : 'Processado localmente.'}{' '}
          O BURO pode errar; confira informações importantes.
        </div>
      </div>
      {conversation && branchFrom?.conversationId === conversation.id && (
        <BranchDialog
          key={conversation.id}
          conversation={conversation}
          family={conversationFamily(conversation, conversations)}
          anchor={branchFrom.messageId ?? rendered[branchEnd - 1]?.id ?? null}
          model={modelOverride}
          localOnly={team?.localOnly ?? false}
          sourceBusy={busy}
          onClose={() => setBranchFrom(null)}
        />
      )}
    </main>
  );
}
