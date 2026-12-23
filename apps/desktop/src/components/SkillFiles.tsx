import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { SkillFileView, SkillFilesView, SkillOrigin } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { useUi } from '../store/ui';
import { Icon } from './Icon';

const ORIGIN: Record<SkillOrigin, string> = {
  imported: 'Importada por você para o BURO',
  claude: 'Da pasta do Claude Code neste computador',
  agents: 'Da pasta de skills de outros programas (.agents) neste computador',
  project: 'Do projeto aberto nesta conversa',
};

const skillFilesKey = (conversationId: string | null) => ['skill-files', conversationId] as const;

/** The whole text of a skill and where it comes from; enabling is only here. */
function Review({ s, onDone }: { s: SkillFileView; onDone: () => void }) {
  const qc = useQueryClient();
  const conversationId = useUi((u) => u.activeConversationId);
  // Always what is on the disk now: the "yes" is for this text.
  const text = useQuery({
    queryKey: ['skill-file', s.id],
    queryFn: () => api.readSkillFile(s.id, conversationId),
    staleTime: 0,
    gcTime: 0,
  });
  const enable = useMutation({
    mutationFn: (hash: string) => api.setSkillFileEnabled(s.id, true, hash, conversationId),
    onSuccess: (list) => {
      qc.setQueryData(skillFilesKey(conversationId), list);
      onDone();
    },
    // The text changed meanwhile: show the new one.
    onError: () => void text.refetch(),
  });
  const error = enable.error ?? text.error;
  return (
    <div className="skill-editor">
      <strong>{s.name}</strong>
      <div className="small">{s.description}</div>
      <div className="small">{ORIGIN[s.origin]}</div>
      <code className="skill-folder small">{s.folder}</code>
      <p className="field-help">
        Este texto foi escrito por outra pessoa e a IA vai segui-lo como um guia. Ative só se confia em quem escreveu.
        Depois de ler uma skill, a IA precisa da sua autorização para cada ação que muda algo ou usa a internet, mesmo
        com “Autorizar tudo”.
      </p>
      {text.data && (
        <>
          <pre className="skill-text" tabIndex={0} aria-label={`Texto da skill ${s.name}`}>
            {text.data.text}
          </pre>
          {text.data.files.length > 0 && (
            <div className="muted small">Arquivos ao lado, que a IA pode ler: {text.data.files.join(', ')}</div>
          )}
        </>
      )}
      {text.isLoading && <div className="muted small">Lendo…</div>}
      {error && <div className="error-text">{errorMessage(error)}</div>}
      <div className="skill-editor-actions">
        {!s.enabled && (
          <button
            type="button"
            className="primary-btn small"
            disabled={!text.data || text.isFetching || enable.isPending}
            onClick={() => text.data && enable.mutate(text.data.hash)}
          >
            Ativar esta skill
          </button>
        )}
        <button type="button" className="ghost-btn small" onClick={onDone}>
          Fechar
        </button>
      </div>
    </div>
  );
}

