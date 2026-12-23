import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { Conversation, ExportFormat, SearchHit, SnippetPart } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { useCanvas } from '../lib/canvas';
import { qk } from '../lib/chat';
import { isPaletteKey, matches, settingsSections } from '../lib/commands';
import { useChat, useUi } from '../store/ui';
import { Snippet } from './Snippet';

/** Conversations listed: the latest used, or the ones found. */
const MAX_CONVERSATIONS = 8;

interface Option {
  id: string;
  label: string;
  snippet?: SnippetPart[];
  /** What it does. A failure is told in the palette, which stays open. */
  run: () => unknown;
}

/** Ctrl+K (⌘K on a Mac): conversations, commands and settings, all by the keyboard. */
export function CommandPalette() {
  const open = useUi((s) => s.paletteOpen);
  const setOpen = useUi((s) => s.setPaletteOpen);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isPaletteKey(e)) return;
      e.preventDefault();
      setOpen(!useUi.getState().paletteOpen);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [setOpen]);
  return open ? <Palette onClose={() => setOpen(false)} /> : null;
}

/** The commands that can be used now. */
function useCommands(): Option[] {
  const qc = useQueryClient();
  const activeId = useUi((s) => s.activeConversationId);
  const sidebarOpen = useUi((s) => s.sidebarOpen);
  const browserOpen = useUi((s) => s.browserOpen);
  const infoShown = useUi((s) => s.panelOpen && !s.browserOpen && !s.activityOpen);
  const answering = useChat((s) => {
    const stream = activeId ? s.streams[activeId] : undefined;
    return !!stream && (stream.pendingUserText !== null || stream.assistantId !== null);
  });
  const { data: messages } = useQuery({
    queryKey: qk.messages(activeId ?? ''),
    queryFn: () => api.getMessages(activeId ?? ''),
    enabled: !!activeId,
  });
  const ui = useUi.getState();
  const commands: Option[] = [
    {
      id: 'new',
      label: 'Nova conversa',
      run: async () => {
        const c = await api.createConversation();
        ui.startConversation(c.id);
        void qc.invalidateQueries({ queryKey: ['conversations'] });
      },
    },
  ];
  if (activeId && answering) {
    commands.push({ id: 'stop', label: 'Parar a resposta', run: () => api.stopGeneration(activeId) });
  }
  commands.push(
    {
      id: 'sidebar',
      label: sidebarOpen ? 'Ocultar a lista de conversas' : 'Mostrar a lista de conversas',
      run: ui.toggleSidebar,
    },
    {
      id: 'panel',
      label: infoShown ? 'Ocultar o painel' : 'Mostrar o painel',
      run: ui.toggleInfoPanel,
    },
    {
      id: 'browser',
      label: browserOpen ? 'Fechar o navegador' : 'Abrir o navegador',
      run: () => ui.setBrowserOpen(!browserOpen),
    },
  );
  if (activeId) {
    commands.push({
      id: 'activity',
      label: 'Mostrar a atividade do agente',
      run: () => {
        ui.setBrowserOpen(false);
        useCanvas.getState().close();
        ui.showActivity(activeId);
      },
    });
  }
  if (activeId && messages?.length) {
    const formats: [ExportFormat, string][] = [
      ['markdown', 'Markdown'],
      ['html', 'página web'],
      ['json', 'dados JSON'],
    ];
    for (const [format, name] of formats) {
      commands.push({
        id: `export-${format}`,
        label: `Exportar a conversa: ${name}`,
        run: async () => {
          await api.exportConversation(activeId, format);
          void qc.invalidateQueries({ queryKey: qk.outputs(activeId) });
        },
      });
    }
  }
  return commands;
}

