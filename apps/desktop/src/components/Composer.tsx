import { useEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode } from 'react';
import type { AgentPermissions, InternetAccess, StagedAttachment } from '@buro/shared-types';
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
  onSend: (text: string, attachments: string[], keepWorking: boolean, agentMode: AgentMode) => void;
  onStop: () => void;
  /** The conversation on screen: a queued message never goes to another one. */
  conversationKey?: string | null;
  /** The chosen model's effort, fast mode and usage, under the message box. */
  controls?: ReactNode;
  /** Team aliases (Guru): chips that put `@alias` in the message. */
  mentions?: string[];
}

/** Pasted text longer than this becomes a "texto-colado.txt" attachment. */
const PASTE_AS_FILE_CHARS = 20_000;
/** The computer refuses messages longer than this (MAX_INPUT_CHARS in Rust). */
const MAX_MESSAGE_CHARS = 100_000;
type AgentMode = 'auto' | 'computer' | 'code';
const AGENT_MODES: { value: AgentMode; label: string; help: string }[] = [
  { value: 'auto', label: 'Automático', help: 'O BURO escolhe entre responder e agir.' },
  { value: 'computer', label: 'Agente do computador', help: 'Usa as ferramentas do BURO para agir no PC.' },
  {
    value: 'code',
    label: 'Agente de código',
    help: 'Lê e altera arquivos do projeto e usa o terminal para implementar e conferir.',
  },
];

