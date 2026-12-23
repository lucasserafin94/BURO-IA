import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { QueryClientProvider } from '@tanstack/react-query';
import { App } from './App';
import { ErrorBoundary } from './components/ErrorBoundary';
import { VoicePill } from './components/VoicePill';
import { createQueryClient } from './lib/queryClient';
import './styles.css';

const queryClient = createQueryClient();

const root = document.getElementById('root');
if (root) {
  createRoot(root, {
    // The boundary logs where it failed; the default would also log the
    // error's text, which may quote the conversation.
    onCaughtError: (error) => {
      if (import.meta.env.DEV) console.error(error);
    },
  }).render(
    <StrictMode>
      <ErrorBoundary
        name="App"
        fallback={(retry) => (
          <div className="splash" role="alert">
            <p className="error-text" role="alert">
              Algo falhou nesta janela. Suas conversas continuam guardadas.
            </p>
            <div className="splash-actions">
              <button type="button" className="ghost-btn" onClick={retry}>
                Tentar de novo
              </button>
              <button type="button" className="ghost-btn" onClick={() => window.location.reload()}>
                Recarregar a janela
              </button>
            </div>
          </div>
        )}
      >
        <QueryClientProvider client={queryClient}>
          {window.location.hash === '#voice' ? <VoicePill /> : <App />}
        </QueryClientProvider>
      </ErrorBoundary>
    </StrictMode>,
  );
}