function Palette({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState('');
  const [chosen, setChosen] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const asked = query.trim();
  const commands = useCommands();
  // Nothing of an earlier search stays while this one runs: Enter would open the wrong thing.
  const list = useQuery({
    queryKey: asked ? qk.search(asked) : qk.conversations(),
    queryFn: (): Promise<(Conversation | SearchHit)[]> =>
      asked ? api.searchConversations(asked) : api.listConversations(),
  });

  // `showModal` keeps the keyboard inside, and gives it back on closing to where it was.
  useLayoutEffect(() => {
    const el = dialog.current;
    el?.showModal();
    return () => el?.close?.();
  }, []);

  const ui = useUi.getState();
  const found = (list.data ?? []).slice(0, MAX_CONVERSATIONS).map((c): Option => {
    const { conversation, messages }: SearchHit = 'conversation' in c ? c : { conversation: c, messages: [] };
    // Found by its title: it opens where it was. Found by a message: it opens there.
    const hit = matches(conversation.title, asked) ? undefined : messages[0];
    return {
      id: `conversation-${conversation.id}`,
      label: conversation.title,
      snippet: hit?.snippet,
      run: () => {
        // Closed first: the keyboard then goes to the message, not back to where it was.
        onClose();
        if (hit) ui.openMessage(conversation.id, hit.messageId);
        else ui.setActiveConversation(conversation.id);
      },
    };
  });
  const groups = [
    { label: 'Comandos', options: commands.filter((c) => matches(c.label, asked)) },
    {
      label: 'Configurações',
      options: settingsSections
        .filter(([, label]) => matches(`Configurações ${label}`, asked))
        .map(([id, label]): Option => ({ id: `settings-${id}`, label, run: () => ui.openSettings(id) })),
    },
    { label: asked ? 'Conversas' : 'Conversas recentes', options: found },
  ].filter((g) => g.options.length > 0);
  const options = groups.flatMap((g) => g.options);
  const current = options[Math.min(chosen, options.length - 1)];

  useEffect(() => {
    if (current) document.getElementById(`palette-${current.id}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [current?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const run = async (option: Option) => {
    setError(null);
    try {
      if (!option.id.startsWith('settings-')) ui.closeSettings();
      await option.run();
      onClose();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <dialog
      ref={dialog}
      className="palette"
      aria-label="Comandos e conversas"
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onMouseDown={(e) => {
        // The dialog itself is only hit outside its content: the backdrop.
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        const move = e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : 0;
        if (move && options.length > 0) {
          e.preventDefault();
          const at = Math.min(chosen, options.length - 1);
          setChosen((at + move + options.length) % options.length);
        } else if (e.key === 'Enter' && current) {
          e.preventDefault();
          void run(current);
        } else if (e.key === 'Escape') {
          // Only this closes, not the settings behind it.
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <input
        autoFocus
        role="combobox"
        aria-label="Buscar conversas, comandos e configurações"
        aria-expanded={options.length > 0}
        aria-controls="palette-list"
        aria-autocomplete="list"
        aria-activedescendant={current ? `palette-${current.id}` : undefined}
        placeholder="Buscar conversas, comandos e configurações"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setChosen(0);
        }}
      />
      {error && (
        <div className="error-text palette-note" role="alert">
          {error}
        </div>
      )}
      <div className="palette-list" id="palette-list" role="listbox" aria-label="Resultados">
        {groups.map((g) => (
          <div key={g.label} role="group" aria-label={g.label}>
            <div className="palette-group" aria-hidden="true">
              {g.label}
            </div>
            {g.options.map((o) => (
              <div
                key={o.id}
                id={`palette-${o.id}`}
                className="palette-option"
                role="option"
                aria-selected={o === current}
                onMouseMove={() => setChosen(options.indexOf(o))}
                onClick={() => void run(o)}
              >
                <div className="palette-label">{o.label}</div>
                {o.snippet && (
                  <div className="palette-snippet">
                    <Snippet parts={o.snippet} />
                  </div>
                )}
              </div>
            ))}
          </div>
        ))}
      </div>
      {options.length === 0 && !list.isError && (
        <div className="palette-note muted" role="status">
          {list.isFetching ? 'Buscando…' : 'Nada encontrado.'}
        </div>
      )}
      {list.isError && (
        <div className="error-text palette-note" role="alert">
          Não consegui buscar nas conversas: {errorMessage(list.error)}
        </div>
      )}
    </dialog>
  );
}
