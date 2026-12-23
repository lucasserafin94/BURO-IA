import { useEffect, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import type { ApiDeleteAsk } from '@buro/shared-types';
import { api, API_DELETE_ASKS_EVENT, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { formatBytes } from '../lib/format';

/** Another program asked to delete a model through the local API: nothing happens without a yes here. */
export function ApiDeleteCard() {
  const qc = useQueryClient();
  const [asks, setAsks] = useState<ApiDeleteAsk[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let disposed = false;
    let heard = false;
    let unlisten: (() => void) | undefined;
    void listen<ApiDeleteAsk[]>(API_DELETE_ASKS_EVENT, (e) => {
      heard = true;
      setAsks(e.payload);
      setError(null);
      // Also announced once the model is gone.
      void qc.invalidateQueries({ queryKey: qk.installed });
    }).then((fn) => {
      if (disposed) {
        fn();
        return;
      }
      unlisten = fn;
      // Requests made before this window was listening.
      void api.listApiDeleteAsks().then(
        (open) => !disposed && !heard && setAsks(open),
        () => undefined,
      );
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc]);

  const ask = asks[0];
  if (!ask) return null;
  const answer = (allow: boolean) => {
    void api.answerApiDelete(ask.id, allow).then(
      () => setAsks((open) => open.filter((a) => a.id !== ask.id)),
      (e: unknown) => setError(errorMessage(e)),
    );
  };
  return (
    // A new card per request: the focus goes back to "Não apagar".
    <div key={ask.id} className="modal-backdrop api-delete">
      <div className="empty-card" role="alertdialog" aria-modal="true" aria-labelledby="api-delete-title">
        <h3 id="api-delete-title">Apagar um modelo?</h3>
        <p>
          Outro programa pediu, pelo servidor local, para apagar <strong>{ask.model}</strong>
          {ask.size > 0 ? ` (${formatBytes(ask.size)})` : ''} deste computador. Para usar esse modelo de novo, será
          preciso baixar outra vez.
        </p>
        <p className="muted small">Se você não pediu isso, recuse. Sem resposta em 2 minutos, nada é apagado.</p>
        {error && <div className="error-text">{error}</div>}
        <div className="splash-actions">
          <button type="button" className="primary-btn" autoFocus onClick={() => answer(false)}>
            Não apagar
          </button>
          <button type="button" className="ghost-btn" onClick={() => answer(true)}>
            Apagar modelo
          </button>
        </div>
      </div>
    </div>
  );
}
