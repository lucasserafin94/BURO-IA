import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { api, errorMessage } from '../lib/ipc';
import { qk, sendChat } from '../lib/chat';
import { applyRevision, replyTo, revisionPrompt, useCanvas, type Selection } from '../lib/canvas';
import { useUi } from '../store/ui';
import { Icon } from './Icon';
import { Markdown } from './Markdown';

/** Typing pauses longer than this start a new version for "Desfazer". */
const VERSION_PAUSE_MS = 1500;

type SaveFormat = 'docx' | 'pdf' | 'md';

/**
 * The Canvas: an answer as a document beside the chat. The person edits it,
 * asks BURO to rewrite all of it or only the selected part, undoes versions
 * and saves it as Word, PDF or Markdown.
 */
export function CanvasPanel({ conversationId }: { conversationId: string }) {
  const qc = useQueryClient();
  const doc = useCanvas((s) => s.docs[conversationId]);
  const { close, setText, setTitle, undo, redo, setPending, discard } = useCanvas.getState();
  const [mode, setMode] = useState<'edit' | 'view'>('edit');
  const [instruction, setInstruction] = useState('');
  const [selection, setSelection] = useState<Selection | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const typing = useRef<ReturnType<typeof setTimeout> | null>(null);
  const area = useRef<HTMLTextAreaElement | null>(null);

  const { data: messages } = useQuery({
    queryKey: qk.messages(conversationId),
    queryFn: () => api.getMessages(conversationId),
  });
  const reply = doc?.pending ? replyTo(doc.pending, messages ?? []) : null;

  useEffect(
    () => () => {
      if (typing.current) clearTimeout(typing.current);
    },
    [],
  );

  if (!doc) return null;

  const edit = (text: string) => {
    // The first keystroke after a pause keeps the previous version.
    setText(conversationId, text, typing.current === null);
    if (typing.current) clearTimeout(typing.current);
    typing.current = setTimeout(() => {
      typing.current = null;
    }, VERSION_PAUSE_MS);
  };

  const readSelection = () => {
    const el = area.current;
    if (!el) return;
    const { selectionStart: a, selectionEnd: b } = el;
    setSelection(a !== b ? [a, b] : null);
  };

  const ask = async () => {
    const what = instruction.trim();
    if (!what) return;
    setError(null);
    const part = selection ? doc.text.slice(selection[0], selection[1]) : doc.text;
    setPending(conversationId, { selection, knownIds: (messages ?? []).map((m) => m.id) });
    setInstruction('');
    await sendChat(qc, conversationId, revisionPrompt(what, part, !!selection), useUi.getState().modelOverride);
  };

  const apply = () => {
    if (!reply || !doc.pending) return;
    setText(conversationId, applyRevision(doc.text, doc.pending.selection, reply.content), true);
    setPending(conversationId, null);
    setSelection(null);
  };

  const saveAs = (format: SaveFormat) => {
    setError(null);
    setNotice(null);
    api
      .saveCanvas(conversationId, doc.title, doc.text, format)
      .then((path) => {
        if (path) {
          setNotice(`Salvo em ${path}`);
          void qc.invalidateQueries({ queryKey: qk.outputs(conversationId) });
        }
      })
      .catch((e: unknown) => setError(errorMessage(e)));
  };

  const waiting = !!doc.pending && !reply;
  const words = doc.text.trim() ? doc.text.trim().split(/\s+/).length : 0;

  return (
    <aside className="canvas-panel" aria-label="Canvas">
      <header className="canvas-head">
        <input
          className="canvas-title"
          value={doc.title}
          aria-label="Título do documento"
          onChange={(e) => setTitle(conversationId, e.target.value)}
        />
        <button
          type="button"
          className="icon-btn tiny"
          title="Desfazer"
          aria-label="Desfazer"
          disabled={doc.history.length === 0}
          onClick={() => undo(conversationId)}
        >
          ↶
        </button>
        <button
          type="button"
          className="icon-btn tiny"
          title="Refazer"
          aria-label="Refazer"
          disabled={doc.future.length === 0}
          onClick={() => redo(conversationId)}
        >
          ↷
        </button>
        <button
          type="button"
          className="ghost-btn small"
          aria-pressed={mode === 'view'}
          onClick={() => setMode(mode === 'edit' ? 'view' : 'edit')}
        >
          {mode === 'edit' ? 'Ver formatado' : 'Editar'}
        </button>
        <button type="button" className="icon-btn" onClick={close} aria-label="Fechar o Canvas" title="Fechar">
          <Icon name="x" />
        </button>
      </header>

      <div className="canvas-body">
        {mode === 'edit' ? (
          <textarea
            ref={area}
            className="canvas-text"
            value={doc.text}
            spellCheck
            aria-label="Texto do documento"
            onChange={(e) => edit(e.target.value)}
            onSelect={readSelection}
            onKeyUp={readSelection}
            onMouseUp={readSelection}
          />
        ) : (
          <div className="canvas-view">
            <Markdown text={doc.text} />
          </div>
        )}
      </div>

      {reply && doc.pending && (
        <div className="canvas-reply" role="status">
          <span>O BURO reescreveu {doc.pending.selection ? 'o trecho' : 'o texto'}.</span>
          <button type="button" className="primary-btn small" onClick={apply}>
            Aplicar no Canvas
          </button>
          <button type="button" className="ghost-btn small" onClick={() => setPending(conversationId, null)}>
            Ignorar
          </button>
        </div>
      )}

      <footer className="canvas-foot">
        <form
          className="canvas-ask"
          onSubmit={(e) => {
            e.preventDefault();
            void ask();
          }}
        >
          <input
            value={instruction}
            onChange={(e) => setInstruction(e.target.value)}
            placeholder={
              selection
                ? 'O que mudar no trecho selecionado? (ex.: mais formal)'
                : 'O que mudar no texto? (ex.: resuma, traduza, deixe mais formal)'
            }
            aria-label="Pedido ao BURO"
            disabled={waiting}
          />
          <button type="submit" className="primary-btn small" disabled={waiting || !instruction.trim()}>
            {waiting ? 'Reescrevendo…' : selection ? 'Reescrever trecho' : 'Pedir ao BURO'}
          </button>
        </form>
        <div className="canvas-actions">
          <span className="muted small">{words} palavra(s)</span>
          <span className="canvas-spacer" />
          <button type="button" className="ghost-btn small" onClick={() => saveAs('docx')}>
            Salvar Word
          </button>
          <button type="button" className="ghost-btn small" onClick={() => saveAs('pdf')}>
            Salvar PDF
          </button>
          <button type="button" className="ghost-btn small" onClick={() => saveAs('md')}>
            Markdown
          </button>
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => void navigator.clipboard.writeText(doc.text).then(() => setNotice('Texto copiado.'))}
          >
            Copiar
          </button>
          {confirmDiscard ? (
            <>
              <button type="button" className="ghost-btn small danger" onClick={() => discard(conversationId)}>
                Apagar o rascunho
              </button>
              <button type="button" className="ghost-btn small" onClick={() => setConfirmDiscard(false)}>
                Manter
              </button>
            </>
          ) : (
            <button
              type="button"
              className="ghost-btn small"
              title="Apagar o rascunho do Canvas desta conversa"
              onClick={() => setConfirmDiscard(true)}
            >
              Descartar
            </button>
          )}
        </div>
        {notice && <div className="muted small">{notice}</div>}
        {error && (
          <div className="error-text" role="alert">
            {error}
          </div>
        )}
      </footer>
    </aside>
  );
}
