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
import { useDrafts } from './store/drafts';
import { useUi } from './store/ui';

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

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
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
  useUi.setState({ activeConversationId: null, settingsOpen: false, panelOpen: false, sidebarOpen: true });
  host = {
    get_settings: () => settings,
    list_conversations: () => [conversation('a', 'Conversa A'), conversation('b', 'Conversa B')],
    get_messages: () => [],
    get_team: () => ({ members: [], localOnly: false }),
    list_downloads: () => [],
    list_installed_models: () => [],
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
