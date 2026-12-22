import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { AuditEntry } from '@buro/shared-types';
import { AgentSettings, AudioSettings, auditTarget } from './SettingsExtra';

const mocked = vi.mocked(invoke);

describe('auditTarget', () => {
  it('never shows the text the agent typed in a page', () => {
    expect(auditTarget('BrowserInput', '[5] ← "MinhaSenha#2026"')).toBe('campo [5]');
    expect(auditTarget('BrowserInput', 'elemento [3]')).toBe('elemento [3]');
    expect(auditTarget('FilesystemWrite', 'C:\\a ← b.txt')).toBe('C:\\a ← b.txt');
    expect(auditTarget('ShellExecute', null)).toBe('');
  });
});

describe('AgentSettings', () => {
  it('lists clicks and typing in sites, approved by the mode, without the typed text', async () => {
    const entry: AuditEntry = {
      id: 1,
      at: '2026-11-03T10:00:00Z',
      actor: 'agent',
      action: 'BrowserInput',
      target: '[5] ← "MinhaSenha#2026"',
      decision: 'approved_by_mode',
      details: null,
    };
    mocked.mockImplementation(async (cmd: string) => (cmd === 'list_audit_log' ? [entry] : null));
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AgentSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('Clicar/digitar em site')).toBeInTheDocument();
    expect(screen.getByText('autorizado pelo modo')).toBeInTheDocument();
    expect(screen.getByText('campo [5]')).toBeInTheDocument();
    expect(screen.queryByText(/MinhaSenha/)).toBeNull();
  });

  it('names opening programs and simulated input in Portuguese', async () => {
    const entry = (id: number, action: string, target: string): AuditEntry => ({
      id,
      at: '2026-11-07T10:00:00Z',
      actor: 'agent',
      action,
      target,
      decision: 'approved_by_user',
      details: null,
    });
    mocked.mockImplementation(async (cmd: string) =>
      cmd === 'list_audit_log'
        ? [
            entry(1, 'AppLaunch', 'Spotify'),
            entry(2, 'InputSimulation', 'SendKeys'),
            entry(3, 'HiddenCommand', 'cscript x.vbs'),
            entry(4, 'ShellRead', 'git status'),
          ]
        : null,
    );
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AgentSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('Abrir programa')).toBeInTheDocument();
    expect(screen.getByText('Simular teclado/mouse')).toBeInTheDocument();
    expect(screen.getByText('Script ou comando oculto')).toBeInTheDocument();
    expect(screen.getByText('Consulta no terminal (só leitura)')).toBeInTheDocument();
  });

  it('names the clipboard, screen and window actions in Portuguese', async () => {
    const entry = (id: number, action: string, target: string): AuditEntry => ({
      id,
      at: '2026-11-08T10:00:00Z',
      actor: 'agent',
      action,
      target,
      decision: 'approved_by_user',
      details: null,
    });
    mocked.mockImplementation(async (cmd: string) =>
      cmd === 'list_audit_log'
        ? [
            entry(1, 'ClipboardRead', 'área de transferência'),
            entry(2, 'ClipboardWrite', '12 caracteres'),
            entry(3, 'ScreenCapture', 'tela inteira'),
            entry(4, 'WindowList', 'janelas abertas'),
            entry(5, 'WindowControl', '"Sem título - Bloco de Notas" (notepad.exe)'),
            entry(6, 'WindowClose', '"Relatório - Word" (WINWORD.EXE)'),
          ]
        : null,
    );
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AgentSettings />
      </QueryClientProvider>,
    );
    for (const label of [
      'Ler área de transferência',
      'Copiar para a área de transferência',
      'Capturar a tela',
      'Ver janelas abertas',
      'Mover/minimizar janela',
      'Fechar janela',
    ]) {
      expect(await screen.findByText(label)).toBeInTheDocument();
    }
  });
});

describe('AudioSettings', () => {
  it('saves the spoken language and the model name fix', async () => {
    let saved: Record<string, unknown> = { speakMode: 'system', speechLanguage: 'pt', speechFixNames: false };
    mocked.mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'get_settings') return saved;
      if (cmd === 'patch_settings') {
        saved = { ...saved, ...(args as { patch: Record<string, unknown> }).patch };
        return saved;
      }
      return null;
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AudioSettings />
      </QueryClientProvider>,
    );
    const language = await screen.findByLabelText('Idioma da fala');
    expect(language).toHaveValue('pt');
    await userEvent.selectOptions(language, 'en');
    await waitFor(() => expect(saved.speechLanguage).toBe('en'));
    const fix = screen.getByLabelText('Corrigir nomes técnicos com o modelo');
    expect(fix).not.toBeChecked();
    await userEvent.click(fix);
    await waitFor(() => expect(saved.speechFixNames).toBe(true));
    expect(saved.speechLanguage).toBe('en');
    mocked.mockReset();
  });
});
