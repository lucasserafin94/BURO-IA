import { useEffect, useRef, useState } from 'react';
import type { TerminalEvent } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

export type TerminalLine = { text: string; kind: 'cmd' | 'out' | 'err' | 'info' };

/** Lines kept on screen; older ones scroll away. */
const MAX_LINES = 2000;

/** The line a terminal event adds to the screen. */
export function lineOf(e: TerminalEvent): TerminalLine {
  if (e.event === 'line') return { text: e.data.text, kind: e.data.stderr ? 'err' : 'out' };
  if (e.data.stopped) return { text: 'Comando interrompido.', kind: 'info' };
  return {
    text: e.data.code === 0 ? 'Concluído.' : `Terminou com código ${e.data.code ?? '?'}.`,
    kind: e.data.code === 0 ? 'info' : 'err',
  };
}

/**
 * "Terminal do projeto": commands typed here run in the project folder, with
 * their output live. Only the person runs commands here; the agent uses its
 * own tool, behind its permission cards.
 */
export function ProjectTerminal({ conversationId, onClose }: { conversationId: string; onClose: () => void }) {
  const [lines, setLines] = useState<TerminalLine[]>([]);
  const [input, setInput] = useState('');
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<string[]>([]);
  const [at, setAt] = useState(-1);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => end.current?.scrollIntoView({ block: 'end' }), [lines]);
  useEffect(() => {
    setLines([]);
    setHistory([]);
  }, [conversationId]);

  const push = (l: TerminalLine) => setLines((old) => [...old, l].slice(-MAX_LINES));
  const run = async () => {
    const cmd = input.trim();
    if (!cmd || running) return;
    setInput('');
    setAt(-1);
    setHistory((h) => [cmd, ...h.filter((x) => x !== cmd)].slice(0, 50));
    push({ text: `> ${cmd}`, kind: 'cmd' });
    setRunning(true);
    try {
      await api.runProjectCommand(conversationId, cmd, (e) => push(lineOf(e)));
    } catch (e) {
      push({ text: errorMessage(e), kind: 'err' });
    } finally {
      setRunning(false);
    }
  };
  return (
    <section className="project-terminal" aria-label="Terminal do projeto">
      <div className="pt-head">
        <span>Terminal do projeto</span>
        <span className="muted small">roda na pasta do projeto</span>
        <span className="pt-actions">
          {running && (
            <button
              type="button"
              className="ghost-btn small"
              onClick={() => void api.stopProjectCommand(conversationId)}
            >
              Parar
            </button>
          )}
          <button type="button" className="ghost-btn small" onClick={() => setLines([])} disabled={running}>
            Limpar
          </button>
          <button type="button" className="icon-btn" aria-label="Fechar o terminal" onClick={onClose}>
            <Icon name="x" size={14} />
          </button>
        </span>
      </div>
      <pre className="pt-output" aria-live="polite">
        {lines.map((l, i) => (
          <span key={i} className={`pt-line pt-${l.kind}`}>
            {l.text || ' '}
            {'\n'}
          </span>
        ))}
        <div ref={end} />
      </pre>
      <form
        className="pt-input"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <span aria-hidden="true">&gt;</span>
        <input
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'ArrowUp' && history.length > 0) {
              e.preventDefault();
              const next = Math.min(at + 1, history.length - 1);
              setAt(next);
              setInput(history[next] ?? '');
            } else if (e.key === 'ArrowDown') {
              e.preventDefault();
              const next = at - 1;
              setAt(next);
              setInput(next >= 0 ? (history[next] ?? '') : '');
            }
          }}
          placeholder={running ? 'Rodando…' : 'Digite um comando (ex.: npm test, cargo build, git status)'}
          aria-label="Comando"
          disabled={running}
          spellCheck={false}
        />
      </form>
    </section>
  );
}
