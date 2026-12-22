import { Component, type ReactNode } from 'react';
import { errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

interface Props {
  /** Which part of the window this is, for the log. */
  name: string;
  /** Shows the part again by itself when this changes (another conversation, a new version of the message). */
  resetKey?: unknown;
  fallback?: (retry: () => void) => ReactNode;
  children: ReactNode;
}

/** A part of the window that fails to draw shows a notice in its place; the rest keeps working. */
export class ErrorBoundary extends Component<Props, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override componentDidCatch(error: unknown) {
    // Only where and what kind: the text of an error may quote the conversation.
    console.error('BURO: falha ao mostrar', this.props.name, error instanceof Error ? error.name : typeof error);
  }

  override componentDidUpdate(before: Props) {
    if (this.state.failed && before.resetKey !== this.props.resetKey) this.retry();
  }

  retry = () => this.setState({ failed: false });

  override render() {
    if (!this.state.failed) return this.props.children;
    if (this.props.fallback) return this.props.fallback(this.retry);
    return (
      <div className="empty-card part-error" role="alert">
        <p>Não consegui mostrar esta parte.</p>
        <button type="button" className="ghost-btn small" onClick={this.retry}>
          Tentar de novo
        </button>
      </div>
    );
  }
}

/** Something that did not load: says so (never "vazio"), and tries again. */
export function LoadError({
  text,
  error,
  retrying = false,
  onRetry,
}: {
  text: string;
  error: unknown;
  retrying?: boolean;
  onRetry: () => void;
}) {
  return (
    <div className="empty-card load-error" role="alert">
      <p>
        <Icon name="alert" size={16} /> {text}
      </p>
      <p className="muted small">{errorMessage(error)}</p>
      <button type="button" className="ghost-btn small" onClick={onRetry} disabled={retrying}>
        {retrying ? 'Tentando…' : 'Tentar de novo'}
      </button>
    </div>
  );
}