interface Queued {
  /** The conversation it was written for: it is sent only there. */
  key: string | null;
  text: string;
  /** Whole attachments, so they can go back to the box. */
  files: StagedAttachment[];
  keepWorking: boolean;
  agentMode: AgentMode;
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
  conversationKey,
  controls,
  mentions,
}: Props) {
  const [text, setText] = useState('');
  // Sent while an answer is still coming: it waits here and goes out by itself
  // when the answer ends (Enter used to do nothing, and the text just sat there).
  const [queued, setQueued] = useState<Queued | null>(null);
  const files = useComposerFiles((st) => st.files);
  const addFiles = useComposerFiles((st) => st.add);
  const removeFile = useComposerFiles((st) => st.remove);
  const clearFiles = useComposerFiles((st) => st.clear);
  const [fileError, setFileError] = useState<string | null>(null);
  const [keepWorking, setKeepWorking] = useState(false);
  const [agentMode, setAgentMode] = useState<AgentMode>('auto');
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);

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

  // After a recording the box comes back: focus it with the cursor at the
  // end, so the dictated text can be checked and edited before sending.
  const wasListening = useRef(false);
  useEffect(() => {
    const listening = recording || transcribing;
    if (wasListening.current && !listening) {
      const el = ref.current;
      if (el) {
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
      }
    }
    wasListening.current = listening;
  }, [recording, transcribing]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 240)}px`;
  }, [text]);

  useEffect(() => {
    if (!busy) ref.current?.focus();
  }, [busy]);

  const key = conversationKey ?? null;
  useEffect(() => {
    if (busy || !queued || queued.key !== key) return;
    setQueued(null);
    onSend(
      queued.text,
      queued.files.map((f) => f.id),
      queued.keepWorking,
      queued.agentMode,
    );
  }, [busy, queued, key, onSend]);

  // Another conversation on screen: the queued message goes back to the box
  // (text and attachments) instead of being sent there or lost.
  useEffect(() => {
    if (!queued || queued.key === key) return;
    setText((cur) => [queued.text, cur].filter(Boolean).join('\n\n'));
    addFiles(queued.files);
    setKeepWorking(queued.keepWorking);
    setAgentMode(queued.agentMode);
    setQueued(null);
  }, [key, queued, addFiles]);

  /** Stages a long text as a file; null (and the reason shown) if it failed. */
  const asFile = async (long: string): Promise<string | null> => {
    try {
      const staged = await api.attachPastedText(long);
      addFiles([staged]);
      return staged.id;
    } catch (e) {
      setFileError(errorMessage(e));
      return null;
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const pasted = e.clipboardData.getData('text');
    if (pasted.length <= PASTE_AS_FILE_CHARS) return;
    e.preventDefault();
    setFileError(null);
    void asFile(pasted);
  };

  const submit = async () => {
    if (disabled || transcribing) return;
    // Typed (or dictated) past the limit: send it as a file, not an error.
    if (text.trim().length > MAX_MESSAGE_CHARS) {
      if (await asFile(text.trim())) setText('');
      return;
    }
    // Send (or Enter) while recording: stop and put the text in the box to
    // review; the next press sends it.
    if (recording) {
      await voice.toggle();
      return;
    }
    if (busy) {
      const t = text.trim();
      if (!t && files.length === 0) return;
      // A second message while one waits joins it (Enter used to do nothing).
      setQueued((q) => ({
        key,
        text: q ? [q.text, t].filter(Boolean).join('\n\n') : t,
        files: [...(q?.files ?? []), ...files],
        keepWorking,
        agentMode,
      }));
      setText('');
      clearFiles();
      return;
    }
    const t = text.trim();
    if (!t && files.length === 0) return;
    onSend(
      t,
      files.map((f) => f.id),
      keepWorking,
      agentMode,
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
    <div
      className="composer"
      onKeyDown={(e) => {
        // The box is hidden while recording: Enter stops and fills it.
        if (recording && e.key === 'Enter' && !e.shiftKey) {
          e.preventDefault();
          void submit();
        }
      }}
    >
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
      {queued && (
        <div className="queued-chip" role="status">
          <span className="queued-label">Na fila, vai quando a resposta terminar:</span>
          <span className="queued-text">{queued.text || 'arquivos anexados'}</span>
          <button
            type="button"
            className="icon-btn tiny"
            aria-label="Tirar da fila"
            title="Tirar da fila (o texto e os anexos voltam para a caixa)"
            onClick={() => {
              setText(queued.text);
              addFiles(queued.files);
              setKeepWorking(queued.keepWorking);
              setAgentMode(queued.agentMode);
              setQueued(null);
            }}
          >
            <Icon name="x" size={12} />
          </button>
        </div>
      )}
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
          onPaste={onPaste}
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
          <div className="menu-wrap">
            <button
              type="button"
              className={`icon-btn internet-btn${agentMode !== 'auto' ? ' on' : ''}`}
              onClick={() => setAgentMenuOpen((open) => !open)}
              aria-haspopup="menu"
              aria-expanded={agentMenuOpen}
              aria-label={`Agente: ${AGENT_MODES.find((mode) => mode.value === agentMode)?.label}`}
              title="Escolher quem executa esta mensagem"
            >
              <Icon name={agentMode === 'code' ? 'file' : agentMode === 'computer' ? 'bolt' : 'chip'} size={15} />
              <span className="internet-label">
                {agentMode === 'auto' ? 'Agente: Auto' : agentMode === 'code' ? 'Agente: Código' : 'Agente: PC'}
              </span>
            </button>
            {agentMenuOpen && (
              <div className="menu up" role="menu" onMouseLeave={() => setAgentMenuOpen(false)}>
                <div className="menu-title">Agente desta mensagem</div>
                {AGENT_MODES.map((mode) => (
                  <button
                    key={mode.value}
                    type="button"
                    role="menuitemradio"
                    aria-checked={mode.value === agentMode}
                    className={mode.value === agentMode ? 'checked' : ''}
                    onClick={() => {
                      setAgentMode(mode.value);
                      setAgentMenuOpen(false);
                    }}
                  >
                    <span className="menu-check">{mode.value === agentMode && <Icon name="check" size={14} />}</span>
                    <span>
                      <strong>{mode.label}</strong>
                      <small>{mode.help}</small>
                    </span>
                  </button>
                ))}
              </div>
            )}
          </div>
          <button
            type="button"
            className={`icon-btn internet-btn${keepWorking ? ' on' : ''}`}
            onClick={() => setKeepWorking((value) => !value)}
            aria-pressed={keepWorking}
            title="Continue usando ferramentas até concluir e verificar o objetivo (limite de 512 etapas; você pode parar a qualquer momento)"
            aria-label={`Execução até concluir: ${keepWorking ? 'ligada' : 'desligada'}`}
          >
            <Icon name="bolt" size={15} />
            <span className="internet-label">Até concluir</span>
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => void pickFiles()}
            disabled={disabled}
            title="Anexar arquivos (código, texto, PDF, Word, Excel, PowerPoint, OpenDocument, imagens, áudio)"
            aria-label="Anexar arquivos"
          >
            <Icon name="paperclip" />
          </button>
          <MicButton voice={voice} disabled={disabled} />
        </div>
        {mentions && mentions.length > 0 && (
          <div className="mention-chips" aria-label="Falar com um modelo do time">
            {mentions.map((a) => (
              <button
                key={a}
                type="button"
                className="mention-chip"
                onClick={() => setText((t) => (t.includes(`@${a}`) ? t : `@${a} ${t}`))}
                title={`Mandar esta mensagem só para @${a}`}
              >
                @{a}
              </button>
            ))}
          </div>
        )}
        {controls && <div className="composer-models">{controls}</div>}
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
            aria-label={recording ? 'Parar e revisar' : 'Enviar'}
            title={recording ? 'Parar a gravação e colocar o texto na caixa para revisar' : 'Enviar'}
          >
            <Icon name="send" size={18} />
          </button>
        )}
      </div>
    </div>
  );
}
