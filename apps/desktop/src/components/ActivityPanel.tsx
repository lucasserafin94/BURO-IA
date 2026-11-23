import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import type { AgentStep, MessageMeta } from '@buro/shared-types';

type AgentMeta = Extract<MessageMeta, { type: 'agent' }>;
import { api } from '../lib/ipc';
import { qk } from '../lib/chat';
import { useChat, useUi } from '../store/ui';
import { Icon, type IconName } from './Icon';
import { StepImage } from './MessageItem';

/** What kind of work a tool does, for the icon and the label. */
export function stepKind(tool: string): { icon: IconName; label: string } {
  if (tool === 'delegate_local') return { icon: 'chip', label: 'Modelo local' };
  if (tool === 'delegate_review') return { icon: 'check', label: 'Conferência' };
  if (tool === 'shell_run') return { icon: 'chip', label: 'Terminal' };
  if (tool === 'app_search' || tool === 'app_install') return { icon: 'download', label: 'Programa' };
  if (tool === 'fs_delete') return { icon: 'trash', label: 'Apagar' };
  if (tool === 'fs_document') return { icon: 'file', label: 'Documento' };
  if (tool === 'fs_write' || tool === 'fs_edit' || tool === 'fs_move' || tool === 'fs_copy')
    return { icon: 'edit', label: 'Arquivo' };
  if (tool === 'fs_list' || tool === 'fs_search' || tool === 'fs_grep' || tool === 'fs_mkdir')
    return { icon: 'folder', label: 'Pasta' };
  if (tool === 'fs_read') return { icon: 'file', label: 'Arquivo' };
  if (tool.startsWith('browser_')) return { icon: 'globe', label: 'Navegador' };
  if (tool.startsWith('web_')) return { icon: 'globe', label: 'Internet' };
  return { icon: 'bolt', label: 'Ferramenta' };
}

function seconds(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
}

function StepCard({ step, now }: { step: AgentStep; now: number }) {
  const kind = stepKind(step.tool);
  const running = step.ok === undefined;
  const took = running ? (step.startedAt ? now - step.startedAt : null) : (step.ms ?? null);
  return (
    <li className={`activity-step ${running ? 'running' : step.ok ? 'ok' : 'failed'}`}>
      <div className="activity-head">
        <Icon name={kind.icon} size={14} />
        <span className="activity-kind">{kind.label}</span>
        <span className="activity-state">
          {running ? 'em andamento' : step.ok ? 'feito' : 'falhou'}
          {took !== null && ` · ${seconds(took)}`}
        </span>
      </div>
      <div className="activity-summary">{step.summary}</div>
      {step.detail && <pre className="activity-out">{step.detail}</pre>}
      {step.images?.map((id) => (
        <StepImage key={id} id={id} />
      ))}
    </li>
  );
}

/**
 * The agent's work as it happens, beside the chat: which folder it opens,
 * which file it writes, which command it runs and what came back. Like a
 * second screen of the computer, so it is clear whether it is working,
 * waiting or stuck.
 */
export function ActivityPanel() {
  const close = useUi((s) => s.setActivityOpen);
  const activeId = useUi((s) => s.activeConversationId);
  const setActive = useUi((s) => s.setActiveConversation);
  // The conversation that is working, which may not be the one on screen
  // (a scheduled task, WhatsApp, the phone).
  const cid = useUi((s) => s.activityConversationId ?? s.activeConversationId);
  const elsewhere = !!cid && cid !== activeId;
  const conversations = useQuery({
    queryKey: qk.conversations(''),
    queryFn: () => api.listConversations(),
    enabled: elsewhere,
  });
  const title = conversations.data?.find((c) => c.id === cid)?.title;
  const stream = useChat((s) => (cid ? s.streams[cid] : undefined));
  const messages = useQuery({
    queryKey: qk.messages(cid ?? ''),
    queryFn: () => api.getMessages(cid ?? ''),
    enabled: !!cid,
  });
  const last = [...(messages.data ?? [])]
    .reverse()
    .map((m) => m.meta)
    .find((m): m is AgentMeta => m?.type === 'agent');
  const live = !!stream && (stream.steps.length > 0 || stream.assistantId !== null);
  const steps: AgentStep[] = live ? stream.steps : (last?.steps ?? []);
  const [now, setNow] = useState(Date.now());
  const running = live && steps.some((s) => s.ok === undefined);
  useEffect(() => {
    if (!live) return;
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, [live]);
  const list = useRef<HTMLOListElement>(null);
  useEffect(() => {
    list.current?.lastElementChild?.scrollIntoView?.({ block: 'end' });
  }, [steps.length]);

  const status = stream?.approval
    ? 'Esperando sua autorização no chat'
    : running
      ? 'Trabalhando'
      : live
        ? 'Pensando no próximo passo'
        : steps.length > 0
          ? last?.status === 'failed'
            ? 'Terminou com erro'
            : 'Concluído'
          : 'Parado';

  return (
    <aside className="activity-panel" aria-label="Atividade do agente">
      <div className="activity-bar">
        <span className={`activity-dot${live ? ' on' : ''}`} aria-hidden />
        <div>
          <div className="activity-title">Atividade do agente</div>
          <div className="muted small" role="status">
            {status}
            {steps.length > 0 && ` · ${steps.length} ${steps.length === 1 ? 'ação' : 'ações'}`}
          </div>
        </div>
        <button type="button" className="icon-btn" aria-label="Fechar atividade" onClick={() => close(false)}>
          <Icon name="x" size={16} />
        </button>
      </div>
      {elsewhere && (
        <div className="activity-elsewhere small">
          <span>
            Em outra conversa
            {title ? (
              <>
                : <b>{title}</b>
              </>
            ) : (
              ''
            )}
          </span>
          <button type="button" className="ghost-btn small" onClick={() => setActive(cid)}>
            Abrir conversa
          </button>
        </div>
      )}
      {steps.length === 0 ? (
        <div className="activity-empty muted small">
          Quando o agente agir no computador (pastas, arquivos, terminal, programas), cada ação aparece aqui ao vivo,
          com o resultado.
        </div>
      ) : (
        <ol className="activity-list" ref={list}>
          {steps.map((s) => (
            <StepCard key={s.stepId} step={s} now={now} />
          ))}
        </ol>
      )}
    </aside>
  );
}
