import {
  useEffect,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import { Icon } from './Icon';

type ButtonProps = Omit<ComponentProps<'button'>, 'type' | 'ref' | 'onClick' | 'onKeyDown'>;

/** What a menu and a pop-up panel share: Esc and a click outside close it, and the focus goes back to its button. */
function usePopup(open: boolean, onOpenChange: (open: boolean) => void) {
  const wrap = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const focusInside = useRef(false);

  useEffect(() => {
    if (open || !focusInside.current) return;
    focusInside.current = false;
    trigger.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!wrap.current || wrap.current.contains(e.target as Node)) return;
      // The focus goes to what was clicked.
      focusInside.current = false;
      onOpenChange(false);
    };
    const onKey = (e: globalThis.KeyboardEvent) => e.key === 'Escape' && onOpenChange(false);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open, onOpenChange]);

  const track = {
    onFocus: () => {
      focusInside.current = true;
    },
    onBlur: (e: FocusEvent<HTMLDivElement>) => {
      if (!e.currentTarget.contains(e.relatedTarget)) focusInside.current = false;
    },
  };
  return { wrap, trigger, track };
}

export interface MenuItem {
  id: string;
  label: string;
  help?: string;
  /** Set on every item of a menu that picks one option. */
  checked?: boolean;
  onSelect: () => void;
}

const fold = (text: string) =>
  text
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .toLowerCase();

const optionsOf = (list: HTMLElement | null) => [
  ...(list?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? []),
];

/** Letters typed within this time are one word. */
const TYPING_MS = 700;

/** A button that opens a list of actions, or of options to pick one. */
export function Menu({
  label,
  heading = false,
  items,
  foot,
  className = '',
  button,
}: {
  /** The name of the menu. */
  label: string;
  /** Also shows the name above the items. */
  heading?: boolean;
  items: MenuItem[];
  foot?: ReactNode;
  /** Where it opens: `up`, `align-end`. */
  className?: string;
  button: ButtonProps;
}) {
  const [open, setOpen] = useState(false);
  const { wrap, trigger, track } = usePopup(open, setOpen);
  const list = useRef<HTMLDivElement>(null);
  const openAt = useRef<'current' | 'last'>('current');
  const typed = useRef({ text: '', at: 0 });
  const id = useId();

  useEffect(() => {
    if (!open) return;
    const all = optionsOf(list.current);
    const start =
      openAt.current === 'last' ? all.at(-1) : (all.find((o) => o.getAttribute('aria-checked') === 'true') ?? all[0]);
    start?.focus();
  }, [open]);

  const show = (at: 'current' | 'last') => {
    openAt.current = at;
    typed.current = { text: '', at: 0 };
    setOpen(true);
  };

  /** The next item that starts with what was typed; the same letter again goes to the following one. */
  const find = (key: string, from: number): number => {
    const now = Date.now();
    const text = now - typed.current.at < TYPING_MS ? typed.current.text + fold(key) : fold(key);
    typed.current = { text, at: now };
    const wanted = [...text].every((c) => c === text[0]) ? text.slice(0, 1) : text;
    const first = wanted.length === 1 ? from + 1 : Math.max(from, 0);
    for (let step = 0; step < items.length; step++) {
      const i = (first + step) % items.length;
      if (fold(items[i]?.label ?? '').startsWith(wanted)) return i;
    }
    return from;
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const all = optionsOf(e.currentTarget);
    const at = all.findIndex((o) => o === document.activeElement);
    let next: number;
    if (e.key === 'ArrowDown') next = (at + 1) % all.length;
    else if (e.key === 'ArrowUp') next = at <= 0 ? all.length - 1 : at - 1;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = all.length - 1;
    else if (e.key === 'Tab') {
      // Closes, and Tab goes on from the button.
      setOpen(false);
      return;
    } else if (e.key.length === 1 && e.key !== ' ' && !e.ctrlKey && !e.metaKey && !e.altKey) next = find(e.key, at);
    else return;
    e.preventDefault();
    all[next]?.focus();
  };

  return (
    <div className="menu-wrap" ref={wrap}>
      <button
        {...button}
        type="button"
        ref={trigger}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        onClick={() => (open ? setOpen(false) : show('current'))}
        onKeyDown={(e) => {
          if (open || (e.key !== 'ArrowDown' && e.key !== 'ArrowUp')) return;
          e.preventDefault();
          show(e.key === 'ArrowUp' ? 'last' : 'current');
        }}
      />
      {open && (
        <div
          id={id}
          ref={list}
          className={`menu ${className}`}
          role="menu"
          aria-label={label}
          aria-describedby={foot ? `${id}-foot` : undefined}
          onKeyDown={onKeyDown}
          {...track}
        >
          {heading && (
            <div className="menu-title" aria-hidden="true">
              {label}
            </div>
          )}
          {items.map((item) => {
            const pick = item.checked !== undefined;
            return (
              <button
                key={item.id}
                type="button"
                tabIndex={-1}
                role={pick ? 'menuitemradio' : 'menuitem'}
                aria-checked={item.checked}
                className={item.checked ? 'checked' : ''}
                onClick={() => {
                  item.onSelect();
                  setOpen(false);
                }}
              >
                {pick ? (
                  <>
                    <span className="menu-check">{item.checked && <Icon name="check" size={14} />}</span>
                    <span>
                      <strong>{item.label}</strong> {item.help && <small>{item.help}</small>}
                    </span>
                  </>
                ) : (
                  item.label
                )}
              </button>
            );
          })}
          {foot && (
            <div id={`${id}-foot`} className="menu-foot" role="presentation">
              {foot}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** A button that opens a small panel with fields and buttons of its own (Tab walks through them). */
export function Popover({
  open,
  onOpenChange,
  label,
  className,
  button,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  label: string;
  className: string;
  button: ButtonProps;
  children: ReactNode;
}) {
  const { wrap, trigger, track } = usePopup(open, onOpenChange);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();
  useEffect(() => {
    if (open) panel.current?.focus({ preventScroll: true });
  }, [open]);
  return (
    <div className="menu-wrap" ref={wrap}>
      <button
        aria-haspopup="dialog"
        aria-expanded={open}
        {...button}
        type="button"
        ref={trigger}
        aria-controls={open ? id : undefined}
        onClick={() => onOpenChange(!open)}
      />
      {open && (
        <div
          id={id}
          ref={panel}
          className={`menu ${className}`}
          role="dialog"
          aria-label={label}
          tabIndex={-1}
          {...track}
        >
          {children}
        </div>
      )}
    </div>
  );
}
