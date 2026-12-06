import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { App } from './App';
import { VoicePill } from './components/VoicePill';
import './styles.css';

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // Local IPC is cheap and the data only changes through our own actions.
      staleTime: 10_000,
      retry: 1,
      refetchOnWindowFocus: false,
    },
  },
});

const root = document.getElementById('root');
if (root) {
  createRoot(root).render(
    <StrictMode>
      <QueryClientProvider client={queryClient}>
        {window.location.hash === '#voice' ? <VoicePill /> : <App />}
      </QueryClientProvider>
    </StrictMode>,
  );
}
