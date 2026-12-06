import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { Composer } from './Composer';
import { useComposerFiles } from '../store/ui';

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

  it('a queued message never goes to another conversation: it returns to the box', async () => {
    const onSend = vi.fn();
    const file = { id: 'f1', name: 'nota.txt', kind: 'text' as const, size: 10 };
    useComposerFiles.getState().add([file]);
    const { rerender } = wrap(<Composer busy onSend={onSend} onStop={() => {}} conversationKey="a" />);
    await userEvent.type(screen.getByLabelText('Mensagem'), 'para A{Enter}');
    expect(useComposerFiles.getState().files).toEqual([]);
    // Conversation B, which is not answering, comes on screen.
    rerender(
      <QueryClientProvider client={new QueryClient()}>
        <Composer busy={false} onSend={onSend} onStop={() => {}} conversationKey="b" />
      </QueryClientProvider>,
    );
    expect(onSend).not.toHaveBeenCalled();
    expect(screen.getByLabelText('Mensagem')).toHaveValue('para A');
    expect(useComposerFiles.getState().files).toEqual([file]);
    useComposerFiles.getState().clear();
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
    useComposerFiles.getState().clear();
    vi.mocked(invoke).mockReset();
  });

  it('offers file attachments', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByLabelText('Anexar arquivos')).toBeEnabled();
  });

  it('offers voice input', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByRole('button', { name: /Falar/ })).toBeEnabled();
  });
});
