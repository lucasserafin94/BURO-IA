import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { AuditEntry } from '@buro/shared-types';
import { AgentSettings, auditTarget } from './SettingsExtra';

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
  });
});
