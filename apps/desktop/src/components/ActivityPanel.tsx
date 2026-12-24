import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import type { AgentStep, MessageMeta } from '@buro/shared-types';

type AgentMeta = Extract<MessageMeta, { type: 'agent' }>;
import { api } from '../lib/ipc';
import { qk } from '../lib/chat';
import { ACTIVITY_MAX_WIDTH, ACTIVITY_MIN_WIDTH, useChat, useUi } from '../store/ui';
import { Icon, type IconName } from './Icon';
import { StepImage } from './MessageItem';
import { FollowLatest } from './FollowLatest';

/** What kind of work a tool does, for the icon and the label. */
export function stepKind(tool: string): { icon: IconName; label: string } {
  if (tool === 'delegate_local') return { icon: 'chip', label: 'Modelo local' };
  if (tool === 'delegate_review') return { icon: 'check', label: 'Conferência' };
  if (tool === 'project_check') return { icon: 'check', label: 'Verificação' };
  if (tool === 'shell_run') return { icon: 'chip', label: 'Terminal' };
  if (tool === 'app_search' || tool === 'app_install') return { icon: 'download', label: 'Programa' };
  if (tool === 'fs_delete') return { icon: 'trash', label: 'Apagar' };
  if (tool === 'fs_document') return { icon: 'file', label: 'Documento' };
  if (tool === 'fs_write' || tool === 'fs_edit' || tool === 'fs_move' || tool === 'fs_copy')
    return { icon: 'edit', label: 'Arquivo' };
  if (tool === 'fs_list' || tool === 'fs_search' || tool === 'fs_grep' || tool === 'fs_mkdir')
    return { icon: 'folder', label: 'Pasta' };
  if (tool === 'fs_read') return { icon: 'file', label: 'Arquivo' };
  if (tool === 'chat_search' || tool === 'chat_read') return { icon: 'file', label: 'Conversas' };
  if (tool === 'explore') return { icon: 'folder', label: 'Exploração' };
  if (tool === 'skill_read') return { icon: 'file', label: 'Skill' };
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
  const width = useUi((s) => s.activityWidth);
  const resize = useUi((s) => s.setActivityWidth);
  const drag = useRef<{ x: number; width: number } | null>(null);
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
  const status = stream?.approval
    ? 'Esperando sua autorização no chat'
    : running
      ? 'Trabalhando'
      : live
        ? 'Pensando no próximo passo'
        : steps.length > 0
          ? last?.status === 'failed'
            ? 'Terminou com erro'
            : last?.status === 'cancelled'
              ? 'Interrompido'
              : last?.stoppedReason
                ? 'Tarefa pendente'
                : 'Concluído'
          : 'Parado';

  return (
    <aside className="activity-panel" aria-label="Atividade do agente">
      <div
        className="activity-resize"
        role="separator"
        tabIndex={0}
        aria-label="Largura do painel de atividade"
        aria-orientation="vertical"
        aria-valuemin={ACTIVITY_MIN_WIDTH}
        aria-valuemax={ACTIVITY_MAX_WIDTH}
        aria-valuenow={width}
        title="Arraste para ajustar a largura"
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          const panel = event.currentTarget.parentElement;
          if (!panel) return;
          drag.current = { x: event.clientX, width: panel.getBoundingClientRect().width };
          event.currentTarget.focus();
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          if (drag.current) resize(drag.current.width + drag.current.x - event.clientX);
        }}
        onLostPointerCapture={() => {
          drag.current = null;
        }}
        onKeyDown={(event) => {
          if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight' && event.key !== 'Home' && event.key !== 'End')
            return;
          event.preventDefault();
          resize(
            event.key === 'Home'
              ? ACTIVITY_MIN_WIDTH
              : event.key === 'End'
                ? ACTIVITY_MAX_WIDTH
                : width + (event.key === 'ArrowLeft' ? 24 : -24),
          );
        }}
      />
      <div className="activity-bar">
        <span className={`activity-dot${live ? ' on' : ''}`} aria-hidden />
        <div>
          <div className="activity-title">Atividade do agente</div>
          <div className="muted small" role="status">
            {status}
            {steps.length > 0 && ` · ${steps.length} ${steps.length === 1 ? 'ação' : 'ações'}`}
          </div>
        </div>
        <div className="activity-actions">
          <button
            type="button"
            className="icon-btn"
            aria-label="Estreitar atividade"
            title="Estreitar atividade"
            disabled={width <= ACTIVITY_MIN_WIDTH}
            onClick={() => resize(ACTIVITY_MIN_WIDTH)}
          >
            <Icon name="minus" size={16} />
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label="Ocultar atividade"
            title="Ocultar atividade e continuar a execução"
            onClick={() => close(false)}
          >
            <Icon name="x" size={16} />
          </button>
        </div>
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
        <FollowLatest key={cid} label="Ações do agente" latestLabel="Ir para a ação mais recente">
          <ol className="activity-list">
            {steps.map((s) => (
              <StepCard key={s.stepId} step={s} now={now} />
            ))}
          </ol>
        </FollowLatest>
      )}
    </aside>
  );
}
