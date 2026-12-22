import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { AnswerChanges } from '@buro/shared-types';

let changes: AnswerChanges[] = [];
const invoke = vi.fn(async (cmd: string) => {
  if (cmd === 'undo_project_changes') {
    changes = changes.map((c) => ({ ...c, undone: true, kept: ['C:\\Users\\x\\b.txt'] }));
    return ['C:\\Users\\x\\a.txt'];
  }
  return cmd === 'list_project_changes' ? changes : [];
});
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string) => invoke(cmd),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ProjectChanges } from './ProjectMenu';

beforeEach(() => {
  changes = [{ messageId: 'm1', files: ['C:\\Users\\x\\a.txt', 'C:\\Users\\x\\b.txt'], undone: false, kept: [] }];
});

describe('files an answer changed', () => {
  it('can be put back, and says which one was left as it is', async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ProjectChanges conversationId="c" messageId="m1" />
      </QueryClientProvider>,
    );
    expect(await screen.findByText(/2 arquivo\(s\) alterado\(s\)/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Desfazer' }));
    expect(await screen.findByText('Mudanças desfeitas: C:\\Users\\x\\a.txt')).toBeInTheDocument();
    expect(screen.getByText(/Não desfeito, porque mudou depois da resposta: .*b\.txt/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Desfazer' })).toBeNull();
  });
});
