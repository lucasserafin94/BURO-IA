import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { create } from 'zustand';

/** The modal windows open now, the last one on top. */
const useOpenDialogs = create<{ stack: HTMLDialogElement[] }>(() => ({ stack: [] }));

/**
 * A modal window on the native `<dialog>`: the rest of BURO is inert, Tab
 * stays inside, Esc closes it and the focus goes back to where it was.
 */
export function Modal({
  label,
  className,
  busy = false,
  closeOnBackdrop = false,
  onClose,
  children,
}: {
  label: string;
  className: string;
  /** Something is being done that closing would hide: Esc waits. */
  busy?: boolean;
  /** A click beside the window closes it (only for a window with no padding of its own). */
  closeOnBackdrop?: boolean;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  // Layout effect: the focus only returns if it closes while still in the page.
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    dialog.showModal();
    useOpenDialogs.setState((s) => ({ stack: [...s.stack, dialog] }));
    return () => {
      dialog.close();
      useOpenDialogs.setState((s) => ({ stack: s.stack.filter((d) => d !== dialog) }));
    };
  }, []);
  return (
    <dialog
      ref={ref}
      className={className}
      aria-label={label}
      onCancel={(e) => {
        // React also brings here the events of a window opened from this one, and of file fields.
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        if (!busy) onClose();
      }}
      onClose={(e) => {
        // The webview may close it by itself on a second Esc.
        if (e.target !== e.currentTarget || e.currentTarget.open) return;
        if (busy) e.currentTarget.showModal();
        else onClose();
      }}
      onMouseDown={(e) => {
        if (closeOnBackdrop && !busy && e.target === e.currentTarget) onClose();
      }}
    >
      {children}
    </dialog>
  );
}

/**
 * Floating notices that keep working over a modal window. Everything outside
 * the window on top is inert, so they move into it. The element that holds
 * them is always the same: what they were showing is kept.
 */
export function AboveDialogs({ children }: { children: ReactNode }) {
  const top = useOpenDialogs((s) => s.stack.at(-1));
  const [host] = useState(() => {
    const el = document.createElement('div');
    el.style.display = 'contents';
    return el;
  });
  useEffect(() => {
    (top ?? document.body).append(host);
    return () => host.remove();
  }, [top, host]);
  return createPortal(children, host);
}
