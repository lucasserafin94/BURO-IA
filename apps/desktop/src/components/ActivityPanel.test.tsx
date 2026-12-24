import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => []),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ActivityPanel, stepKind } from './ActivityPanel';
import { useChat, useUi } from '../store/ui';

describe('ActivityPanel', () => {
  it('shows each action live with its result', () => {
    useUi.setState({ activeConversationId: 'c1' });
    useChat.getState().started('c1', 'a1', 'qwen3', 'llamaCpp');
    useChat.getState().agent('c1', {
      kind: 'stepStarted',
      stepId: 's1',
      tool: 'fs_list',
      summary: 'Listando C:\\Users\\x\\Documentos',
    });
    useChat.getState().agent('c1', {
      kind: 'stepCompleted',
      stepId: 's1',
      ok: true,
      summary: '3 itens em C:\\Users\\x\\Documentos',
      detail: 'arquivo: a.txt\npasta: fotos',
      images: [],
    });
    useChat.getState().agent('c1', {
      kind: 'stepStarted',
      stepId: 's2',
      tool: 'shell_run',
      summary: 'Executar no terminal: ipconfig',
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ActivityPanel />
      </QueryClientProvider>,
    );
    expect(screen.getByText('Pasta')).toBeInTheDocument();
    expect(screen.getByText(/arquivo: a.txt/)).toBeInTheDocument();
    expect(screen.getByText('Terminal')).toBeInTheDocument();
    expect(screen.getByText('Executar no terminal: ipconfig')).toBeInTheDocument();
    expect(screen.getByText(/em andamento/)).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('Trabalhando · 2 ações');
    useChat.getState().end('c1');
  });

  it('shows the work of a conversation in the background, with a way to open it', async () => {
    useUi.setState({ activeConversationId: 'y' });
    useChat.getState().started('x', 'a2', 'qwen3', 'llamaCpp');
    useChat.getState().agent('x', {
      kind: 'stepStarted',
      stepId: 's1',
      tool: 'fs_write',
      summary: 'Criar C:\\Users\\x\\nota.txt',
    });
    useUi.getState().showActivity('x');
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ActivityPanel />
      </QueryClientProvider>,
    );
    expect(screen.getByText('Criar C:\\Users\\x\\nota.txt')).toBeInTheDocument();
    expect(screen.getByText(/Em outra conversa/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Abrir conversa' }));
    expect(useUi.getState().activeConversationId).toBe('x');
    useChat.getState().end('x');
    useUi.getState().setActivityOpen(false);
  });

  it('names the kind of work of each tool', () => {
    expect(stepKind('shell_run').label).toBe('Terminal');
    expect(stepKind('project_check').label).toBe('Verificação');
    expect(stepKind('app_install').label).toBe('Programa');
    expect(stepKind('fs_delete').label).toBe('Apagar');
    expect(stepKind('fs_move').label).toBe('Arquivo');
    expect(stepKind('fs_copy').label).toBe('Arquivo');
    expect(stepKind('fs_mkdir').label).toBe('Pasta');
    expect(stepKind('fs_grep').label).toBe('Pasta');
    expect(stepKind('browser_open').label).toBe('Navegador');
    expect(stepKind('mcp_x').label).toBe('Ferramenta');
    expect(stepKind('skill_read').label).toBe('Skill');
    expect(stepKind('chat_read').label).toBe('Conversas');
    expect(stepKind('explore').label).toBe('Exploração');
  });
});
