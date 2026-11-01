import { useEffect, useRef, useState } from 'react';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ExportFormat, Message } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk, sendChat } from '../lib/chat';
import { CLOUD_PICKER_KEY, isCloudRef, shortPrice } from '../lib/cloud';
import { useChat, useComposerFiles, useUi } from '../store/ui';
import { Composer } from './Composer';
import { Activity } from './Activity';
import { MessageItem } from './MessageItem';
import { Icon, Logo } from './Icon';

const SUGGESTIONS = [
  'Explique como funciona a IA local, em linguagem simples',
  'Escreva uma função em Python que remove duplicados de uma lista',
  'Me ajude a planejar uma semana de estudos',
];

/** Cloud models of the picker, as a separate "☁ Nuvem" group with prices.
 *  Empty (nothing rendered) while cloud models are off. */
export function CloudOptions() {
  const { data } = useQuery({ queryKey: CLOUD_PICKER_KEY, queryFn: () => api.listCloudModels(false) });
  if (!data?.available || data.models.length === 0) return null;
  return (
    <optgroup label="☁ Nuvem (sai do computador)">
      {data.models.map((m) => (
        <option key={m.reference} value={m.reference} title={m.priceLabel}>
          ☁ {m.displayName} · {shortPrice(m)}
        </option>
      ))}
    </optgroup>
  );
}

function ModelPicker({ value, onChange }: { value: string | null; onChange: (v: string | null) => void }) {
  const { data: models = [] } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const chat = models.filter((m) => m.capabilities.some((c) => c === 'CHAT' || c === 'CODING' || c === 'REASONING'));
  return (
    <label
      className={`model-picker${isCloudRef(value) ? ' cloud' : ''}`}
      title={isCloudRef(value) ? 'Modelo de nuvem: esta conversa sai do computador' : 'Modelo usado nesta conversa'}
    >
      <Icon name="bolt" size={14} />
      <select value={value ?? ''} onChange={(e) => onChange(e.target.value || null)} aria-label="Modelo">
        <option value="">Automático</option>
        <optgroup label="Neste computador">
          {chat.map((m) => (
            <option key={m.name} value={m.name}>
              {m.displayName}
            </option>
          ))}
        </optgroup>
        <CloudOptions />
      </select>
      <Icon name="chevronDown" size={14} />
    </label>
  );
}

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

export function ChatView() {
  const qc = useQueryClient();
  const activeId = useUi((s) => s.activeConversationId);
  const setActive = useUi((s) => s.setActiveConversation);
  const openSettings = useUi((s) => s.openSettings);
  const stream = useChat((s) => (activeId ? s.streams[activeId] : undefined));
  const clearError = useChat((s) => s.clearError);
  const modelOverride = useUi((s) => s.modelOverride);
  const setModelOverride = useUi((s) => s.setModelOverride);
  const panelOpen = useUi((s) => s.panelOpen);
  const browserOpen = useUi((s) => s.browserOpen);
  const setBrowserOpen = useUi((s) => s.setBrowserOpen);
  const togglePanel = useUi((s) => s.togglePanel);
  const scroller = useRef<HTMLDivElement>(null);

  const { data: settings } = useQuery({ queryKey: qk.settings, queryFn: api.getSettings });
  const { data: conversations = [] } = useQuery({
    queryKey: qk.conversations(''),
    queryFn: () => api.listConversations(),
  });
  const { data: messages = [] } = useQuery({
    queryKey: qk.messages(activeId ?? ''),
    queryFn: () => api.getMessages(activeId ?? ''),
    enabled: !!activeId,
  });
  const conversation = conversations.find((c) => c.id === activeId);

  const create = useMutation({ mutationFn: api.createConversation });

  const busy = !!stream && (stream.pendingUserText !== null || stream.assistantId !== null);

  const send = async (text: string, attachments: string[] = []) => {
    let id = activeId;
    if (!id) {
      const c = await create.mutateAsync();
      id = c.id;
      setActive(id);
      qc.setQueryData<Message[]>(qk.messages(id), []);
    }
    await sendChat(qc, id, text, modelOverride, attachments);
  };

  const stop = () => {
    if (activeId) void api.stopGeneration(activeId);
  };

  const rendered = messages;
  const addFiles = useComposerFiles((st) => st.add);
  const [dragging, setDragging] = useState(false);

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
        void api
          .attachDroppedFiles()
          .then((staged) => {
            if (staged.length) addFiles(staged);
          })
          .catch(() => {});
      })
      .then(keep)
      .catch(() => {});
    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, [addFiles]);

  useEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [rendered.length, stream?.text, stream?.pendingUserText]);

  const showDetails = settings?.showDetails ?? false;
  const empty = rendered.length === 0 && !stream?.pendingUserText;
  const assistantInList = stream?.assistantId ? rendered.some((m) => m.id === stream.assistantId) : false;

  return (
    <main className={`chat${dragging ? ' dragging' : ''}`}>
      <header className="chat-head">
        <div className="chat-title">{conversation?.title ?? 'Nova conversa'}</div>
        <div className="chat-head-actions">
          <ModelPicker value={modelOverride} onChange={setModelOverride} />
          {activeId && rendered.length > 0 && conversation && <ExportMenu conversationId={activeId} />}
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
            className={`icon-btn${panelOpen && !browserOpen ? ' active' : ''}`}
            onClick={() => (browserOpen ? setBrowserOpen(false) : togglePanel())}
            aria-label={panelOpen ? 'Ocultar painel' : 'Mostrar painel'}
            aria-pressed={panelOpen}
            title="Painel"
          >
            <Icon name="panel" />
          </button>
        </div>
      </header>

      <div className="chat-scroll" ref={scroller}>
        {empty ? (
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
            {rendered.map((m) => {
              const live = stream?.assistantId === m.id;
              return (
                <MessageItem
                  key={m.id}
                  message={m}
                  liveText={live ? stream.text : undefined}
                  streaming={live}
                  showDetails={showDetails}
                  stream={stream}
                />
              );
            })}
            {stream?.pendingUserText && (
              <div className="msg user pending">
                <div className="bubble">{stream.pendingUserText}</div>
              </div>
            )}
            {stream?.pendingUserText && (
              <div className="msg assistant">
                <Activity label="Pensando" since={stream.startedAt} />
              </div>
            )}
            {stream?.assistantId && !assistantInList && (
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
      </div>

      {dragging && <div className="drop-hint">Solte para anexar</div>}
      <div className="composer-wrap">
        <Composer
          busy={busy}
          onSend={(t, files) => void send(t, files)}
          onStop={stop}
          conversationKey={activeId}
          internet={settings?.internet ?? 'off'}
          onInternetChange={(internet) => {
            if (settings)
              void api.updateSettings({ ...settings, internet }).then((s) => qc.setQueryData(qk.settings, s));
          }}
          permissions={settings?.agentPermissions ?? 'ask'}
          onPermissionsChange={(agentPermissions) => {
            if (settings)
              void api.updateSettings({ ...settings, agentPermissions }).then((s) => qc.setQueryData(qk.settings, s));
          }}
        />
        <div className="composer-hint">
          <Icon name="lock" size={11} />{' '}
          {settings?.internet && settings.internet !== 'off'
            ? 'Modelo local · internet ligada para pesquisas.'
            : 'Processado localmente.'}{' '}
          O BURO pode errar; confira informações importantes.
        </div>
      </div>
    </main>
  );
}
