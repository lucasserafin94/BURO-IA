import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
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

const wrap = (ui: ReactElement) => render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);

describe('Composer', () => {
  it('sends on Enter and clears the input', async () => {
    const onSend = vi.fn();
    wrap(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, 'Olá{Enter}');
    expect(onSend).toHaveBeenCalledWith('Olá', []);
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

  it('offers file attachments', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByLabelText('Anexar arquivos')).toBeEnabled();
  });

  it('offers voice input', () => {
    wrap(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByRole('button', { name: /Falar/ })).toBeEnabled();
  });
});
