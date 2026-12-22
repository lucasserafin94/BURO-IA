import { useEffect } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import type { AppSettings } from '@buro/shared-types';
import { api, SETTINGS_EVENT } from './ipc';
import { qk } from './chat';

/**
 * Saves a change to the settings, naming only what changed. What is on screen
 * changes only after the computer confirms it, so a permission or the internet
 * never looks different from what is in force; the screen shows `error`.
 */
export function useSettingsPatch(onSaved?: () => void) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.patchSettings,
    // One at a time: the answers arrive in the order of the clicks.
    scope: { id: 'settings' },
    onSuccess: (s) => {
      qc.setQueryData<AppSettings>(qk.settings, s);
      onSaved?.();
    },
    // Whatever was refused, show what is really saved.
    onError: () => void qc.invalidateQueries({ queryKey: qk.settings }),
  });
}

/** Changes made elsewhere (a card, a removed model, the phone) reach the screen at once. */
export function useSettingsEvents() {
  const qc = useQueryClient();
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<AppSettings>(SETTINGS_EVENT, (e) => {
      // A read that started before this change would bring the old value back.
      void qc.cancelQueries({ queryKey: qk.settings });
      qc.setQueryData<AppSettings>(qk.settings, e.payload);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc]);
}
