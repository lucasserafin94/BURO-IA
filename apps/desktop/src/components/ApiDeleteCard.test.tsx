import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
const events = vi.hoisted(() => new Map<string, (e: { payload: unknown }) => void>());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, on: (e: { payload: unknown }) => void) => {
    events.set(name, on);
    return () => events.delete(name);
  }),
}));

import { invoke } from '@tauri-apps/api/core';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiDeleteCard } from './ApiDeleteCard';

const ask = { id: 'p1', model: 'gemma3-12b/q4_k_m', size: 7_300_000_000 };
const EVENT = 'buro://api-delete-asks';

function show() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ApiDeleteCard />
    </QueryClientProvider>,
  );
}

describe('a program asks to delete a model', () => {
  let open: unknown[] = [];
  beforeEach(() => {
    open = [];
    vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'list_api_delete_asks' ? open : true));
  });
  afterEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it('shows what would be deleted and sends only what the person chose', async () => {
    show();
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('list_api_delete_asks'));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    act(() => events.get(EVENT)?.({ payload: [ask] }));
    expect(screen.getByText('gemma3-12b/q4_k_m')).toBeInTheDocument();
    expect(screen.getByText(/7,3 GB/)).toBeInTheDocument();
    // Enter on the card that just appeared deletes nothing.
    expect(screen.getByRole('button', { name: 'Não apagar' })).toHaveFocus();
    await userEvent.click(screen.getByRole('button', { name: 'Apagar modelo' }));
    expect(invoke).toHaveBeenLastCalledWith('answer_api_delete', { id: 'p1', allow: true });
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
  });

  it('finds a request made before the window was listening', async () => {
    open = [ask];
    show();
    await userEvent.click(await screen.findByRole('button', { name: 'Não apagar' }));
    expect(invoke).toHaveBeenLastCalledWith('answer_api_delete', { id: 'p1', allow: false });
  });

  it('puts the focus back on the refusal for the next request', async () => {
    open = [ask, { ...ask, id: 'p2', model: 'qwen3-8b/q4_k_m' }];
    show();
    await userEvent.click(await screen.findByRole('button', { name: 'Apagar modelo' }));
    expect(await screen.findByText('qwen3-8b/q4_k_m')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Não apagar' })).toHaveFocus();
  });

  it('goes away when the request ends by itself', async () => {
    open = [ask];
    show();
    await screen.findByRole('alertdialog');
    act(() => events.get(EVENT)?.({ payload: [] }));
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });
});
