import { useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { api, errorMessage } from '../lib/ipc';

/** The site of a web address, or `null` when it is not one BURO opens. */
export function webHost(url: string | undefined): string | null {
  try {
    const u = new URL(url ?? '');
    return u.protocol === 'http:' || u.protocol === 'https:' ? u.hostname : null;
  } catch {
    return null;
  }
}

const bare = (host: string) => host.toLowerCase().replace(/^www\./, '');

/** The site a link's text claims to open, when it reads like an address of another one. */
export function claimedHost(text: string, host: string): string | null {
  const named = /^(https?:\/\/|www\.)?((?:[\p{L}\d-]+\.)+\p{L}{2,})(?=[/:?#]|$)/iu.exec(text.trim());
  if (!named?.[2]) return null;
  // "Node.js" and "package.json" are names, not addresses.
  if (!named[1] && !/\.(com|org|net|gov|edu|app|dev|br|pt)$/i.test(named[2])) return null;
  const claimed = bare(named[2]);
  const real = bare(host);
  return claimed === real || real.endsWith(`.${claimed}`) ? null : claimed;
}

function OpenLinkDialog({
  url,
  host,
  text,
  onClose,
}: {
  url: string;
  host: string;
  text: string;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [opening, setOpening] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const claimed = claimedHost(text, host);
  useEffect(() => dialog.current?.showModal(), []);

  const open = async () => {
    setOpening(true);
    setError(null);
    try {
      await api.openExternalUrl(url);
      onClose();
    } catch (e) {
      setError(errorMessage(e));
      setOpening(false);
    }
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
    } catch {
      setError('Não consegui copiar o endereço.');
    }
  };

  return (
    <dialog ref={dialog} className="link-dialog" aria-label={`Abrir ${host}`} onClose={onClose}>
      <p>
        Abrir <strong>{host}</strong> no navegador?
      </p>
      <p className="link-dialog-url">{url}</p>
      {claimed && (
        <p className="link-dialog-warning" role="alert">
          Atenção: o texto do link diz {claimed}, mas ele abre {host}.
        </p>
      )}
      <p className="muted small">O site abre fora do BURO, no seu navegador, usando a sua internet.</p>
      {error && (
        <p className="error-text small" role="alert">
          {error}
        </p>
      )}
      <div className="link-dialog-actions">
        <button type="button" className="ghost-btn small" onClick={onClose}>
          Cancelar
        </button>
        <button type="button" className="ghost-btn small" onClick={() => void copy()}>
          {copied ? 'Copiado' : 'Copiar endereço'}
        </button>
        <button type="button" className="primary-btn small" disabled={opening} onClick={() => void open()}>
          Abrir no navegador
        </button>
      </div>
    </dialog>
  );
}

/**
 * A link written by a model or found on a page. A click only asks: the
 * person sees the site first, and the backend checks the address again
 * before opening it in their browser. Not an `<a href>`: that could navigate
 * the app's own window. Anything but http and https stays text.
 */
export function ExternalLink({
  url,
  text,
  className = 'md-link',
  children,
}: {
  url: string | undefined;
  /** What the link says, as plain text (to notice one that names another site). */
  text: string;
  className?: string;
  children: ReactNode;
}) {
  const [asking, setAsking] = useState(false);
  const host = webHost(url);
  if (!url || !host) {
    return (
      <span className={className} title={url || undefined}>
        {children}
      </span>
    );
  }
  return (
    <>
      <span
        role="link"
        tabIndex={0}
        className={`${className} opens`}
        title={url}
        onClick={() => setAsking(true)}
        onKeyDown={(e) => {
          if (e.key !== 'Enter') return;
          e.preventDefault();
          setAsking(true);
        }}
      >
        {children}
      </span>
      {asking &&
        createPortal(
          <OpenLinkDialog url={url} host={host} text={text} onClose={() => setAsking(false)} />,
          document.body,
        )}
    </>
  );
}