function Row({ s, onReview }: { s: SkillFileView; onReview: () => void }) {
  const qc = useQueryClient();
  const conversationId = useUi((u) => u.activeConversationId);
  const [confirming, setConfirming] = useState(false);
  const onSuccess = (list: SkillFilesView) => qc.setQueryData(skillFilesKey(conversationId), list);
  const disable = useMutation({
    mutationFn: () => api.setSkillFileEnabled(s.id, false, null, conversationId),
    onSuccess,
  });
  const remove = useMutation({ mutationFn: () => api.deleteImportedSkill(s.id, conversationId), onSuccess });
  const error = disable.error ?? remove.error;
  return (
    <li className="skill-row">
      <div className="skill-main">
        <div className="skill-name">
          {s.name}
          <span className="badge muted-badge">{s.origin === 'imported' ? 'importada' : 'de fora'}</span>
          {s.enabled && <span className="badge local">ativa</span>}
        </div>
        <div className="muted small">{s.description}</div>
        <div className="skill-folder small">{ORIGIN[s.origin]}</div>
        {s.changed && (
          <div className="skill-missing small">
            <Icon name="alert" size={12} /> O texto mudou depois que você ativou; veja de novo para usar.
          </div>
        )}
        {error && <div className="error-text">{errorMessage(error)}</div>}
      </div>
      <div className="skill-actions">
        {confirming ? (
          <>
            <button
              type="button"
              className="ghost-btn small"
              disabled={remove.isPending}
              onClick={() => remove.mutate()}
            >
              Apagar a cópia do BURO
            </button>
            <button type="button" className="ghost-btn small" onClick={() => setConfirming(false)}>
              Cancelar
            </button>
          </>
        ) : (
          <>
            <button type="button" className="ghost-btn small" onClick={onReview} aria-label={`Ver ${s.name}`}>
              {s.enabled ? 'Ver' : 'Ver e ativar'}
            </button>
            {s.enabled && (
              <button
                type="button"
                className="ghost-btn small"
                disabled={disable.isPending}
                onClick={() => disable.mutate()}
                aria-label={`Desativar ${s.name}`}
              >
                Desativar
              </button>
            )}
            {s.origin === 'imported' && (
              <button
                type="button"
                className="icon-btn"
                aria-label={`Apagar ${s.name}`}
                onClick={() => setConfirming(true)}
              >
                <Icon name="trash" size={14} />
              </button>
            )}
          </>
        )}
      </div>
    </li>
  );
}

/** Skills in the SKILL.md format: other programs', the project's, imported. */
export function SkillFiles() {
  const qc = useQueryClient();
  const conversationId = useUi((u) => u.activeConversationId);
  const [reviewing, setReviewing] = useState<string | null>(null);
  const { data, error } = useQuery({
    queryKey: skillFilesKey(conversationId),
    queryFn: () => api.listSkillFiles(conversationId),
  });
  const add = useMutation({
    mutationFn: (zip: boolean) => api.importSkill(zip, conversationId),
    onSuccess: (r) => {
      if (!r) return;
      qc.setQueryData(skillFilesKey(conversationId), r.list);
      setReviewing(r.id);
    },
  });
  const problem = add.error ?? error;
  return (
    <section>
      <h3 className="sub">Skills de fora (SKILL.md)</h3>
      <p className="field-help">
        O mesmo formato do Claude Code e do Codex. As que já estão nas pastas desses programas ou no projeto aberto
        aparecem aqui, sempre desativadas até você ver o texto e ativar. A IA as usa quando trabalha com ferramentas: no
        agente, em um projeto de código ou com um modelo de nuvem que usa ferramentas. Para pedir uma, escreva “use a
        skill” e o nome dela.
      </p>
      <div className="skill-editor-actions">
        <button type="button" className="ghost-btn small" disabled={add.isPending} onClick={() => add.mutate(false)}>
          <Icon name="folder" size={14} /> Importar de uma pasta
        </button>
        <button type="button" className="ghost-btn small" disabled={add.isPending} onClick={() => add.mutate(true)}>
          <Icon name="download" size={14} /> Importar de um .zip
        </button>
      </div>
      {problem && <div className="error-text">{errorMessage(problem)}</div>}
      {data?.skills.length === 0 && <p className="muted small">Nenhuma encontrada neste computador.</p>}
      <ul className="skill-list">
        {data?.skills.map((s) =>
          s.id === reviewing ? (
            <li key={s.id}>
              <Review s={s} onDone={() => setReviewing(null)} />
            </li>
          ) : (
            <Row key={s.id} s={s} onReview={() => setReviewing(s.id)} />
          ),
        )}
      </ul>
      {data && data.broken.length > 0 && (
        <details>
          <summary className="small">Não deu para usar ({data.broken.length})</summary>
          <ul className="small">
            {data.broken.map((b) => (
              <li key={b.folder}>
                <code className="skill-folder">{b.folder}</code>: {b.reason}
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}
