import { useEffect } from 'react';
import { useQuery } from '@tanstack/react-query';
import { api } from '../lib/ipc';
import { qk } from '../lib/chat';
import { chatResultLabel, useUi } from '../store/ui';
import { Icon } from './Icon';

export function ChatCompletionNotice() {
  const notice = useUi((s) => s.chatNotice);
  const dismiss = useUi((s) => s.dismissChatNotice);
  const { data: conversations } = useQuery({
    queryKey: qk.conversations(),
    queryFn: () => api.listConversations(),
    enabled: !!notice,
  });

  useEffect(() => {
    if (!notice) return;
    const timeout = window.setTimeout(() => dismiss(notice), 9000);
    return () => window.clearTimeout(timeout);
  }, [notice, dismiss]);

  if (!notice) return null;
  const title = conversations?.find((c) => c.id === notice.conversationId)?.title ?? 'Outra conversa';
  return (
    <div className="update-banner chat-completion-notice">
      <Icon name={notice.result === 'complete' ? 'check' : 'alert'} size={16} />
      <span role="status">
        {chatResultLabel[notice.result]} em <strong>{title}</strong>.
      </span>
      <button
        type="button"
        className="primary-btn small"
        onClick={() => {
          const ui = useUi.getState();
          ui.setActiveConversation(notice.conversationId);
          ui.closeSettings();
        }}
      >
        Abrir conversa
      </button>
      <button type="button" className="icon-btn tiny" aria-label="Dispensar aviso" onClick={() => dismiss(notice)}>
        <Icon name="x" size={14} />
      </button>
    </div>
  );
}
