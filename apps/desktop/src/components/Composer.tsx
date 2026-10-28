import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { Icon } from './Icon';

interface Props {
  busy: boolean;
  disabled?: boolean;
  placeholder?: string;
  onSend: (text: string) => void;
  onStop: () => void;
}

export function Composer({ busy, disabled, placeholder, onSend, onStop }: Props) {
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
