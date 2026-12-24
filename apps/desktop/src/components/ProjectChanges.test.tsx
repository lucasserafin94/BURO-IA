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
import { DiscardedChanges, ProjectChanges } from './ProjectMenu';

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

describe('files of answers no longer in the conversation', () => {
  const change = (messageId: string, over: Partial<AnswerChanges> = {}): AnswerChanges => ({
    messageId,
    files: [`${messageId}.txt`],
    undone: false,
    kept: [],
    ...over,
  });

  it('are listed newest first, without the ones on screen, undone or empty', async () => {
    changes = [
      change('novo'),
      change('na-tela'),
      change('desfeito', { undone: true }),
      change('vazio', { files: [] }),
      change('antigo'),
    ];
    render(
      <QueryClientProvider client={new QueryClient()}>
        <DiscardedChanges conversationId="c" answers={['na-tela', '']} busy={false} />
      </QueryClientProvider>,
    );
    const lines = await screen.findAllByText(/Mudanças de uma resposta descartada/);
    expect(lines.map((l) => l.textContent)).toEqual([
      'Mudanças de uma resposta descartada: novo.txt',
      'Mudanças de uma resposta descartada: antigo.txt',
    ]);
    expect(screen.getAllByRole('button', { name: 'Desfazer' })).toHaveLength(2);
  });

  it('of another version are not called discarded', async () => {
    changes = [change('guardada'), change('antiga')];
    render(
      <QueryClientProvider client={new QueryClient()}>
        <DiscardedChanges conversationId="c" answers={[]} archived={['guardada']} busy={false} />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('Mudanças de outra versão da resposta: guardada.txt')).toBeInTheDocument();
    expect(screen.getByText('Mudanças de uma resposta descartada: antiga.txt')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: 'Desfazer' })).toHaveLength(2);
  });

  it('take no room when there is nothing to put back', async () => {
    changes = [change('na-tela')];
    const client = new QueryClient();
    const { container } = render(
      <QueryClientProvider client={client}>
        <DiscardedChanges conversationId="c" answers={['na-tela']} busy={false} />
      </QueryClientProvider>,
    );
    await vi.waitFor(() => expect(client.getQueryData(['project-changes', 'c'])).toEqual(changes));
    expect(container).toBeEmptyDOMElement();
  });
});
