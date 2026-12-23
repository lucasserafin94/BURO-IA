import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { Message, SwitchChoice } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { isCloudRef } from '../lib/cloud';
import { modelBadge } from '../lib/modelBadge';
import { useUi } from '../store/ui';
import { Icon } from './Icon';

export interface ModelSwitch {
  /** Model that wrote the last answers (from the answers themselves, so "Automático" counts too). */
  from: string;
  /** The answer the switch is measured against. */
  answerId: string;
}

/** Runtimes that never write chat answers (as stored in `Execution.runtime`). */
const MEDIA_RUNTIMES = new Set(['stable-diffusion.cpp', 'sdCpp', 'whisper.cpp', 'whisperCpp', 'piper']);

/**
 * The chat model behind one finished answer, or `null` when the answer says
 * nothing about it. Image and video answers record the media model, which was
 * never picked for the chat. A delegated answer records the local executor,
 * while the model the person picked is the cloud reviewer.
 */
export function answerModel(m: Message): string | null {
  if (m.role !== 'assistant' || m.status === 'streaming' || !m.execution?.model) return null;
  const meta = m.meta;
  if (meta?.type === 'image' || meta?.type === 'video') return null;
  if (meta?.type === 'agent' && meta.delegation) return meta.delegation.reviewerRef || null;
  const runtime = m.execution.runtime;
  if (runtime && MEDIA_RUNTIMES.has(runtime)) return null;
  return m.execution.model;
}

/**
 * Whether the model picked now differs from the one that wrote the last
 * chat answer. Nothing when "Automático" is picked (the model is only known
 * per turn), when there is no answer yet, or when a compaction or a cutoff
 * already came after that answer (the context was already dealt with).
 */
export function modelSwitchFrom(messages: Message[], picked: string | null): ModelSwitch | null {
  if (!picked) return null;
  let i = messages.length - 1;
  let answer: Message | undefined;
  let from: string | null = null;
  for (; i >= 0; i--) {
    const m = messages[i];
    from = m ? answerModel(m) : null;
    if (m && from) {
      answer = m;
      break;
    }
  }
  if (!answer || !from || from === picked) return null;
  const handled = messages
    .slice(i + 1)
    .some((m) => m.meta?.type === 'compaction' && (m.meta.status === 'active' || m.meta.status === 'running'));
  return handled ? null : { from, answerId: answer.id };
}

/** Key of one switch, so a dismissed bar stays closed for it. */
export const switchKey = (s: ModelSwitch, picked: string) => `${s.answerId}|${picked}`;

/** The bar above the composer after switching models in a conversation with answers from another one. */
export function ModelSwitchBar({
  conversationId,
  messages,
  picked,
  busy,
}: {
  conversationId: string;
  messages: Message[];
  picked: string | null;
  busy: boolean;
}) {
  const qc = useQueryClient();
  const dismissed = useUi((s) => s.switchDismissed[conversationId]);
  const dismiss = useUi((s) => s.dismissSwitch);
  const { data: installed } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const [running, setRunning] = useState<SwitchChoice | null>(null);
  const [error, setError] = useState<string | null>(null);
  const sw = modelSwitchFrom(messages, picked);
  if (!sw || !picked || dismissed === switchKey(sw, picked)) return null;
  const name = (m: string) => modelBadge(m, {}, installed ?? [])?.name ?? m;
  const cloudPick = isCloudRef(picked);
  const run = async (choice: SwitchChoice) => {
    setRunning(choice);
    setError(null);
    try {
      const r = await api.switchModelContext(conversationId, picked, choice);
      if (!r.compacted && r.message) setError(r.message);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setRunning(null);
      void qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
      void qc.invalidateQueries({ queryKey: ['context'] });
    }
  };
  const disabled = busy || running !== null;
  return (
    <div className="switch-bar" role="region" aria-label="Troca de modelo">
      <div className="switch-bar-text">
        <Icon name="bolt" size={14} />
        <span>
          Você trocou para <strong>{name(picked)}</strong>. As respostas anteriores foram do{' '}
          <strong>{name(sw.from)}</strong>.
        </span>
        <button
          type="button"
          className="icon-btn tiny"
          aria-label="Fechar"
          onClick={() => dismiss(conversationId, switchKey(sw, picked))}
        >
          <Icon name="x" size={14} />
        </button>
      </div>
      <div className="switch-bar-actions">
        {cloudPick ? (
          <span className="muted" title="O resumo é escrito por um modelo deste computador">
            Resumir para o novo modelo: ainda não implementado para modelos de nuvem.
          </span>
        ) : (
          <button type="button" className="ghost-btn small" disabled={disabled} onClick={() => void run('summarize')}>
            {running === 'summarize' ? 'Resumindo…' : 'Resumir para o novo modelo'}
          </button>
        )}
        <button type="button" className="ghost-btn small" disabled={disabled} onClick={() => void run('fresh')}>
          {running === 'fresh' ? 'Recomeçando…' : 'Começar do zero aqui'}
        </button>
        <button
          type="button"
          className="ghost-btn small"
          disabled={running !== null}
          onClick={() => dismiss(conversationId, switchKey(sw, picked))}
        >
          Manter tudo
        </button>
      </div>
      {error && (
        <div className="error-text" role="alert">
          {error}
        </div>
      )}
    </div>
  );
}
