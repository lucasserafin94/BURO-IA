import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { TaskView } from '@buro/shared-types';
import { TasksSettings } from './TasksSettings';

const task = (title: string, over: Partial<TaskView>): TaskView => ({
  id: title,
  title,
  body: 'resuma as notícias',
  kind: 'prompt',
  schedule: { kind: 'once' },
  nextRun: null,
  enabled: false,
  conversationId: null,
  createdAt: '2026-01-01T00:00:00Z',
  lastRun: '2026-01-02T00:00:00Z',
  lastStatus: 'ok',
  runCount: 1,
  when: 'uma vez',
  watching: false,
  folderMissing: false,
  ...over,
});

async function show(tasks: TaskView[]) {
  const { invoke } = await import('@tauri-apps/api/core');
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'list_tasks' ? tasks : null));
  render(
    <QueryClientProvider client={new QueryClient()}>
      <TasksSettings />
    </QueryClientProvider>,
  );
  return vi.mocked(invoke);
}

describe('TasksSettings', () => {
  it('says a run was cut by closing BURO, and Rodar agora repeats it', async () => {
    const invoke = await show([task('Notícias', { lastStatus: 'interrompida' })]);
    expect(await screen.findByText(/interrompida: o BURO fechou antes de terminar/)).toBeInTheDocument();
    expect(screen.queryByText(/concluída/)).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Rodar agora' }));
    expect(invoke.mock.calls.some(([cmd]) => cmd === 'run_task_now')).toBe(true);
  });

  it('says when a task waits for a file, and when its folder is gone', async () => {
    const folder = {
      enabled: true,
      watching: true,
      nextRun: '2026-01-03T00:00:00Z',
      when: 'quando chegar um PDF em C:\\Entrada',
    };
    await show([task('a', folder), task('b', { ...folder, folderMissing: true })]);
    expect(await screen.findByText(/próxima: quando chegar um arquivo/)).toBeInTheDocument();
    expect(screen.getByText(/não encontro a pasta agora/)).toBeInTheDocument();
  });

  it('tells waiting, running, cancelled, paused and done apart', async () => {
    await show([
      task('a', { enabled: true, lastStatus: 'na fila' }),
      task('b', { enabled: true, lastStatus: 'executando' }),
      task('c', { lastStatus: 'cancelada', schedule: { kind: 'daily', hour: 8, minute: 0 } }),
      task('d', { lastStatus: 'ok' }),
    ]);
    expect(await screen.findByText(/na fila: espera a conversa ou o modelo/)).toBeInTheDocument();
    expect(screen.getByText(/rodando agora/)).toBeInTheDocument();
    expect(screen.getByText(/próxima: pausada.*a última foi cancelada/)).toBeInTheDocument();
    expect(screen.getByText(/próxima: concluída/)).toBeInTheDocument();
  });
});
