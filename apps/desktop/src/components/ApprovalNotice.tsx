import { useQuery } from '@tanstack/react-query';
import { api } from '../lib/ipc';
import { qk } from '../lib/chat';
import { useChat, useUi } from '../store/ui';
import { Icon } from './Icon';

/**
 * A request for authorization that is not on screen: in another
 * conversation (a scheduled task, WhatsApp, the phone) or under the
 * settings. Without it the request goes unseen and is denied by itself
 * after 10 minutes.
 */
export function ApprovalNotice() {
  const activeId = useUi((s) => s.activeConversationId);
  const settingsOpen = useUi((s) => s.settingsOpen);
  const setActive = useUi((s) => s.setActiveConversation);
  const closeSettings = useUi((s) => s.closeSettings);
  const pendingId = useChat(
    (s) => Object.entries(s.streams).find(([id, st]) => st.approval && (id !== activeId || settingsOpen))?.[0] ?? null,
  );
  const conversations = useQuery({
    queryKey: qk.conversations(''),
    queryFn: () => api.listConversations(),
    enabled: !!pendingId,
  });
  if (!pendingId) return null;
  const title = conversations.data?.find((c) => c.id === pendingId)?.title;
  return (
    <div className="update-banner approval-notice" role="alert">
      <Icon name="alert" size={14} />
      <span>
        Um pedido de autorização espera você
        {title ? (
          <>
            {' '}
            em <strong>{title}</strong>
          </>
        ) : (
          ''
        )}
        .
      </span>
      <button
        type="button"
        className="primary-btn small"
        onClick={() => {
          setActive(pendingId);
          closeSettings();
        }}
      >
        Ver pedido
      </button>
    </div>
  );
}
