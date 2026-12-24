import { describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { Composer, stage } from './Composer';
import { draftTarget, useDrafts } from '../store/drafts';

const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

describe('Composer', () => {
  it('sends on Enter and clears the input', async () => {
    const onSend = vi.fn();
    wrap(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, 'Olá{Enter}');
    expect(onSend).toHaveBeenCalledWith('Olá', [], false, 'auto');
    expect(box).toHaveValue('');
  });

  it('keeps newlines with Shift+Enter and ignores blank input', async () => {
    const onSend = vi.fn();
    wrap(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, '   {Enter}');
    expect(onSend).not.toHaveBeenCalled();
    await userEvent.clear(box);
    await userEvent.type(box, 'a{Shift>}{Enter}{/Shift}b');
    expect(box).toHaveValue('a\nb');
  });

  it('shows stop while busy', async () => {
    const onStop = vi.fn();
    wrap(<Composer busy onSend={() => {}} onStop={onStop} />);
    await userEvent.click(screen.getByLabelText('Parar geração'));
    expect(onStop).toHaveBeenCalled();
  });

  it('queues a message sent while the answer is coming and sends it after', async () => {
    const onSend = vi.fn();
    const { rerender } = wrap(<Composer busy onSend={onSend} onStop={() => {}} />);
    await userEvent.type(screen.getByLabelText('Mensagem'), 'depois{Enter}');
    expect(onSend).not.toHaveBeenCalled();
    expect(screen.getByRole('status')).toHaveTextContent('depois');
    expect(screen.getByLabelText('Mensagem')).toHaveValue('');
    rerender(
      <QueryClientProvider client={new QueryClient()}>
        <Composer busy={false} onSend={onSend} onStop={() => {}} />
      </QueryClientProvider>,
    );
    expect(onSend).toHaveBeenCalledWith('depois', [], false, 'auto');
  });

  it('a second message while one waits joins the queue', async () => {
    const onSend = vi.fn();
    const { rerender } = wrap(<Composer busy onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, 'primeira{Enter}');
    await userEvent.type(box, 'segunda{Enter}');
    expect(box).toHaveValue('');
    rerender(
      <QueryClientProvider client={new QueryClient()}>
        <Composer busy={false} onSend={onSend} onStop={() => {}} />
      </QueryClientProvider>,
    );
    expect(onSend).toHaveBeenCalledWith('primeira\n\nsegunda', [], false, 'auto');
  });

  const file = { id: 'f1', name: 'nota.txt', kind: 'text' as const, size: 10 };

  it('a queued message never goes to another conversation: it waits as the draft of its own', async () => {
    const onSend = vi.fn();
    const client = new QueryClient();
    const show = (key: string, busy: boolean) => (
      <QueryClientProvider client={client}>
        <Composer busy={busy} onSend={onSend} onStop={() => {}} conversationKey={key} />
      </QueryClientProvider>
    );
    useDrafts.getState().addFiles('a', [file]);
    const { rerender } = render(show('a', true));
    await userEvent.type(screen.getByLabelText('Mensagem'), 'para A{Enter}');
    expect(screen.queryByText('nota.txt')).toBeNull();
    // Conversation B, which is not answering, comes on screen.
    rerender(show('b', false));
    expect(onSend).not.toHaveBeenCalled();
    expect(screen.getByLabelText('Mensagem')).toHaveValue('');
    expect(screen.queryByText('nota.txt')).toBeNull();
    // Back in A it is in the box, with its file.
    rerender(show('a', false));
    expect(screen.getByLabelText('Mensagem')).toHaveValue('para A');
    expect(screen.getByText('nota.txt')).toBeInTheDocument();
    expect(onSend).not.toHaveBeenCalled();
  });

  it('what is written, attached and chosen stays in its conversation', async () => {
    const client = new QueryClient();
    const onSend = vi.fn();
    const show = (key: string) => (
      <QueryClientProvider client={client}>
        <Composer busy={false} onSend={onSend} onStop={() => {}} conversationKey={key} />
      </QueryClientProvider>
    );
    useDrafts.getState().addFiles('a', [file]);
    const { rerender } = render(show('a'));
    await userEvent.type(screen.getByLabelText('Mensagem'), 'pela metade');
    await userEvent.click(screen.getByLabelText(/Execução até concluir/));
    rerender(show('b'));
    expect(screen.getByLabelText('Mensagem')).toHaveValue('');
    expect(screen.getByLabelText('Execução até concluir: desligada')).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Mensagem'), 'outra{Enter}');
    expect(onSend).toHaveBeenLastCalledWith('outra', [], false, 'auto');
    rerender(show('a'));
    expect(screen.getByLabelText('Mensagem')).toHaveValue('pela metade');
    expect(screen.getByLabelText('Execução até concluir: ligada')).toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Mensagem'), '{Enter}');
    expect(onSend).toHaveBeenLastCalledWith('pela metade', ['f1'], true, 'auto');
  });

  it('files chosen in one conversation go there even when another one is on screen by then', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    let chosen: (files: unknown) => void = () => {};
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === 'pick_attachments' ? new Promise((resolve) => (chosen = resolve)) : Promise.resolve(null),
    );
    const client = new QueryClient();
    const show = (key: string) => (
      <QueryClientProvider client={client}>
        <Composer busy={false} onSend={() => {}} onStop={() => {}} conversationKey={key} />
      </QueryClientProvider>
    );
    const { rerender } = render(show('a'));
    await userEvent.click(screen.getByLabelText('Anexar arquivos'));
    rerender(show('b'));
    await act(async () => chosen([file]));
    expect(screen.queryByText('nota.txt')).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('Os arquivos ficaram na conversa em que você os escolheu.');
    rerender(show('a'));
    expect(screen.getByText('nota.txt')).toBeInTheDocument();
    vi.mocked(invoke).mockReset();
  });

  it('a file for a conversation deleted meanwhile is dropped', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockResolvedValue(null);
    const target = draftTarget('apagada');
    useDrafts.getState().discard('apagada');
    expect(stage(target(), [file])).toBe(false);
    expect(invoke).toHaveBeenCalledWith('remove_attachment', { id: 'f1' });
    vi.mocked(invoke).mockReset();
  });

  it('the files of a message waiting in a deleted conversation are dropped', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockResolvedValue(null);
    const client = new QueryClient();
    const show = (key: string | null) => (
      <QueryClientProvider client={client}>
        <Composer busy onSend={() => {}} onStop={() => {}} conversationKey={key} />
      </QueryClientProvider>
    );
    useDrafts.getState().addFiles('vai', [file]);
    const { rerender } = render(show('vai'));
    await userEvent.type(screen.getByLabelText('Mensagem'), 'na fila{Enter}');
    useDrafts.getState().discard('vai');
    rerender(show(null));
    expect(invoke).toHaveBeenCalledWith('remove_attachment', { id: 'f1' });
    vi.mocked(invoke).mockReset();
  });

  it('a queued message can be taken back', async () => {
    const onSend = vi.fn();
    wrap(<Composer busy onSend={onSend} onStop={() => {}} />);
    await userEvent.type(screen.getByLabelText('Mensagem'), 'volta{Enter}');
    await userEvent.click(screen.getByLabelText('Tirar da fila'));
    expect(screen.getByLabelText('Mensagem')).toHaveValue('volta');
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('turns a huge paste into a text file attachment', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === 'attach_pasted_text' ? { id: 'a1', name: 'texto-colado.txt', kind: 'text', size: 30000 } : null,
    );
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    fireEvent.paste(box, { clipboardData: { getData: () => 'x'.repeat(30_000) } });
    expect(invoke).toHaveBeenCalledWith('attach_pasted_text', { text: 'x'.repeat(30_000) });
    expect(await screen.findByText('texto-colado.txt')).toBeInTheDocument();
    expect(box).toHaveValue('');
    vi.mocked(invoke).mockReset();
  });

  it('offers file attachments', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByLabelText('Anexar arquivos')).toBeEnabled();
  });

  it('says out loud why a file was not attached', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    vi.mocked(invoke).mockRejectedValueOnce({ code: 'storage', message: 'disco cheio' });
    await userEvent.click(screen.getByLabelText('Anexar arquivos'));
    expect(await screen.findByRole('alert')).toHaveTextContent('disco cheio');
    vi.mocked(invoke).mockReset();
  });

  it('offers voice input', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByRole('button', { name: /Falar/ })).toBeEnabled();
  });
});
