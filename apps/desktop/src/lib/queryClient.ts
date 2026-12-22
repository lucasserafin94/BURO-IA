import { QueryClient } from '@tanstack/react-query';

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        // Local IPC is cheap and the data only changes through our own actions.
        staleTime: 10_000,
        retry: 1,
        refetchOnWindowFocus: false,
        // The other side is this computer: without internet everything still
        // answers (by default the library waits for the network to come back).
        networkMode: 'always',
      },
      mutations: { networkMode: 'always' },
    },
  });
}
