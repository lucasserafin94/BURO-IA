import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Message, TurnVersions } from '@buro/shared-types';
import { switcherPlaces, VersionSwitcher } from './VersionSwitcher';

const msg = (id: string, role: Message['role']): Message => ({
  id,
  conversationId: 'c',
  role,
  content: id,
  status: 'complete',
  createdAt: '2026-12-01T10:00:00Z',
  execution: null,
  meta: null,
});
const turn = (messageId: string, over: Partial<TurnVersions> = {}): TurnVersions => ({
  messageId,
  active: 2,
  total: 3,
  edited: false,
  ...over,
});

describe('where the versions show', () => {
  const list = [msg('u1', 'user'), msg('n1', 'notice'), msg('a1', 'assistant'), msg('u2', 'user')];
  const at = (turns: TurnVersions[]) => {
    const places = switcherPlaces(list, turns);
    return { answers: [...places.answers.keys()], questions: [...places.questions.keys()] };
  };

  it('after the last message of the answer, and under a question that was edited', () => {
    expect(at([turn('u1')])).toEqual({ answers: ['a1'], questions: [] });
    expect(at([turn('u1', { edited: true })])).toEqual({ answers: ['a1'], questions: ['u1'] });
  });

  it('under the question when nothing answers it, and nowhere for one not on screen', () => {
    expect(at([turn('u2'), turn('outra')])).toEqual({ answers: [], questions: ['u2'] });
  });
});

describe('the switcher', () => {
  it('goes to the version before and after, by the keyboard too, and stops at the ends', async () => {
    const onShow = vi.fn();
    const { rerender } = render(<VersionSwitcher turn={turn('u1')} of="answer" busy={false} onShow={onShow} />);
    expect(screen.getByRole('group', { name: 'Versões da resposta' })).toHaveTextContent('2/3');
    await userEvent.tab();
    await userEvent.keyboard('{Enter}');
    await userEvent.click(screen.getByRole('button', { name: 'Próxima versão' }));
    expect(onShow.mock.calls).toEqual([[1], [3]]);
    rerender(<VersionSwitcher turn={turn('u1', { active: 3 })} of="answer" busy={false} onShow={onShow} />);
    const next = screen.getByRole('button', { name: 'Próxima versão' });
    expect(next).toHaveAttribute('aria-disabled', 'true');
    expect(next).toHaveFocus();
    await userEvent.click(next);
    expect(onShow).toHaveBeenCalledTimes(2);
  });

  it('waits while the conversation is answering', async () => {
    const onShow = vi.fn();
    render(<VersionSwitcher turn={turn('u1')} of="question" busy onShow={onShow} />);
    await userEvent.click(screen.getByRole('button', { name: 'Versão anterior' }));
    expect(onShow).not.toHaveBeenCalled();
  });
});
