import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { AgentPermissions, InternetAccess } from '@buro/shared-types';
import { Icon } from './Icon';
import { MicButton, Waveform, useVoice } from './MicButton';
import { api, errorMessage } from '../lib/ipc';
import { formatBytes } from '../lib/format';
import { useComposerFiles } from '../store/ui';

const KIND_ICON = { text: 'file', code: 'file', pdf: 'file', image: 'file', audio: 'mic', other: 'file' } as const;
const KIND_LABEL = {
  text: 'Texto',
  code: 'Código',
  pdf: 'PDF',
  image: 'Imagem',
  audio: 'Áudio',
  other: 'Arquivo',
} as const;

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

const PERMISSION_OPTIONS: { value: AgentPermissions; label: string; help: string }[] = [
  { value: 'ask', label: 'Perguntar sempre', help: 'Toda ação que muda algo no PC pede sua autorização.' },
  {
    value: 'allowEdits',
    label: 'Autorizar edições',
    help: 'Cria e edita arquivos e usa sites sem perguntar. Apagar e comandos continuam pedindo.',
  },
  {
    value: 'allowAll',
    label: 'Autorizar tudo',
    help: 'Não pergunta nada, nem para apagar ou rodar comandos. Instalar programas e pagar sempre pedem.',
  },
];

function PermissionsControl({ value, onChange }: { value: AgentPermissions; onChange: (v: AgentPermissions) => void }) {
  const [open, setOpen] = useState(false);
  const current = PERMISSION_OPTIONS.find((o) => o.value === value) ?? PERMISSION_OPTIONS[0];
  return (
    <div className="menu-wrap">
      <button
        type="button"
        className={`icon-btn internet-btn${value !== 'ask' ? ' on warn' : ''}`}
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        aria-label={`Permissões: ${current?.label}`}
        title={`Permissões do agente: ${current?.label}`}
      >
        <Icon name="lock" />
        {value !== 'ask' && <span className="internet-label">{current?.label}</span>}
      </button>
      {open && (
        <div className="menu up" role="menu" onMouseLeave={() => setOpen(false)}>
          <div className="menu-title">Ações no computador</div>
          {PERMISSION_OPTIONS.map((o) => (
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
          <div className="menu-foot">
            Pastas do sistema, senhas e as pastas principais inteiras (Documentos, Área de Trabalho…) ficam protegidas
            em qualquer modo. Tudo fica na auditoria.
          </div>
        </div>
      )}
    </div>
  );
}

interface Props {
  busy: boolean;
  permissions?: AgentPermissions;
  onPermissionsChange?: (v: AgentPermissions) => void;
  internet?: InternetAccess;
  onInternetChange?: (v: InternetAccess) => void;
  disabled?: boolean;
  placeholder?: string;
  onSend: (text: string, attachments: string[]) => void;
  onStop: () => void;
}

export function Composer({
  busy,
  disabled,
  placeholder,
  onSend,
  onStop,
  internet,
  onInternetChange,
  permissions,
  onPermissionsChange,
}: Props) {
  const [text, setText] = useState('');
  const files = useComposerFiles((st) => st.files);
  const addFiles = useComposerFiles((st) => st.add);
  const removeFile = useComposerFiles((st) => st.remove);
  const clearFiles = useComposerFiles((st) => st.clear);
  const [fileError, setFileError] = useState<string | null>(null);

  const pickFiles = async () => {
    setFileError(null);
    try {
      const staged = await api.pickAttachments();
      if (staged.length) addFiles(staged);
    } catch (e) {
      setFileError(errorMessage(e));
    }
  };
  const ref = useRef<HTMLTextAreaElement>(null);
  const voice = useVoice((t) => {
    setText((cur) => (cur.trim() ? `${cur.trimEnd()} ${t}` : t));
    ref.current?.focus();
  });
  const recording = voice.phase === 'recording';
  const transcribing = voice.phase === 'transcribing';

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 240)}px`;
  }, [text]);

  useEffect(() => {
    if (!busy) ref.current?.focus();
  }, [busy]);

  const submit = async () => {
    if (busy || disabled || transcribing) return;
    let t = text.trim();
    // Sending while recording: stop, transcribe and send it all at once.
    if (recording) {
      const spoken = await voice.finish();
      if (!spoken && !t && files.length === 0) return;
      t = [t, spoken ?? ''].filter(Boolean).join(' ');
    }
    if (!t && files.length === 0) return;
    onSend(
      t,
      files.map((f) => f.id),
    );
    setText('');
    clearFiles();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submit();
    }
  };

  return (
    <div className="composer">
      {files.length > 0 && (
        <div className="file-chips">
          {files.map((f) => (
            <span key={f.id} className={`file-chip kind-${f.kind}`} title={f.name}>
              <Icon name={KIND_ICON[f.kind]} size={13} />
              <span className="file-chip-name">{f.name}</span>
              <span className="file-chip-meta">
                {KIND_LABEL[f.kind]} · {formatBytes(f.size)}
              </span>
              <button
                type="button"
                className="icon-btn tiny"
                aria-label={`Remover ${f.name}`}
                onClick={() => {
                  removeFile(f.id);
                  void api.removeAttachment(f.id);
                }}
              >
                <Icon name="x" size={12} />
              </button>
            </span>
          ))}
        </div>
      )}
      {fileError && <div className="error-text file-error">{fileError}</div>}
      {recording ? (
        <Waveform recorder={voice.recorder} seconds={voice.seconds} />
      ) : transcribing ? (
        <div className="waveform transcribing" role="status">
          <span className="typing" /> Transcrevendo…
        </div>
      ) : (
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
      )}
      <div className="composer-bar">
        <div className="composer-tools">
          {internet && onInternetChange && <InternetControl value={internet} onChange={onInternetChange} />}
          {permissions && onPermissionsChange && (
            <PermissionsControl value={permissions} onChange={onPermissionsChange} />
          )}
          <button
            type="button"
            className="icon-btn"
            onClick={() => void pickFiles()}
            disabled={disabled}
            title="Anexar arquivos (código, texto, PDF, imagens, áudio)"
            aria-label="Anexar arquivos"
          >
            <Icon name="paperclip" />
          </button>
          <MicButton voice={voice} disabled={disabled} />
        </div>
        {busy ? (
          <button type="button" className="send-btn stop" onClick={onStop} aria-label="Parar geração">
            <Icon name="stop" size={16} />
          </button>
        ) : (
          <button
            type="button"
            className="send-btn"
            onClick={() => void submit()}
            disabled={(!text.trim() && files.length === 0 && !recording) || transcribing || disabled}
            aria-label={recording ? 'Parar e enviar' : 'Enviar'}
            title={recording ? 'Parar a gravação e enviar' : 'Enviar'}
          >
            <Icon name="send" size={18} />
          </button>
        )}
      </div>
    </div>
  );
}
