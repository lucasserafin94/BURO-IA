import { useEffect, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import type { Conversation } from '@buro/shared-types';
import { sendChat } from '../lib/chat';
import { api, errorMessage } from '../lib/ipc';
import { isCloudRef } from '../lib/cloud';
import { useUi } from '../store/ui';
import { Icon } from './Icon';
import { ModelPicker } from './ModelControls';

type Agent = 'auto' | 'computer' | 'code';
type Draft = {
  key: number;
  title: string;
  model: string | null;
  agent: Agent;
  task: string;
  keepWorking: boolean;
  created?: Conversation;
  error?: string;
};

const MAX_BRANCHES_PER_BATCH = 8;
const draftFor = (key: number, model: string | null): Draft => ({
  key,
  title: '',
  model,
  agent: 'auto',
  task: '',
  keepWorking: false,
});

export function conversationFamily(conversation: Conversation, conversations: Conversation[]) {
  const byId = new Map(conversations.map((item) => [item.id, item]));
  const rootOf = (item: Conversation) => {
    while (item.parentId) {
      const parent = byId.get(item.parentId);
      if (!parent) break;
      item = parent;
    }
    return item.id;
  };
  const rootId = rootOf(conversation);
  const root = byId.get(rootId) ?? conversation;
  return [root, ...conversations.filter((item) => item.id !== rootId && rootOf(item) === rootId)];
}

export function BranchDialog({
  conversation,
  family,
  anchor,
  model,
  localOnly,
  sourceBusy,
  onClose,
}: {
  conversation: Conversation;
  family: Conversation[];
  anchor: string | null;
  model: string | null;
  localOnly: boolean;
  sourceBusy: boolean;
  onClose: () => void;
}) {
  const qc = useQueryClient();
  const dialog = useRef<HTMLDialogElement>(null);
  const nextKey = useRef(2);
  const defaultModel = localOnly && isCloudRef(model) ? null : model;
  const [drafts, setDrafts] = useState<Draft[]>(() => [draftFor(1, defaultModel)]);
  const [creating, setCreating] = useState(false);
  const [planning, setPlanning] = useState(false);
  const [objective, setObjective] = useState('');
  const [planError, setPlanError] = useState<string | null>(null);
  const working = creating || planning;
  const uncreated = drafts.filter((draft) => !draft.created);

  useEffect(() => dialog.current?.showModal(), []);

  const update = (key: number, fields: Partial<Draft>) =>
    setDrafts((all) => all.map((draft) => (draft.key === key ? { ...draft, ...fields } : draft)));

  const openConversation = (id: string) => {
    useUi.getState().setActiveConversation(id);
    onClose();
  };

  const suggestTasks = async () => {
    if (!anchor || !objective.trim() || sourceBusy || working || !uncreated.length) return;
    setPlanning(true);
    setPlanError(null);
    try {
      const tasks = await api.planBranchTasks(conversation.id, anchor, model, objective, uncreated.length);
      const byKey = new Map(uncreated.map((draft, index) => [draft.key, tasks[index]]));
      setDrafts((all) =>
        all.map((draft) => {
          const task = byKey.get(draft.key);
          return task ? { ...draft, task } : draft;
        }),
      );
    } catch (e) {
      setPlanError(errorMessage(e));
    } finally {
      setPlanning(false);
    }
  };

  const createBranches = async () => {
    if (!anchor || working) return;
    setCreating(true);
    try {
      for (const [index, draft] of drafts.entries()) {
        if (draft.created) continue;
        try {
          const title = draft.title.trim() || `${conversation.title.slice(0, 100)} · Ramo ${family.length + index}`;
          const created = await api.forkConversation(conversation.id, anchor, title);
          useUi.getState().rememberConversationModel(created.id, draft.model);
          update(draft.key, { created, error: undefined });
          if (draft.task.trim()) {
            void sendChat(qc, created.id, draft.task.trim(), draft.model, [], draft.keepWorking, draft.agent);
          }
        } catch (e) {
          update(draft.key, { error: errorMessage(e) });
        }
      }
    } finally {
      setCreating(false);
      void qc.invalidateQueries({ queryKey: ['conversations'] });
    }
  };

  return (
    <dialog
      ref={dialog}
      className="branch-dialog"
      aria-label="Ramificações da conversa"
      onCancel={(e) => {
        e.preventDefault();
        if (!working) onClose();
      }}
    >
      <header className="branch-dialog-head">
        <strong>Ramificações</strong>
        <button
          type="button"
          className="icon-btn"
          aria-label="Fechar ramificações"
          onClick={onClose}
          disabled={working}
        >
          <Icon name="x" />
        </button>
      </header>
      <div className="branch-dialog-body">
        {family.length > 1 && (
          <nav className="branch-family" aria-label="Conversas relacionadas">
            {family.map((item, index) => (
              <button
                key={item.id}
                type="button"
                className="ghost-btn small"
                disabled={working || item.id === conversation.id}
                onClick={() => openConversation(item.id)}
              >
                {index === 0 ? 'Principal · ' : ''}
                {item.title}
              </button>
            ))}
          </nav>
        )}
        <p className="muted small">
          Cada ramo recebe uma cópia do contexto até a mensagem escolhida. Escolha o modelo e, se quiser, já envie uma
          tarefa.
        </p>
        {!anchor && <p className="muted small">Envie uma mensagem para criar o primeiro ramo.</p>}
        {sourceBusy && anchor && (
          <p className="muted small">
            A resposta em andamento continua na conversa original. O ramo leva o histórico até o ponto escolhido.
          </p>
        )}
        {anchor && uncreated.length > 0 && (
          <div className="branch-planner">
            <input
              aria-label="Objetivo para dividir entre os ramos"
              placeholder="Objetivo para dividir entre os ramos (opcional)"
              maxLength={4000}
              value={objective}
              disabled={working}
              onChange={(e) => setObjective(e.target.value)}
            />
            <button
              type="button"
              className="ghost-btn"
              disabled={working || sourceBusy || !objective.trim()}
              onClick={() => void suggestTasks()}
            >
              <Icon name="sparkle" size={15} /> {planning ? 'Preparando tarefas…' : 'Dividir com o modelo principal'}
            </button>
            {planError && (
              <p className="error-text small" role="alert">
                {planError}
              </p>
            )}
          </div>
        )}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void createBranches();
          }}
        >
          {drafts.map((draft, index) => (
            <fieldset key={draft.key} className="branch-draft" disabled={working}>
              <legend>Ramo {index + 1}</legend>
              {draft.created ? (
                <div className="branch-created">
                  <Icon name="check" size={15} />
                  <span>{draft.created.title}</span>
                  <button
                    type="button"
                    className="ghost-btn small"
                    onClick={() => {
                      if (draft.created) openConversation(draft.created.id);
                    }}
                  >
                    Abrir conversa
                  </button>
                </div>
              ) : (
                <>
                  <div className="branch-fields">
                    <input
                      aria-label={`Nome do ramo ${index + 1}`}
                      placeholder="Nome do ramo"
                      value={draft.title}
                      maxLength={120}
                      onChange={(e) => update(draft.key, { title: e.target.value })}
                    />
                    <ModelPicker
                      label={`Modelo do ramo ${index + 1}`}
                      value={draft.model}
                      localOnly={localOnly}
                      onChange={(value) => update(draft.key, { model: value })}
                    />
                    {drafts.length > 1 && (
                      <button
                        type="button"
                        className="icon-btn"
                        aria-label={`Remover ramo ${index + 1}`}
                        onClick={() => setDrafts((all) => all.filter((item) => item.key !== draft.key))}
                      >
                        <Icon name="trash" size={15} />
                      </button>
                    )}
                  </div>
                  <textarea
                    aria-label={`Tarefa do ramo ${index + 1}`}
                    placeholder="Tarefa inicial (opcional)"
                    rows={2}
                    value={draft.task}
                    onChange={(e) => update(draft.key, { task: e.target.value })}
                  />
                  <div className="branch-fields">
                    <select
                      aria-label={`Agente do ramo ${index + 1}`}
                      value={draft.agent}
                      onChange={(e) => update(draft.key, { agent: e.target.value as Agent })}
                    >
                      <option value="auto">Agente automático</option>
                      <option value="code">Agente de código</option>
                      <option value="computer">Agente do computador</option>
                    </select>
                    <label className="toggle-inline small">
                      <input
                        type="checkbox"
                        checked={draft.keepWorking}
                        onChange={(e) => update(draft.key, { keepWorking: e.target.checked })}
                      />
                      Até concluir
                    </label>
                  </div>
                </>
              )}
              {draft.error && (
                <p className="error-text small" role="alert">
                  {draft.error}
                </p>
              )}
            </fieldset>
          ))}
          <div className="branch-footer">
            <button
              type="button"
              className="ghost-btn"
              disabled={working || drafts.length >= MAX_BRANCHES_PER_BATCH}
              onClick={() => {
                const key = nextKey.current++;
                setDrafts((all) => [...all, draftFor(key, defaultModel)]);
              }}
            >
              <Icon name="plus" size={16} /> Adicionar ramo
            </button>
            <button type="submit" className="primary-btn" disabled={working || !anchor || !uncreated.length}>
              {creating ? 'Criando…' : 'Criar ramificações'}
            </button>
          </div>
        </form>
      </div>
    </dialog>
  );
}
