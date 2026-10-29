import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { InternetAccess } from '@buro/shared-types';
import { Icon } from './Icon';

const INTERNET_OPTIONS: { value: InternetAccess; label: string; help: string }[] = [
  { value: 'off', label: 'Desligada', help: 'Tudo fica neste computador.' },
  { value: 'limited', label: 'Limitada', help: 'Pesquisa (Wikipedia e SearXNG local), sem abrir sites.' },
  { value: 'full', label: 'Total', help: 'Pesquisa e lê as páginas encontradas para responder.' },
];

function InternetControl({ value, onChange }: { value: InternetAccess; onChange: (v: InternetAccess) => void }) {
  const [open, setOpen] = useState(false);
  const current = INTERNET_OPTIONS.find((o) => o.value === value) ?? INTERNET_OPTIONS[0];
  return (
    <div className="menu-wrap">
      <button
        type="button"
        className={`icon-btn internet-btn${value !== 'off' ? ' on' : ''}`}
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        aria-label={`Internet: ${current?.label}`}
        title={`Internet: ${current?.label}`}
      >
        <Icon name="globe" />
        {value !== 'off' && <span className="internet-label">{current?.label}</span>}
      </button>
      {open && (
        <div className="menu up" role="menu" onMouseLeave={() => setOpen(false)}>
          <div className="menu-title">Acesso à internet</div>
          {INTERNET_OPTIONS.map((o) => (
            <button
              key={o.value}
              type="button"
              role="menuitemradio"
              aria-checked={o.value === value}
              className={o.value === value ? 'checked' : ''}
              onClick={() => {
                onChange(o.value);
                setOpen(false);
              }}
            >
              <span className="menu-check">{o.value === value && <Icon name="check" size={14} />}</span>
              <span>
                <strong>{o.label}</strong>
                <small>{o.help}</small>
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

interface Props {
  busy: boolean;
  internet?: InternetAccess;
  onInternetChange?: (v: InternetAccess) => void;
  disabled?: boolean;
  placeholder?: string;
  onSend: (text: string) => void;
  onStop: () => void;
}

export function Composer({ busy, disabled, placeholder, onSend, onStop, internet, onInternetChange }: Props) {
  const [text, setText] = useState('');
  const ref = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 240)}px`;
  }, [text]);

  useEffect(() => {
    if (!busy) ref.current?.focus();
  }, [busy]);

  const submit = () => {
    const t = text.trim();
    if (!t || busy || disabled) return;
    onSend(t);
    setText('');
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      submit();
    }
  };

  return (
    <div className="composer">
      <textarea
        ref={ref}
        value={text}
        rows={1}
        placeholder={placeholder ?? 'Diga o que você quer fazer…'}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={onKeyDown}
        disabled={disabled}
        aria-label="Mensagem"
      />
      <div className="composer-bar">
        <div className="composer-tools">
          {internet && onInternetChange && <InternetControl value={internet} onChange={onInternetChange} />}
          <button
            type="button"
            className="icon-btn"
            disabled
            title="Anexos — ainda não implementado (Fase 2)"
            aria-label="Anexar arquivo (ainda não implementado)"
          >
            <Icon name="paperclip" />
          </button>
          <button
            type="button"
            className="icon-btn"
            disabled
            title="Voz — ainda não implementado (Fase 2)"
            aria-label="Microfone (ainda não implementado)"
          >
            <Icon name="mic" />
          </button>
        </div>
        {busy ? (
          <button type="button" className="send-btn stop" onClick={onStop} aria-label="Parar geração">
            <Icon name="stop" size={16} />
          </button>
        ) : (
          <button
            type="button"
            className="send-btn"
            onClick={submit}
            disabled={!text.trim() || disabled}
            aria-label="Enviar"
          >
            <Icon name="send" size={18} />
          </button>
        )}
      </div>
    </div>
  );
}
