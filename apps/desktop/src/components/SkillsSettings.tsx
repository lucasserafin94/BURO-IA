import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { SkillDraft, SkillView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';
import { SkillFiles } from './SkillFiles';

const key = ['skills'] as const;
const EMPTY: SkillDraft = { id: '', name: '', description: '', instructions: '', triggers: [] };

function SkillEditor({ initial, onDone }: { initial: SkillDraft; onDone: () => void }) {
  const qc = useQueryClient();
  const [d, setD] = useState(initial);
  const [triggers, setTriggers] = useState(initial.triggers.join(', '));
  const save = useMutation({
    mutationFn: api.saveCustomSkill,
    onSuccess: (list) => {
      qc.setQueryData(key, list);
      onDone();
    },
  });
  return (
    <form
      className="skill-editor"
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate({
          ...d,
          triggers: triggers
            .split(/[,\n]/)
            .map((t) => t.trim())
            .filter(Boolean),
        });
      }}
    >
      <label>
        <span className="field-label">Nome</span>
        <input
          value={d.name}
          maxLength={60}
          onChange={(e) => setD({ ...d, name: e.target.value })}
          placeholder="Ex.: Respostas para clientes"
        />
      </label>
      <label>
        <span className="field-label">Para que serve</span>
        <input
          value={d.description}
          maxLength={200}
          onChange={(e) => setD({ ...d, description: e.target.value })}
          placeholder="Uma frase curta"
        />
      </label>
      <label>
        <span className="field-label">Quando ativar (frases separadas por vírgula)</span>
        <input
          value={triggers}
          onChange={(e) => setTriggers(e.target.value)}
          placeholder="responda o cliente, mensagem para cliente"
        />
      </label>
      <label>
        <span className="field-label">Instruções para a IA</span>
        <textarea
          rows={6}
          maxLength={4000}
          value={d.instructions}
          onChange={(e) => setD({ ...d, instructions: e.target.value })}
          placeholder="Diga passo a passo o que a IA deve fazer e como deve responder. Instruções claras funcionam até com modelos pequenos."
        />
      </label>
      {save.error && (
        <div className="error-text" role="alert">
          {errorMessage(save.error)}
        </div>
      )}
      <div className="skill-editor-actions">
        <button type="submit" className="primary-btn small" disabled={save.isPending}>
          Salvar skill
        </button>
        <button type="button" className="ghost-btn small" onClick={onDone}>
          Cancelar
        </button>
      </div>
    </form>
  );
}

function SkillRow({ s }: { s: SkillView }) {
  const qc = useQueryClient();
  const [editing, setEditing] = useState(false);
  const toggle = useMutation({
    mutationFn: (enabled: boolean) => api.setSkillEnabled(s.id, enabled),
    onSuccess: (list) => qc.setQueryData(key, list),
  });
  const remove = useMutation({
    mutationFn: () => api.deleteCustomSkill(s.id),
    onSuccess: (list) => qc.setQueryData(key, list),
  });
  if (editing) {
    return (
      <SkillEditor
        initial={{
          id: s.id,
          name: s.name,
          description: s.description,
          instructions: s.instructions,
          triggers: s.triggers,
        }}
        onDone={() => setEditing(false)}
      />
    );
  }
  return (
    <li className="skill-row">
      <div className="skill-main">
        <div className="skill-name">
          {s.name}
          {s.builtin && <span className="badge muted-badge">automática</span>}
        </div>
        <div className="muted small">{s.description}</div>
        {s.examples[0] && <div className="skill-example small">Ex.: {s.examples[0]}</div>}
        {s.enabled && s.missing.length > 0 && (
          <div className="skill-missing small">
            <Icon name="alert" size={12} /> Precisa de {s.missing.join(' e ')}
          </div>
        )}
      </div>
      <div className="skill-actions">
        {!s.official && (
          <>
            <button type="button" className="ghost-btn small" onClick={() => setEditing(true)}>
              Editar
            </button>
            <button type="button" className="icon-btn" aria-label={`Apagar ${s.name}`} onClick={() => remove.mutate()}>
              <Icon name="trash" size={14} />
            </button>
          </>
        )}
        <label className="toggle-inline">
          <input
            type="checkbox"
            checked={s.enabled}
            onChange={(e) => toggle.mutate(e.target.checked)}
            aria-label={`Ativar ${s.name}`}
          />
        </label>
      </div>
    </li>
  );
}

export function SkillsSettings() {
  const { data = [], error } = useQuery({ queryKey: key, queryFn: api.listSkills });
  const [creating, setCreating] = useState(false);
  const groups = new Map<string, SkillView[]>();
  for (const s of data) groups.set(s.category, [...(groups.get(s.category) ?? []), s]);
  return (
    <div className="settings-body">
      <h2>Skills</h2>
      <p className="field-help">
        Skills são caminhos prontos para tipos de pedido. O BURO escolhe a skill sozinho pelo que você escreve, então
        funcionam do mesmo jeito com modelos pequenos ou grandes. As automáticas fazem o trabalho pesado (abrir o vídeo,
        ler a página) e a IA só escreve a resposta.
      </p>
      {error && (
        <div className="error-text" role="alert">
          {errorMessage(error)}
        </div>
      )}
      {creating ? (
        <SkillEditor initial={EMPTY} onDone={() => setCreating(false)} />
      ) : (
        <button type="button" className="ghost-btn small" onClick={() => setCreating(true)}>
          <Icon name="plus" size={14} /> Criar skill
        </button>
      )}
      {[...groups.entries()].map(([cat, list]) => (
        <section key={cat}>
          <h3 className="sub">{cat}</h3>
          <ul className="skill-list">
            {list.map((s) => (
              <SkillRow key={s.id} s={s} />
            ))}
          </ul>
        </section>
      ))}
      <SkillFiles />
    </div>
  );
}
