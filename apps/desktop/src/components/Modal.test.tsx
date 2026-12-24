import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { AboveDialogs, Modal } from './Modal';

// The focus itself is kept inside and given back by the browser's own
// `<dialog>`, which jsdom does not do: here, that it is opened and closed as one.
const showModal = vi.spyOn(HTMLDialogElement.prototype, 'showModal');
const close = vi.spyOn(HTMLDialogElement.prototype, 'close');
const esc = (el: Element) => fireEvent(el, new Event('cancel', { cancelable: true }));

beforeEach(() => {
  showModal.mockClear();
  close.mockClear();
});
afterEach(() => vi.clearAllMocks());

describe('Modal', () => {
  it('is a named native modal window, closed by Esc and by a click beside it', () => {
    const onClose = vi.fn();
    const { unmount } = render(
      <Modal label="Configurações" className="modal" closeOnBackdrop onClose={onClose}>
        <p>dentro</p>
      </Modal>,
    );
    const dialog = screen.getByRole('dialog', { name: 'Configurações' });
    expect(dialog.tagName).toBe('DIALOG');
    expect(showModal).toHaveBeenCalledOnce();
    fireEvent.mouseDown(screen.getByText('dentro'));
    expect(onClose).not.toHaveBeenCalled();
    // Esc arrives as "cancel". The window only closes when its owner says so.
    expect(esc(dialog)).toBe(false);
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.mouseDown(dialog);
    expect(onClose).toHaveBeenCalledTimes(2);
    unmount();
    expect(close).toHaveBeenCalledOnce();
  });

  it('waits while busy, and ignores the Esc of a window opened from it', () => {
    const onClose = vi.fn();
    const { rerender } = render(
      <Modal label="Fora" className="" busy onClose={onClose}>
        x
      </Modal>,
    );
    esc(screen.getByRole('dialog'));
    expect(onClose).not.toHaveBeenCalled();
    rerender(
      <Modal label="Fora" className="" onClose={onClose}>
        <Modal label="Dentro" className="" onClose={() => {}}>
          x
        </Modal>
      </Modal>,
    );
    esc(screen.getByRole('dialog', { name: 'Dentro' }));
    expect(onClose).not.toHaveBeenCalled();
  });
});

it('notices move into the window on top, keeping what they show', async () => {
  const Notice = () => {
    const [n, setN] = useState(0);
    return (
      <button type="button" onClick={() => setN(n + 1)}>
        Aviso {n}
      </button>
    );
  };
  const view = (open: boolean) => (
    <>
      <AboveDialogs>
        <Notice />
      </AboveDialogs>
      {open && (
        <Modal label="Janela" className="" onClose={() => {}}>
          x
        </Modal>
      )}
    </>
  );
  const { rerender } = render(view(false));
  await userEvent.click(screen.getByRole('button', { name: 'Aviso 0' }));
  rerender(view(true));
  expect(screen.getByRole('dialog')).toContainElement(screen.getByRole('button', { name: 'Aviso 1' }));
  rerender(view(false));
  expect(screen.getByRole('button', { name: 'Aviso 1' })).toBeInTheDocument();
});
