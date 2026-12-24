import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type WheelEvent } from 'react';
import type { BrowserFrame } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { useUi } from '../store/ui';
import { Icon } from './Icon';

const KEYS = new Set(['Enter', 'Backspace', 'Tab', 'Escape', 'ArrowDown', 'ArrowUp']);

/**
 * Live view of the BURO browser window. The same window the agent uses:
 * what you click and type here goes to the page.
 */
export function BrowserPanel() {
  const close = useUi((s) => s.setBrowserOpen);
  const [frame, setFrame] = useState<BrowserFrame | null>(null);
  const [address, setAddress] = useState('');
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [closed, setClosed] = useState(false);
  const img = useRef<HTMLImageElement>(null);
  const pendingText = useRef('');
  const textTimer = useRef<number | null>(null);

  const apply = useCallback(
    (f: BrowserFrame | null) => {
      setFrame(f);
      setClosed(f === null);
      if (f && !editing) setAddress(f.url);
    },
    [editing],
  );

  const run = useCallback(
    async (p: Promise<BrowserFrame | null>) => {
      setBusy(true);
      setError(null);
      try {
        apply(await p);
      } catch (e) {
        setError(errorMessage(e));
      } finally {
        setBusy(false);
      }
    },
    [apply],
  );

  // Poll frames while the panel is visible.
  useEffect(() => {
    let stop = false;
    const tick = async () => {
      if (stop || document.hidden || busy) return;
      try {
        apply(await api.browserFrame());
      } catch {
        // The next tick retries; errors show when the user acts.
      }
    };
    void tick();
    const t = window.setInterval(() => void tick(), 1200);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [apply, busy]);

  const onClick = (e: MouseEvent<HTMLImageElement>) => {
    if (!frame || !img.current) return;
    const r = img.current.getBoundingClientRect();
    const x = ((e.clientX - r.left) / r.width) * frame.width;
    const y = ((e.clientY - r.top) / r.height) * frame.height;
    void run(api.browserClick(x, y));
  };

  const flushText = () => {
    const t = pendingText.current;
    pendingText.current = '';
    if (t) void run(api.browserInput(t, null));
  };

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (KEYS.has(e.key)) {
      e.preventDefault();
      flushText();
      void run(api.browserInput(null, e.key));
    } else if (e.key.length === 1) {
      e.preventDefault();
      // Batch keystrokes so typing a word is one round trip.
      pendingText.current += e.key;
      if (textTimer.current) window.clearTimeout(textTimer.current);
      textTimer.current = window.setTimeout(flushText, 250);
    }
  };

  const lastWheel = useRef(0);
  const onWheel = (e: WheelEvent<HTMLDivElement>) => {
    const now = Date.now();
    if (now - lastWheel.current < 350) return;
    lastWheel.current = now;
    void run(api.browserNav(e.deltaY < 0 ? 'up' : 'down'));
  };

  return (
    <aside className="browser-panel" aria-label="Navegador do BURO">
      <form
        className="browser-bar"
        onSubmit={(e) => {
          e.preventDefault();
          setEditing(false);
          void run(api.browserGo(address));
        }}
      >
        <button
          type="button"
          className="icon-btn"
          title="Voltar"
          aria-label="Voltar"
          onClick={() => void run(api.browserNav('back'))}
        >
          <Icon name="chevronRight" className="flip" size={16} />
        </button>
        <button
          type="button"
          className="icon-btn"
          title="Avançar"
          aria-label="Avançar"
          onClick={() => void run(api.browserNav('forward'))}
        >
          <Icon name="chevronRight" size={16} />
        </button>
        <button
          type="button"
          className="icon-btn"
          title="Recarregar"
          aria-label="Recarregar"
          onClick={() => void run(api.browserNav('reload'))}
        >
          <Icon name="bolt" size={15} />
        </button>
        <input
          type="text"
          value={address}
          placeholder="Endereço ou pesquisa"
          aria-label="Endereço"
          onFocus={() => setEditing(true)}
          onBlur={() => setEditing(false)}
          onChange={(e) => setAddress(e.target.value)}
        />
        <button
          type="button"
          className="icon-btn"
          title="Fechar painel"
          aria-label="Fechar painel"
          onClick={() => close(false)}
        >
          <Icon name="x" size={16} />
        </button>
      </form>
      <div
        className={`browser-view${busy ? ' busy' : ''}`}
        tabIndex={0}
        onKeyDown={onKey}
        onWheel={onWheel}
        aria-label="Página (clique e digite aqui)"
      >
        {frame ? (
          <img ref={img} src={frame.dataUrl} alt={frame.title || 'Página'} onClick={onClick} draggable={false} />
        ) : (
          <div className="browser-empty">
            <Icon name="globe" size={28} />
            <p>
              {closed
                ? 'O navegador do BURO está fechado. Digite um endereço acima, ou peça no chat: "abra o youtube".'
                : 'Abrindo…'}
            </p>
          </div>
        )}
      </div>
      <div className="browser-foot muted small">
        {error ? (
          <span className="error-text" role="alert">
            {error}
          </span>
        ) : frame ? (
          <span title={frame.url}>{frame.title || frame.url}</span>
        ) : (
          <span>Navegador do BURO, separado do seu navegador e dos seus logins.</span>
        )}
        {frame && (
          <button
            type="button"
            className="ghost-btn small"
            disabled={busy}
            title={
              frame.windowed
                ? 'Volta a mostrar só aqui, sem janela separada'
                : 'Abre a mesma página numa janela própria (para uma verificação ou um login)'
            }
            onClick={() => void run(api.browserWindow(!frame.windowed))}
          >
            {frame.windowed ? 'Só no painel' : 'Abrir em janela'}
          </button>
        )}
        {frame && (
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => void api.browserClose().then(() => apply(null))}
          >
            Fechar navegador
          </button>
        )}
      </div>
    </aside>
  );
}
