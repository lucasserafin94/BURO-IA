import { useEffect } from 'react';
import { useQueryClient, type QueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import { api, CONVERSATION_DELETED_EVENT } from './ipc';
import { removeOrphanCanvases, useCanvas } from './canvas';
import { qk } from './chat';
import { useDrafts } from '../store/drafts';
import { useChat, useUi } from '../store/ui';

/** A conversation was deleted: what this window keeps about it goes too (the draft and the Canvas are also on disk). */
export function forgetConversation(qc: QueryClient, id: string) {
  for (const f of useDrafts.getState().discard(id)) void api.removeAttachment(f.id);
  useCanvas.getState().discard(id);
  // An answer under way, with a permission card nobody can answer any more.
  useChat.getState().clearError(id);
  const ui = useUi.getState();
  if (ui.activeConversationId === id) ui.setActiveConversation(null);
  ui.clearChatResult(id);
  ui.rememberConversationModel(id, null);
  qc.removeQueries({ queryKey: qk.messages(id) });
}

/** Conversations deleted from a paired phone, and what earlier deletions left in this window. */
export function useConversationEvents() {
  const qc = useQueryClient();
  useEffect(() => {
    void removeOrphanCanvases(async () => {
      try {
        // On another data folder the list has none of the conversations these texts are from.
        if ((await api.getAppInfo()).customDataDir) return null;
        return (await api.listConversations()).map((c) => c.id);
      } catch {
        return null;
      }
    });
  }, []);
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<string>(CONVERSATION_DELETED_EVENT, (e) => {
      forgetConversation(qc, e.payload);
      void qc.invalidateQueries({ queryKey: ['conversations'] });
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
