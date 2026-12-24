import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
const events = vi.hoisted(() => new Map<string, (e: { payload: unknown }) => void>());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, on: (e: { payload: unknown }) => void) => {
    events.set(name, on);
    return () => {};
  }),
}));
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock('./components/Markdown', () => ({
  Markdown: ({ text }: { text: string }) => {
    if (text.includes('QUEBRA')) throw new TypeError(`não desenho: ${text}`);
    return <div>{text}</div>;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { App } from './App';
import { createQueryClient } from './lib/queryClient';
import { useDrafts } from './store/drafts';
import { useChat, useUi } from './store/ui';

const WELCOME = 'O que vamos fazer hoje?';
const settings = {
  onboardingCompleted: true,
  theme: 'system',
  internet: 'off',
  agentPermissions: 'ask',
  autoMode: true,
  chatModel: null,
  roleModels: {},
  cloud: {},
};
const conversation = (id: string, title: string) => ({
  id,
  title,
  createdAt: '2026-12-01T10:00:00Z',
  updatedAt: '2026-12-01T10:00:00Z',
});
const message = (id: string, role: string, content: string) => ({
  id,
  conversationId: 'a',
  role,
  content,
  status: 'complete',
  createdAt: '2026-12-01T10:00:00Z',
  execution: null,
  meta: null,
});

type Answer = () => unknown;
/** What the computer answers to each command. */
let host: Record<string, Answer>;
const fail =
  (text: string): Answer =>
  () => {
    throw { code: 'storage', message: text };
  };

const show = (client = new QueryClient({ defaultOptions: { queries: { retry: false } } })) =>
  render(
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>,
  );
const box = () => screen.findByLabelText('Mensagem');
const row = (title: string) => screen.findByText(title, { selector: '.conv-title' });
const deleteA = async () => {
  const item = (await row('Conversa A')).closest<HTMLElement>('.conv-row') ?? document.body;
  await userEvent.click(within(item).getByRole('button', { name: 'Excluir' }));
  await userEvent.click(screen.getByText('Excluir', { selector: '.danger' }));
};
const calls = (cmd: string) =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([c]) => c === cmd)
    .map(([, args]) => args);

beforeEach(() => {
  localStorage.clear();
  useUi.setState({
    activeConversationId: null,
    settingsOpen: false,
    panelOpen: false,
    sidebarOpen: true,
    chatNotice: null,
    unreadChatResults: {},
  });
  useChat.setState({ streams: {} });
  host = {
    get_settings: () => settings,
    list_conversations: () => [conversation('a', 'Conversa A'), conversation('b', 'Conversa B')],
    get_messages: () => [],
    get_team: () => ({ members: [], localOnly: false }),
    list_downloads: () => [],
    list_installed_models: () => [],
    list_api_delete_asks: () => [],
  };
  vi.mocked(invoke).mockClear();
  vi.mocked(invoke).mockImplementation(async (cmd: string) => host[cmd]?.() ?? null);
});

describe('errors are visible', () => {
  it('a history that does not load shows the error, never the welcome screen, and tries again', async () => {
    host.get_messages = fail('disco ocupado');
    useUi.setState({ activeConversationId: 'a' });
    show();
    expect(await screen.findByText(/Não consegui abrir as mensagens/)).toBeInTheDocument();
    expect(screen.getByText('disco ocupado')).toBeInTheDocument();
    expect(screen.queryByText(WELCOME)).toBeNull();
    expect(await box()).toBeDisabled();
    host.get_messages = () => [message('m1', 'assistant', 'resposta guardada')];
    await userEvent.click(screen.getByRole('button', { name: 'Tentar de novo' }));
    expect(await screen.findByText('resposta guardada')).toBeInTheDocument();
    expect(await box()).toBeEnabled();
  });

  it('a history still loading is not an empty one', async () => {
    let answer: (m: unknown[]) => void = () => {};
    host.get_messages = () => new Promise((resolve) => (answer = resolve));
    useUi.setState({ activeConversationId: 'a' });
    show();
    expect(await screen.findByText('Abrindo a conversa…')).toBeInTheDocument();
    expect(screen.queryByText(WELCOME)).toBeNull();
    await act(async () => answer([]));
    expect(await screen.findByText(WELCOME)).toBeInTheDocument();
  });

  it('a message that cannot be drawn leaves the others and the box working', async () => {
    const log = vi.spyOn(console, 'error').mockImplementation(() => {});
    host.get_messages = () => [message('m1', 'assistant', 'QUEBRA aqui'), message('m2', 'assistant', 'esta aparece')];
    useUi.setState({ activeConversationId: 'a' });
    show();
    expect(await screen.findByText('Não consegui mostrar esta mensagem.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Copiar texto' })).toBeInTheDocument();
    expect(screen.getByText('esta aparece')).toBeInTheDocument();
    await userEvent.type(await box(), 'segue');
    expect(await box()).toHaveValue('segue');
    // Our own line says where and what kind, not the text.
    const ours = log.mock.calls.filter(([first]) => String(first).startsWith('BURO:'));
    expect(ours[0]).toEqual(['BURO: falha ao mostrar', 'MessageItem', 'TypeError']);
    log.mockRestore();
  });

  it('a list that does not load does not say there are no conversations', async () => {
    host.list_conversations = fail('banco fechado');
    show();
    const nav = await screen.findByRole('navigation', { name: 'Histórico' });
    expect(await within(nav).findByText(/Não consegui carregar suas conversas/)).toBeInTheDocument();
    expect(within(nav).queryByText('Suas conversas aparecem aqui.')).toBeNull();
    host.list_conversations = () => [conversation('a', 'Conversa A')];
    await userEvent.click(within(nav).getByRole('button', { name: 'Tentar de novo' }));
    expect(await within(nav).findByText('Conversa A')).toBeInTheDocument();
  });

  it('a conversation that is not deleted says why', async () => {
    host.delete_conversation = fail('arquivo em uso');
    show();
    await row('Conversa A');
    await deleteA();
    expect(await screen.findByText(/Não consegui excluir a conversa: arquivo em uso/)).toBeInTheDocument();
    expect(await row('Conversa A')).toBeInTheDocument();
  });

  it('a failed start can be tried again', async () => {
    host.get_settings = fail('banco trancado');
    show();
    expect(await screen.findByText(/Não foi possível iniciar: banco trancado/)).toBeInTheDocument();
    host.get_settings = () => settings;
    await userEvent.click(screen.getByRole('button', { name: 'Tentar de novo' }));
    expect(await screen.findByText(WELCOME)).toBeInTheDocument();
  });

  it('a conversation that is not created gives the message back', async () => {
    host.create_conversation = fail('disco cheio');
    show();
    await userEvent.type(await box(), 'meu pedido{Enter}');
    expect(await screen.findByText(/Não consegui criar a conversa: disco cheio/)).toBeInTheDocument();
    expect(await box()).toHaveValue('meu pedido');
  });
});

describe('the internet button of the message box', () => {
  it('sends only the internet, and a refusal keeps what is in force', async () => {
    host.patch_settings = fail('não salvou');
    show();
    const button = await screen.findByRole('button', { name: /^Internet/ });
    const before = button.getAttribute('aria-label');
    await userEvent.click(button);
    const other = screen.getAllByRole('menuitemradio').find((o) => o.getAttribute('aria-checked') === 'false');
    expect(other).toBeDefined();
    if (other) await userEvent.click(other);
    expect(await screen.findByText(/Não consegui mudar esta configuração: não salvou/)).toBeInTheDocument();
    const sent = calls('patch_settings') as { patch: object }[];
    expect(sent.map((s) => Object.keys(s.patch))).toEqual([['internet']]);
    expect(calls('update_settings')).toEqual([]);
    expect(screen.getByRole('button', { name: /^Internet/ })).toHaveAttribute('aria-label', before);
  });
});

describe('a turn made elsewhere (the phone, a task)', () => {
  it('opens the whole conversation from the notice, not only that turn', async () => {
    const old = [message('u0', 'user', 'pergunta antiga'), message('a0', 'assistant', 'resposta antiga')];
    const turn = [message('u1', 'user', 'pergunta nova'), message('a1', 'assistant', 'resposta nova')];
    host.get_messages = () => old;
    // The window's own client: what it has in memory counts as fresh for a while.
    show(createQueryClient());
    await row('Conversa A');
    const arrives = (event: string, data: object) =>
      events.get('buro://chat-event')?.({ payload: { conversationId: 'a', event: { event, data } } });
    act(() => {
      arrives('started', {
        userMessage: turn[0],
        assistantMessageId: 'a1',
        model: 'llamacpp:qwen/q4',
        runtime: 'llamaCpp',
        plan: { primary: 'CHAT' },
      });
      host.get_messages = () => [...old, ...turn];
      arrives('finished', { message: turn[1] });
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Abrir conversa' }));
    expect(await screen.findByText('resposta antiga')).toBeInTheDocument();
    expect(screen.getByText('pergunta antiga')).toBeInTheDocument();
    expect(screen.getByText('resposta nova')).toBeInTheDocument();
  });
});

describe('files changed by an answer that was discarded', () => {
  const undoable = (messageId: string, file: string) => ({ messageId, files: [file], undone: false, kept: [] });
  const line = /Mudanças de uma resposta descartada/;

  it('can be put back from the end of the conversation, whatever the new answer did', async () => {
    host.get_messages = () => [
      message('u1', 'user', 'arrume a nota'),
      { ...message('a2', 'assistant', ''), status: 'error' },
    ];
    let changes = [undoable('a1', 'C:\\Users\\x\\nota.txt')];
    host.list_project_changes = () => changes;
    host.undo_project_changes = () => {
      changes = changes.map((c) => ({ ...c, undone: true }));
      return ['C:\\Users\\x\\nota.txt'];
    };
    useUi.setState({ activeConversationId: 'a' });
    show();
    expect(await screen.findByText(line)).toHaveTextContent('nota.txt');
    await userEvent.click(screen.getByRole('button', { name: 'Desfazer' }));
    expect(calls('undo_project_changes')).toEqual([{ conversationId: 'a', messageId: 'a1' }]);
    expect(await screen.findByText('Mudanças desfeitas: C:\\Users\\x\\nota.txt')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Desfazer' })).toBeNull();
  });

  it('are not offered before the messages are read, and wait while it answers', async () => {
    let read: (m: unknown[]) => void = () => {};
    host.get_messages = () => new Promise((resolve) => (read = resolve));
    host.list_project_changes = () => [undoable('a1', 'nota.txt'), undoable('a2', 'outra.txt')];
    useUi.setState({ activeConversationId: 'a' });
    useChat.getState().begin('a', 'de novo');
    show();
    expect(await screen.findByText('de novo')).toBeInTheDocument();
    expect(calls('list_project_changes')).toEqual([]);
    expect(screen.queryByText(line)).toBeNull();
    await act(async () => read([message('u1', 'user', 'arrume a nota'), message('a2', 'assistant', 'feito')]));
    // Only the one no message on screen accounts for.
    expect(await screen.findByText(line)).toHaveTextContent('nota.txt');
    expect(screen.getAllByRole('button', { name: 'Desfazer' })).toHaveLength(1);
    expect(screen.getByRole('button', { name: 'Desfazer' })).toBeDisabled();
    act(() => useChat.getState().end('a'));
    expect(screen.getByRole('button', { name: 'Desfazer' })).toBeEnabled();
  });
});

describe('Canvas texts of conversations deleted before this version', () => {
  beforeEach(() => {
    localStorage.setItem('buro.canvas.a', JSON.stringify({ title: 'A', text: 'fica' }));
    localStorage.setItem('buro.canvas.apagada', JSON.stringify({ title: 'B', text: 'sai' }));
  });

  it('leave the disk when the window opens', async () => {
    host.get_app_info = () => ({ customDataDir: false });
    show();
    await waitFor(() => expect(localStorage.getItem('buro.canvas.apagada')).toBeNull());
    expect(localStorage.getItem('buro.canvas.a')).toContain('fica');
  });

  it('stay when the window runs on another data folder, which lists other conversations', async () => {
    host.get_app_info = () => ({ customDataDir: true });
    host.list_conversations = () => [conversation('b', 'Conversa B')];
    show();
    await row('Conversa B');
    await waitFor(() => expect(calls('get_app_info')).not.toEqual([]));
    expect(localStorage.getItem('buro.canvas.apagada')).toContain('sai');
    expect(localStorage.getItem('buro.canvas.a')).toContain('fica');
  });
});

describe('drafts in the window', () => {
  it('stay in their conversation, are marked in the list, and leave with it', async () => {
    show();
    await userEvent.click(await row('Conversa A'));
    await userEvent.type(await box(), 'pela metade');
    expect(screen.queryByText('Rascunho')).toBeNull();
    await userEvent.click(await row('Conversa B'));
    expect(await box()).toHaveValue('');
    expect(screen.getByText('Rascunho')).toBeInTheDocument();
    await userEvent.click(await row('Conversa A'));
    expect(await box()).toHaveValue('pela metade');
    await deleteA();
    await waitFor(() => expect(useDrafts.getState().drafts.a).toBeUndefined());
  });

  it('leave the disk when the phone deletes the conversation, which also closes here', async () => {
    host.list_conversations = () => [conversation('c', 'Conversa C'), conversation('b', 'Conversa B')];
    show();
    await userEvent.click(await row('Conversa C'));
    await waitFor(() => expect(useDrafts.getState().onDisk.c).toBe(true));
    await userEvent.type(await box(), 'não mandei');
    window.dispatchEvent(new Event('pagehide'));
    expect(localStorage.getItem('buro.drafts') ?? '').toContain('não mandei');
    host.list_conversations = () => [conversation('b', 'Conversa B')];
    act(() => events.get('buro://conversation-deleted')?.({ payload: 'c' }));
    expect(localStorage.getItem('buro.drafts') ?? '').not.toContain('não mandei');
    expect(useUi.getState().activeConversationId).toBeNull();
    await waitFor(() => expect(screen.queryByText('Conversa C')).toBeNull());
  });

  it('of a "só local" conversation is kept only while the window is open', async () => {
    host.get_team = () => ({ members: [], localOnly: true });
    useUi.setState({ activeConversationId: 'b' });
    show();
    await waitFor(() => expect(useDrafts.getState().onDisk.b).toBe(false));
    await userEvent.type(await box(), 'segredo');
    window.dispatchEvent(new Event('pagehide'));
    expect(localStorage.getItem('buro.drafts') ?? '').not.toContain('segredo');
  });

  it('written before "Nova conversa" goes along', async () => {
    host.create_conversation = () => conversation('n', 'Nova conversa');
    show();
    await userEvent.type(await box(), 'ideia');
    await userEvent.click(screen.getByRole('button', { name: 'Nova conversa' }));
    await waitFor(() => expect(useUi.getState().activeConversationId).toBe('n'));
    expect(await box()).toHaveValue('ideia');
  });
});

describe('versions of an answer', () => {
  it('are changed under it, and the keyboard stays on the button', async () => {
    let active = 2;
    host.get_messages = () => [
      message('u1', 'user', 'pergunta'),
      message(`a${active}`, 'assistant', `texto ${active}`),
    ];
    host.get_versions = () => ({
      turns: [{ messageId: 'u1', active, total: 2, edited: false }],
      archived: [`a${3 - active}`],
    });
    host.list_project_changes = () => [{ messageId: 'a1', files: ['nota.txt'], undone: false, kept: [] }];
    host.show_version = () => {
      active = 1;
    };
    useUi.setState({ activeConversationId: 'a' });
    show();
    expect(await screen.findByText('texto 2')).toBeInTheDocument();
    expect(await screen.findByText('Mudanças de outra versão da resposta: nota.txt')).toBeInTheDocument();
    const before = await screen.findByRole('button', { name: 'Versão anterior' });
    await userEvent.click(before);
    expect(calls('show_version')).toEqual([{ conversationId: 'a', messageId: 'u1', version: 1 }]);
    expect(await screen.findByText('texto 1')).toBeInTheDocument();
    expect(screen.queryByText('texto 2')).toBeNull();
    await waitFor(() => expect(before).toHaveAttribute('aria-disabled', 'true'));
    expect(before).toHaveFocus();
    // Its files are its own again.
    expect(screen.queryByText(/Mudanças de outra versão/)).toBeNull();
  });
});

describe('finding a message', () => {
  const scrolled = vi.fn();
  const hits = [
    {
      conversation: conversation('b', 'Conversa B'),
      messages: [
        {
          messageId: 'm2',
          role: 'user',
          snippet: [
            { text: 'Marque a ', hit: false },
            { text: 'AÇÃO', hit: true },
          ],
        },
      ],
    },
  ];

  beforeEach(() => {
    scrolled.mockClear();
    Element.prototype.scrollIntoView = function () {
      scrolled(this.id);
    };
    useUi.setState({ focusMessage: null, paletteOpen: false });
    host.search_conversations = () => hits;
    host.get_messages = () => [message('m1', 'user', 'primeira'), message('m2', 'user', 'Marque a AÇÃO hoje')];
  });

  it('in the sidebar shows where it is and opens the conversation there', async () => {
    show();
    await row('Conversa A');
    await userEvent.type(screen.getByLabelText('Buscar conversas'), 'acao');
    expect(await screen.findByText('AÇÃO', { selector: 'mark' })).toBeInTheDocument();
    expect(calls('search_conversations').at(-1)).toEqual({ query: 'acao' });
    expect(screen.getByText('1 conversa encontrada')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /Marque a\s*AÇÃO/ }));
    expect(await screen.findByText('Marque a AÇÃO hoje')).toBeInTheDocument();
    expect(useUi.getState().activeConversationId).toBe('b');
    await waitFor(() => expect(scrolled).toHaveBeenCalledWith('msg-m2'));
    expect(document.getElementById('msg-m2')).toHaveFocus();
    expect(useUi.getState().focusMessage).toBeNull();
  });

  it('or a command with Ctrl+K needs only the keyboard', async () => {
    show();
    await row('Conversa A');
    await userEvent.keyboard('{Control>}k{/Control}');
    const input = await screen.findByRole('combobox', { name: /Buscar conversas, comandos/ });
    await userEvent.type(input, 'ocultar lista');
    const palette = within(screen.getByRole('dialog', { name: 'Comandos e conversas' }));
    expect(await palette.findByRole('option', { selected: true })).toHaveTextContent('Ocultar a lista de conversas');
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Comandos e conversas' })).toBeNull());
    expect(useUi.getState().sidebarOpen).toBe(false);

    host.list_conversations = () => [];
    await userEvent.keyboard('{Control>}k{/Control}');
    await userEvent.type(await screen.findByRole('combobox', { name: /Buscar conversas, comandos/ }), 'acao');
    const found = await screen.findByRole('option', { name: /Conversa B/ });
    expect(found).toHaveTextContent('Marque a AÇÃO');
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(scrolled).toHaveBeenCalledWith('msg-m2'));

    await userEvent.keyboard('{Control>}k{/Control}');
    await screen.findByRole('dialog', { name: 'Comandos e conversas' });
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: 'Comandos e conversas' })).toBeNull();
  });

  it('a command that fails says why and stays', async () => {
    host.create_conversation = fail('disco cheio');
    show();
    await row('Conversa A');
    await userEvent.click(screen.getByRole('button', { name: /Abrir comandos/ }));
    await userEvent.click(await screen.findByRole('option', { name: 'Nova conversa' }));
    expect(await screen.findByText('disco cheio')).toBeInTheDocument();
    expect(screen.getByRole('dialog', { name: 'Comandos e conversas' })).toBeInTheDocument();
  });
});
