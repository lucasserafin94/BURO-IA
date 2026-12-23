import { useEffect, useRef, useState } from 'react';
import { create } from 'zustand';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AnswerChanges } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { Icon } from './Icon';

/** Whether the project terminal is shown under the chat. */
export const useTerminal = create<{ open: boolean; setOpen: (open: boolean) => void }>((set) => ({
  open: false,
  setOpen: (open) => set({ open }),
}));

export const projectKey = (conversationId: string | null) => ['project', conversationId] as const;
export const changesKey = (conversationId: string | null) => ['project-changes', conversationId] as const;

/** The project folder of a conversation (`null`: none). */
export function useProject(conversationId: string | null) {
  return useQuery({
    queryKey: projectKey(conversationId),
    queryFn: () => api.getProject(conversationId ?? ''),
    enabled: !!conversationId,
  });
}

/** "Projeto" in the chat header: open a folder, or see and close the open one. */
export function ProjectMenu({ conversationId }: { conversationId: string }) {
  const qc = useQueryClient();
  const project = useProject(conversationId).data ?? null;
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: projectKey(conversationId) });
    void qc.invalidateQueries({ queryKey: changesKey(conversationId) });
  };
  const choose = useMutation({ mutationFn: () => api.chooseProject(conversationId), onSuccess: refresh });
  const close = useMutation({ mutationFn: () => api.closeProject(conversationId), onSuccess: refresh });
  const error = choose.error ?? close.error;
  return (
    <div className="menu-wrap" ref={ref}>
      <button
        type="button"
        className={`icon-btn project-btn${project ? ' active' : ''}`}
        onClick={() => (project ? setOpen((o) => !o) : choose.mutate())}
        aria-label={project ? `Projeto: ${project.name}` : 'Abrir uma pasta como projeto de código'}
        title={project ? `Projeto: ${project.folder}` : 'Abrir uma pasta como projeto de código'}
        disabled={choose.isPending}
      >
        <Icon name="folder" size={16} />
        {project && <span className="project-name">{project.name}</span>}
      </button>
      {open && project && (
        <div className="menu project-menu" role="dialog" aria-label="Projeto">
          <div className="team-head">
            <strong>{project.name}</strong>
            <span className="muted small">{project.folder}</span>
            <span className="muted small">
              O BURO lê e altera os arquivos desta pasta. Cada resposta que muda arquivos mostra as mudanças e pode ser
              desfeita.
            </span>
          </div>
          <div className="team-actions">
            <button
              type="button"
              className="ghost-btn small"
              onClick={() => {
                useTerminal.getState().setOpen(!useTerminal.getState().open);
                setOpen(false);
              }}
            >
              Terminal
            </button>
            <button type="button" className="ghost-btn small" onClick={() => choose.mutate()}>
              Trocar pasta
            </button>
            <button
              type="button"
              className="ghost-btn small"
              onClick={() => close.mutate(undefined, { onSuccess: () => setOpen(false) })}
            >
              Fechar projeto
            </button>
          </div>
        </div>
      )}
      {error && !open && <span className="error-text small">{errorMessage(error)}</span>}
    </div>
  );
}

/** The first names, and how many more. */
function some(files: string[]): string {
  return files.slice(0, 6).join(', ') + (files.length > 6 ? ` e mais ${files.length - 6}` : '');
}

/** The answers of the conversation that changed files, newest first. */
function useChanges(conversationId: string) {
  return useQuery({
    queryKey: changesKey(conversationId),
    queryFn: () => api.listProjectChanges(conversationId),
  });
}

/** The files one answer changed, and "Desfazer". */
function ChangedFiles({
  conversationId,
  changes,
  label = `${changes.files.length} arquivo(s) alterado(s)`,
  busy = false,
  onUndone,
}: {
  conversationId: string;
  changes: AnswerChanges;
  label?: string;
  /** The conversation is answering, maybe on these same files. */
  busy?: boolean;
  onUndone?: () => void;
}) {
  const qc = useQueryClient();
  const undo = useMutation({
    mutationFn: () => api.undoProjectChanges(conversationId, changes.messageId),
    onSuccess: onUndone,
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: changesKey(conversationId) });
      void qc.invalidateQueries({ queryKey: qk.messages(conversationId) });
    },
  });
  const back = changes.files.filter((f) => !changes.kept.includes(f));
  return (
    <div className="project-changes">
      {back.length > 0 && (
        <span className="muted small">
          {changes.undone ? 'Mudanças desfeitas' : label}: {some(back)}
        </span>
      )}
      {changes.kept.length > 0 && (
        <span className="muted small">Não desfeito, porque mudou depois da resposta: {some(changes.kept)}</span>
      )}
      {!changes.undone && (
        <button
          type="button"
          className="ghost-btn small"
          disabled={undo.isPending || busy}
          onClick={() => undo.mutate()}
          title="Volta estes arquivos para como estavam antes desta resposta"
        >
          {undo.isPending ? 'Desfazendo…' : 'Desfazer'}
        </button>
      )}
      {undo.error && <span className="error-text small">{errorMessage(undo.error)}</span>}
    </div>
  );
}

/** Under an answer that changed files, in a project or not. */
export function ProjectChanges({ conversationId, messageId }: { conversationId: string; messageId: string }) {
  const mine = useChanges(conversationId).data?.find((c) => c.messageId === messageId);
  if (!mine || mine.files.length === 0) return null;
  return <ChangedFiles conversationId={conversationId} changes={mine} />;
}

/**
 * After the last message: what answers not on screen changed. "Regenerar",
 * "Editar" and changing versions take messages away and never files, so
 * without this nothing on screen would say those files are still changed.
 */
export function DiscardedChanges({
  conversationId,
  answers,
  archived = [],
  busy,
}: {
  conversationId: string;
  /** The messages of the conversation, and the one being written. */
  answers: string[];
  /** The messages of the versions not on screen: still there, not discarded. */
  archived?: string[];
  busy: boolean;
}) {
  const { data } = useChanges(conversationId);
  // One undone here stays, to say what came back and what did not.
  const [undone, setUndone] = useState<string[]>([]);
  const discarded = (data ?? []).filter(
    (c) => c.files.length > 0 && !answers.includes(c.messageId) && (!c.undone || undone.includes(c.messageId)),
  );
  if (discarded.length === 0) return null;
  return (
    <section aria-label="Mudanças de respostas fora da tela">
      {discarded.map((c) => (
        <ChangedFiles
          key={c.messageId}
          conversationId={conversationId}
          changes={c}
          label={
            archived.includes(c.messageId)
              ? 'Mudanças de outra versão da resposta'
              : 'Mudanças de uma resposta descartada'
          }
          busy={busy}
          onUndone={() => setUndone((ids) => [...ids, c.messageId])}
        />
      ))}
    </section>
  );
}
