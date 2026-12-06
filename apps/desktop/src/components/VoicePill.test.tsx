import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const typed = vi.fn(async (_t: string) => null);
const cancelled = vi.fn(async () => null);

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('../lib/recorder', () => ({
  Recorder: class {
    start = vi.fn(async () => {});
    stop = vi.fn(async () => new Uint8Array([1, 2, 3]));
    cancel = vi.fn();
  },
  toBase64: () => 'AQID',
  uiLanguage: () => 'pt',
}));
vi.mock('../lib/ipc', () => ({
  VOICE_EVENT: 'buro://voice-keyboard',
  errorMessage: (e: unknown) => String(e),
  api: {
    transcribeAudio: vi.fn(async () => 'olá mundo'),
    voiceKeyboardType: (t: string) => typed(t),
    voiceKeyboardCancel: () => cancelled(),
  },
}));

import { VoicePill } from './VoicePill';

describe('VoicePill', () => {
  it('transcribes and types the dictation on "Inserir"', async () => {
    render(<VoicePill />);
    expect(screen.getByRole('status').textContent).toContain('Ouvindo');
    await userEvent.click(screen.getByRole('button', { name: 'Inserir' }));
    await waitFor(() => expect(typed).toHaveBeenCalledWith('olá mundo'));
  });

  it('cancels without typing', async () => {
    typed.mockClear();
    render(<VoicePill />);
    const [cancel] = screen.getAllByRole('button', { name: 'Cancelar o ditado' });
    if (cancel) await userEvent.click(cancel);
    expect(cancelled).toHaveBeenCalled();
    expect(typed).not.toHaveBeenCalled();
  });
});
