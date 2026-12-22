import { describe, expect, it, vi } from 'vitest';
import { act, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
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
import { onlineManager, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { createQueryClient } from './queryClient';
import { qk } from './chat';
import { useSettingsEvents, useSettingsPatch } from './settings';

const setup = () => {
  const client = createQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
};

describe('settings', () => {
  it('sends only what changed, one at a time, and shows it only when confirmed', async () => {
    const { client, wrapper } = setup();
    client.setQueryData(qk.settings, { internet: 'off', agentPermissions: 'ask' });
    const answers: ((v: unknown) => void)[] = [];
    vi.mocked(invoke).mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    const { result } = renderHook(() => useSettingsPatch(), { wrapper });
    act(() => {
      result.current.mutate({ internet: 'full' });
      result.current.mutate({ agentPermissions: 'allowEdits' });
    });
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
    expect(invoke).toHaveBeenCalledWith('patch_settings', { patch: { internet: 'full' } });
    // Nothing looser on screen while the computer has not answered.
    expect(client.getQueryData(qk.settings)).toEqual({ internet: 'off', agentPermissions: 'ask' });
    await act(async () => answers[0]?.({ internet: 'full', agentPermissions: 'ask' }));
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(client.getQueryData(qk.settings)).toEqual({ internet: 'full', agentPermissions: 'ask' });
    expect(invoke).toHaveBeenLastCalledWith('patch_settings', { patch: { agentPermissions: 'allowEdits' } });
    await act(async () => answers[1]?.({ internet: 'full', agentPermissions: 'allowEdits' }));
    await waitFor(() =>
      expect(client.getQueryData(qk.settings)).toEqual({ internet: 'full', agentPermissions: 'allowEdits' }),
    );
    vi.mocked(invoke).mockReset();
  });

  it('a change made elsewhere reaches the screen', async () => {
    const { client, wrapper } = setup();
    client.setQueryData(qk.settings, { chatModel: 'x' });
    renderHook(() => useSettingsEvents(), { wrapper });
    await waitFor(() => expect(events.has('buro://settings-changed')).toBe(true));
    act(() => events.get('buro://settings-changed')?.({ payload: { chatModel: null } }));
    await waitFor(() => expect(client.getQueryData(qk.settings)).toEqual({ chatModel: null }));
  });

  it('an answer that arrives after a newer change does not bring the old value back', async () => {
    const { client, wrapper } = setup();
    client.setQueryData(qk.settings, { internet: 'off', agentPermissions: 'allowAll' });
    let answer: (v: unknown) => void = () => {};
    const now = { internet: 'full', agentPermissions: 'ask' };
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === 'patch_settings' ? new Promise((resolve) => (answer = resolve)) : Promise.resolve(now),
    );
    const { result } = renderHook(
      () => {
        useSettingsEvents();
        return useSettingsPatch();
      },
      { wrapper },
    );
    await waitFor(() => expect(events.has('buro://settings-changed')).toBe(true));
    act(() => result.current.mutate({ internet: 'full' }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('patch_settings', { patch: { internet: 'full' } }));
    // The phone tightened the agent right after this change was saved.
    act(() => events.get('buro://settings-changed')?.({ payload: now }));
    await act(async () => answer({ internet: 'full', agentPermissions: 'allowAll' }));
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(client.getQueryData(qk.settings)).toEqual(now);
    vi.mocked(invoke).mockReset();
  });

  it('works without internet: the other side is this computer', async () => {
    const { wrapper } = setup();
    vi.mocked(invoke).mockResolvedValue({ internet: 'off' });
    onlineManager.setOnline(false);
    const { result } = renderHook(
      () => ({ read: useQuery({ queryKey: ['x'], queryFn: () => invoke('x') }), save: useSettingsPatch() }),
      { wrapper },
    );
    await waitFor(() => expect(result.current.read.isSuccess).toBe(true));
    act(() => result.current.save.mutate({ internet: 'off' }));
    await waitFor(() => expect(result.current.save.isSuccess).toBe(true));
    onlineManager.setOnline(true);
    vi.mocked(invoke).mockReset();
  });
});
