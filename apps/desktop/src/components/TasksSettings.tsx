import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { TaskView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

const key = ['tasks'] as const;
const EXAMPLES = [
  'me lembre amanhã às 9h de pagar a conta de luz',
  'todo dia às 8h me dê as principais notícias',
  'a cada 2 horas me lembre de beber água',
  'toda sexta às 17h resuma minha semana',
  'quando chegar um PDF em Downloads, faça um resumo',
];

/** A one-time task: turned off, it is over instead of paused. */
const isOnce = (s: unknown) => typeof s === 'object' && s !== null && 'kind' in s && s.kind === 'once';

const ENDED_EARLY = new Set(['interrompida', 'cancelada']);

/** What the last run did, when it says more than "it went fine". */
function lastLabel(t: TaskView) {
  switch (t.lastStatus) {
    case 'na fila':
      return ' · na fila: espera a conversa ou o modelo ficar livre';
    case 'executando':
      return ' · rodando agora';
    case 'interrompida':
      return ' · interrompida: o BURO fechou antes de terminar. Use Rodar agora para repetir';
    case 'cancelada':
      return ' · a última foi cancelada';
    case 'erro':
      return ' · a última falhou';
    default:
      return '';
  }
}

function nextLabel(t: TaskView) {
  if (!t.enabled && !isOnce(t.schedule)) return 'pausada';
  if (!t.enabled && ENDED_EARLY.has(t.lastStatus ?? '')) return 'nenhuma';
  if (!t.enabled) return t.lastRun ? 'concluída' : 'pausada';
  if (t.watching) return t.folderMissing ? 'não encontro a pasta agora' : 'quando chegar um arquivo';
  if (!t.nextRun) return '—';
  const d = new Date(t.nextRun);
  return d.toLocaleString('pt-BR', {
    weekday: 'short',
    day: '2-digit',
    month: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function TasksSettings() {
  const qc = useQueryClient();
  const { data = [], error } = useQuery({ queryKey: key, queryFn: api.listTasks, refetchInterval: 15000 });
  const [text, setText] = useState('');
  const set = (list: TaskView[]) => qc.setQueryData(key, list);
  const create = useMutation({
    mutationFn: api.createTask,
    onSuccess: () => {
      setText('');
      void qc.invalidateQueries({ queryKey: key });
    },
  });
  const toggle = useMutation({
    mutationFn: (v: { id: string; enabled: boolean }) => api.setTaskEnabled(v.id, v.enabled),
    onSuccess: set,
  });
  const remove = useMutation({ mutationFn: api.deleteTask, onSuccess: set });
  const runNow = useMutation({
    mutationFn: api.runTaskNow,
    onSettled: () => void qc.invalidateQueries({ queryKey: key }),
  });
  const err = create.error ?? toggle.error ?? remove.error ?? runNow.error ?? error;

  return (
    <div className="settings-body">
      <h2>Tarefas</h2>
      <p className="field-help">
        Lembretes e pedidos que o BURO faz sozinho no horário, ou quando chega um arquivo numa pasta. Crie aqui ou
        direto no chat. Você recebe a resposta na conversa, uma notificação no computador e, se a tarefa veio do
        Telegram, lá também. O BURO precisa estar aberto (pode ficar minimizado).
      </p>
      <form
        className="memory-add"
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim()) create.mutate(text);
        }}
      >
        <input
          type="text"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={EXAMPLES[0]}
          aria-label="Nova tarefa"
        />
        <button type="submit" className="primary-btn small" disabled={!text.trim() || create.isPending}>
          Criar
        </button>
      </form>
      <div className="task-examples">
        {EXAMPLES.map((ex) => (
          <button key={ex} type="button" className="chip-btn" onClick={() => setText(ex)}>
            {ex}
          </button>
        ))}
      </div>
      {err && (
        <div className="error-text" role="alert">
          {errorMessage(err)}
        </div>
      )}
      {data.length === 0 ? (
        <div className="muted small">Nenhuma tarefa ainda.</div>
      ) : (
        <ul className="skill-list">
          {data.map((t) => (
            <li key={t.id} className={`skill-row${t.enabled ? '' : ' muted-card'}`}>
              <div className="skill-main">
                <div className="skill-name">
                  <Icon name={t.kind === 'reminder' ? 'bolt' : 'chip'} size={14} />
                  {t.title}
                  <span className="badge muted-badge">{t.kind === 'reminder' ? 'lembrete' : 'tarefa'}</span>
                </div>
                <div className="muted small">
                  {t.when} · próxima: {nextLabel(t)}
                  {t.runCount > 0 ? ` · executada ${t.runCount}×` : ''}
                  {lastLabel(t)}
                </div>
              </div>
              <div className="skill-actions">
                <button type="button" className="ghost-btn small" onClick={() => runNow.mutate(t.id)}>
                  Rodar agora
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={`Apagar ${t.title}`}
                  onClick={() => remove.mutate(t.id)}
                >
                  <Icon name="trash" size={14} />
                </button>
                <label className="toggle-inline">
                  <input
                    type="checkbox"
                    checked={t.enabled}
                    onChange={(e) => toggle.mutate({ id: t.id, enabled: e.target.checked })}
                    aria-label={`Ativar ${t.title}`}
                  />
                </label>
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
