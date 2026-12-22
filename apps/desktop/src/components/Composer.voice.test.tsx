import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('../lib/recorder', () => ({
  Recorder: class {
    start() {
      return Promise.resolve();
    }
    stop() {
      return Promise.resolve(new Uint8Array(32_000));
    }
    level() {
      return 0;
    }
    cancel() {}
  },
  toBase64: () => 'UklGRg==',
  uiLanguage: () => 'pt',
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { Composer } from './Composer';

const mocked = vi.mocked(invoke);

const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

function speechReady() {
  mocked.mockImplementation(async (cmd: string) => {
    if (cmd === 'get_speech_status') {
      return {
        supported: true,
        ready: true,
        installedRef: 'whisper:whisper-small/q8_0',
        recommendedRef: null,
        recommendedName: null,
        recommendedSize: null,
      };
    }
    if (cmd === 'transcribe_audio') return 'Abra o Claude Code';
    return null;
  });
}

async function startRecording() {
  await userEvent.click(screen.getByRole('button', { name: /Falar/ }));
  expect(await screen.findByLabelText('Gravando áudio')).toBeInTheDocument();
}

describe('Composer voice', () => {
  it('Send while recording puts the text in the box to review; the next press sends', async () => {
    speechReady();
    const onSend = vi.fn();
    wrap(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    await startRecording();
    await userEvent.click(screen.getByRole('button', { name: 'Parar e revisar' }));
    const box = await screen.findByLabelText('Mensagem');
    await waitFor(() => expect(box).toHaveValue('Abra o Claude Code'));
    expect(onSend).not.toHaveBeenCalled();
    await waitFor(() => expect(box).toHaveFocus());
    await userEvent.type(box, ' agora');
    await userEvent.click(screen.getByRole('button', { name: 'Enviar' }));
    expect(onSend).toHaveBeenCalledWith('Abra o Claude Code agora', [], false, 'auto');
    expect(mocked).toHaveBeenCalledWith('transcribe_audio', { wavBase64: 'UklGRg==', language: 'pt' });
    mocked.mockReset();
  });

  it('Enter while recording also stops and fills the box without sending', async () => {
    speechReady();
    const onSend = vi.fn();
    wrap(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    await startRecording();
    await userEvent.keyboard('{Enter}');
    const box = await screen.findByLabelText('Mensagem');
    await waitFor(() => expect(box).toHaveValue('Abra o Claude Code'));
    expect(onSend).not.toHaveBeenCalled();
    await userEvent.type(box, '{Enter}');
    expect(onSend).toHaveBeenCalledWith('Abra o Claude Code', [], false, 'auto');
    mocked.mockReset();
  });

  it('leaving the conversation ends the recording, and the text goes to the one where it started', async () => {
    speechReady();
    const client = new QueryClient();
    const show = (key: string) => (
      <QueryClientProvider client={client}>
        <Composer busy={false} onSend={() => {}} onStop={() => {}} conversationKey={key} />
      </QueryClientProvider>
    );
    const { rerender } = render(show('a'));
    await startRecording();
    rerender(show('b'));
    // The box of B is free to write in, with no recording behind it.
    expect(screen.queryByLabelText('Gravando áudio')).toBeNull();
    expect(await screen.findByText(/O texto ditado ficou na conversa/)).toBeInTheDocument();
    expect(screen.getByLabelText('Mensagem')).toHaveValue('');
    rerender(show('a'));
    expect(screen.getByLabelText('Mensagem')).toHaveValue('Abra o Claude Code');
  });
});
