import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Composer } from './Composer';

describe('Composer', () => {
  it('sends on Enter and clears the input', async () => {
    const onSend = vi.fn();
    render(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, 'Olá{Enter}');
    expect(onSend).toHaveBeenCalledWith('Olá');
    expect(box).toHaveValue('');
  });

  it('keeps newlines with Shift+Enter and ignores blank input', async () => {
    const onSend = vi.fn();
    render(<Composer busy={false} onSend={onSend} onStop={() => {}} />);
    const box = screen.getByLabelText('Mensagem');
    await userEvent.type(box, '   {Enter}');
    expect(onSend).not.toHaveBeenCalled();
    await userEvent.clear(box);
    await userEvent.type(box, 'a{Shift>}{Enter}{/Shift}b');
    expect(box).toHaveValue('a\nb');
  });

  it('shows stop while busy', async () => {
    const onStop = vi.fn();
    render(<Composer busy onSend={() => {}} onStop={onStop} />);
    await userEvent.click(screen.getByLabelText('Parar geração'));
    expect(onStop).toHaveBeenCalled();
  });

  it('marks attachments and microphone as not implemented', () => {
    render(<Composer busy={false} onSend={() => {}} onStop={() => {}} />);
    expect(screen.getByLabelText('Anexar arquivo (ainda não implementado)')).toBeDisabled();
    expect(screen.getByLabelText('Microfone (ainda não implementado)')).toBeDisabled();
  });
});
