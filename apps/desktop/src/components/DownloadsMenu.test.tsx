import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(() => Promise.resolve(null)),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import type { DownloadState } from '@buro/shared-types';
import { DownloadsMenu, overallPercent } from './DownloadsMenu';
import { useDownloads } from '../store/ui';

const dl = (over: Partial<DownloadState>): DownloadState => ({
  id: 'a',
  modelRef: 'llamacpp:qwen3:8b',
  modelId: 'Qwen3 8B',
  status: 'downloading',
  phase: 'downloading',
  totalBytes: 1000,
  completedBytes: 250,
  bytesPerSecond: 100,
  etaSeconds: 8,
  attempts: 1,
  error: null,
  startedAt: '2026-11-01T10:00:00Z',
  updatedAt: '2026-11-01T10:00:02Z',
  ...over,
});

describe('DownloadsMenu', () => {
  it('sums progress by bytes', () => {
    expect(overallPercent([])).toBe(0);
    expect(overallPercent([dl({}), dl({ id: 'b', totalBytes: 3000, completedBytes: 3000 })])).toBe(81);
  });

  it('lists active and finished downloads when opened', async () => {
    useDownloads.getState().setAll([
      dl({}),
      dl({
        id: 'b',
        modelId: 'Whisper Small',
        status: 'failed',
        error: 'sem espaço',
        startedAt: '2026-11-01T09:00:00Z',
      }),
    ]);
    render(<DownloadsMenu />);
    await userEvent.click(screen.getByRole('button', { name: /Downloads: 1 em andamento \(25%\)/ }));
    expect(screen.getByText('Qwen3 8B')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Cancelar download de Qwen3 8B' })).toBeInTheDocument();
    expect(screen.getByText('Falhou')).toBeInTheDocument();
    expect(screen.getByText('sem espaço')).toBeInTheDocument();
  });

  it('says why no byte arrives: checking the partial file, waiting after a drop', async () => {
    useDownloads.getState().setAll([
      dl({
        status: 'verifying',
        phase: 'verifying partial',
        completedBytes: 420,
        bytesPerSecond: 0,
        etaSeconds: null,
      }),
      dl({ id: 'b', modelId: 'Outro', phase: 'retrying', bytesPerSecond: 0, etaSeconds: null }),
    ]);
    render(<DownloadsMenu />);
    await userEvent.click(screen.getByRole('button', { name: /Downloads: 2 em andamento/ }));
    expect(screen.getByText('Conferindo o que já foi baixado… 42%')).toBeInTheDocument();
    expect(screen.getByText('A conexão caiu. Tentando de novo em instantes…')).toBeInTheDocument();
  });

  it('says when nothing is downloading', async () => {
    useDownloads.getState().setAll([]);
    render(<DownloadsMenu />);
    await userEvent.click(screen.getByRole('button', { name: 'Downloads' }));
    expect(screen.getByText('Nenhum download agora.')).toBeInTheDocument();
  });
});
