import { useState } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Menu, Popover } from './Menu';

const pick = vi.fn();
const LEVELS = ['Baixo', 'Médio', 'Alto', 'Muito alto'];

const show = () =>
  render(
    <>
      <Menu
        label="Esforço"
        heading
        button={{ children: 'Abrir' }}
        items={LEVELS.map((label) => ({
          id: label,
          label,
          help: 'ajuda',
          checked: label === 'Médio',
          onSelect: () => pick(label),
        }))}
      />
      <button type="button">Depois</button>
    </>,
  );
const button = () => screen.getByRole('button', { name: 'Abrir' });
const option = (name: string) => screen.getByRole('menuitemradio', { name: `${name} ajuda` });

describe('Menu', () => {
  beforeEach(() => pick.mockReset());

  it('opens on the chosen option, with a name and roles', async () => {
    show();
    expect(button()).toHaveAttribute('aria-expanded', 'false');
    await userEvent.click(button());
    expect(button()).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('menu', { name: 'Esforço' })).toBeInTheDocument();
    expect(option('Médio')).toBeChecked();
    expect(option('Médio')).toHaveFocus();
  });

  it('walks with the arrows, Home and End, picks with Enter and gives the focus back', async () => {
    const user = userEvent.setup();
    show();
    await user.tab();
    await user.keyboard('{ArrowUp}');
    expect(option('Muito alto')).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(option('Baixo')).toHaveFocus();
    await user.keyboard('{ArrowUp}{ArrowUp}');
    expect(option('Alto')).toHaveFocus();
    await user.keyboard('{Home}');
    expect(option('Baixo')).toHaveFocus();
    await user.keyboard('{End}{Enter}');
    expect(pick).toHaveBeenCalledExactlyOnceWith('Muito alto');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(button()).toHaveFocus();
  });

  it('goes to what is typed, without accents, and the same letter goes on', async () => {
    const user = userEvent.setup();
    show();
    await user.click(button());
    await user.keyboard('a');
    expect(option('Alto')).toHaveFocus();
    await user.keyboard('{Escape}');
    await user.click(button());
    await user.keyboard('mu');
    expect(option('Muito alto')).toHaveFocus();
    await user.keyboard('{Escape}');
    await user.click(button());
    await user.keyboard('mm');
    expect(option('Médio')).toHaveFocus();
  });

  it('closes with Esc, Tab and a click outside, picking nothing', async () => {
    const user = userEvent.setup();
    show();
    await user.click(button());
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(button()).toHaveFocus();
    await user.click(button());
    await user.tab();
    expect(screen.queryByRole('menu')).toBeNull();
    await user.click(button());
    await user.click(screen.getByRole('button', { name: 'Depois' }));
    expect(screen.queryByRole('menu')).toBeNull();
    expect(screen.getByRole('button', { name: 'Depois' })).toHaveFocus();
    expect(pick).not.toHaveBeenCalled();
  });
});

describe('Popover', () => {
  it('takes the focus, and gives it back when it closes', async () => {
    const user = userEvent.setup();
    const Panel = () => {
      const [open, setOpen] = useState(false);
      return (
        <Popover open={open} onOpenChange={setOpen} label="Time" className="" button={{ children: 'Abrir' }}>
          <input aria-label="Apelido" />
          <button type="button" onClick={() => setOpen(false)}>
            Salvar
          </button>
        </Popover>
      );
    };
    render(<Panel />);
    await user.click(button());
    expect(screen.getByRole('dialog', { name: 'Time' })).toHaveFocus();
    await user.tab();
    expect(screen.getByLabelText('Apelido')).toHaveFocus();
    await user.keyboard('oi{Escape}');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(button()).toHaveFocus();
    await user.click(button());
    await user.click(screen.getByRole('button', { name: 'Salvar' }));
    expect(button()).toHaveFocus();
  });
});
