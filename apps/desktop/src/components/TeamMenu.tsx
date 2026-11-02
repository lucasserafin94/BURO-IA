import { useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { TeamCandidate, TeamMember, TeamMemberView, TeamView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { Icon } from './Icon';

export const teamKey = (conversationId: string | null) => ['team', conversationId] as const;

/** The team of a conversation (Guru); `undefined` while loading or without a conversation. */
export function useTeam(conversationId: string | null): TeamView | undefined {
  const { data } = useQuery({
    queryKey: teamKey(conversationId),
    queryFn: () => api.getTeam(conversationId ?? ''),
    enabled: !!conversationId,
  });
  return data;
}

/** An alias not used yet: `qwen`, `qwen2`, … */
export function freeAlias(base: string, taken: string[]): string {
  const clean =
    base
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, '')
      .slice(0, 20) || 'modelo';
  if (!taken.includes(clean)) return clean;
  for (let i = 2; ; i++) {
    const a = `${clean}${i}`;
    if (!taken.includes(a)) return a;
  }
}

function placeLabel(m: { cloud: boolean; kind: string }): string {
  const where = m.cloud ? '☁ nuvem' : 'local';
  return m.kind === 'image' ? `${where} · imagem` : where;
}

/** "Time" in the chat header: the models of this conversation and who coordinates. */
export function TeamMenu({ conversationId }: { conversationId: string }) {
  const qc = useQueryClient();
  const team = useTeam(conversationId);
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<TeamMember[]>([]);
  const [localOnly, setLocalOnly] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open || !team) return;
    setDraft(team.members.map(({ alias, model, role }) => ({ alias, model, role })));
    setLocalOnly(team.localOnly);
  }, [open, team]);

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

  const save = useMutation({
    mutationFn: (args: { members: TeamMember[]; localOnly: boolean }) =>
      api.setTeam(conversationId, args.members, args.localOnly),
    onSuccess: (view) => {
      qc.setQueryData(teamKey(conversationId), view);
      void qc.invalidateQueries({ queryKey: ['model-controls'] });
      void qc.invalidateQueries({ queryKey: ['context'] });
    },
  });

  const all: (TeamCandidate | TeamMemberView)[] = [...(team?.candidates ?? []), ...(team?.members ?? [])];
  const info = (model: string) => all.find((c) => c.model === model);
  const addable = (team?.candidates ?? []).filter(
    (c) => !draft.some((d) => d.model === c.model) && !(localOnly && c.cloud),
  );
  const count = team?.members.length ?? 0;

  const add = (model: string) => {
    const c = addable.find((x) => x.model === model);
    if (!c) return;
    const alias = freeAlias(
      c.suggestedAlias,
      draft.map((d) => d.alias),
    );
    const role = draft.length === 0 && c.kind === 'chat' ? 'coordinator' : 'member';
    setDraft([...draft, { alias, model, role }]);
  };

  return (
    <div className="menu-wrap" ref={ref}>
      <button
        type="button"
        className={`icon-btn team-btn${count > 0 ? ' active' : ''}`}
        onClick={() => setOpen((o) => !o)}
        aria-label={count > 0 ? `Time da conversa: ${count} modelos` : 'Montar um time de modelos'}
        title={count > 0 ? `Time: ${team?.members.map((m) => `@${m.alias}`).join(', ')}` : 'Time de modelos (Guru)'}
      >
        <Icon name="team" size={16} />
        {count > 0 && <span className="dl-count">{count}</span>}
      </button>
      {open && (
        <div className="menu team-menu" role="dialog" aria-label="Time da conversa">
          <div className="team-head">
            <strong>Time da conversa</strong>
            <span className="muted small">
              Vários modelos na mesma conversa. Escreva <code>@apelido</code> para falar com um deles; sem @, o
              coordenador divide o pedido e junta as respostas.
            </span>
          </div>
          {draft.length === 0 && <div className="muted small">Nenhum modelo ainda: a conversa usa um modelo só.</div>}
          <ul className="team-list">
            {draft.map((m, i) => {
              const c = info(m.model);
              return (
                <li key={m.model} className="team-row">
                  <div className="team-row-main">
                    <label className="team-alias">
                      @
                      <input
                        value={m.alias}
                        maxLength={24}
                        aria-label={`Apelido de ${c?.displayName ?? m.model}`}
                        onChange={(e) => setDraft(draft.map((d, j) => (j === i ? { ...d, alias: e.target.value } : d)))}
                      />
                    </label>
                    <span className="team-name" title={m.model}>
                      {c?.displayName ?? m.model}
                    </span>
                    <span className={`badge${c?.cloud ? ' cloud-badge' : ''}`}>{c ? placeLabel(c) : ''}</span>
                  </div>
                  <div className="team-row-actions">
                    {c?.kind !== 'image' && (
                      <label className="toggle-inline small">
                        <input
                          type="radio"
                          name="coordinator"
                          checked={m.role === 'coordinator'}
                          onChange={() =>
                            setDraft(
                              draft.map((d, j) => ({ ...d, role: j === i ? 'coordinator' : 'member' }) as TeamMember),
                            )
                          }
                        />
                        coordena
                      </label>
                    )}
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`Tirar @${m.alias} do time`}
                      onClick={() => setDraft(draft.filter((_, j) => j !== i))}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
          {addable.length > 0 && draft.length < 6 && (
            <select value="" onChange={(e) => add(e.target.value)} aria-label="Adicionar modelo ao time">
              <option value="">+ Adicionar modelo…</option>
              {addable.map((c) => (
                <option key={c.model} value={c.model}>
                  {c.displayName} ({placeLabel(c)})
                </option>
              ))}
            </select>
          )}
          <label className="toggle-inline team-local">
            <input
              type="checkbox"
              checked={localOnly}
              onChange={(e) => {
                setLocalOnly(e.target.checked);
                if (e.target.checked) setDraft(draft.filter((d) => !info(d.model)?.cloud));
              }}
            />
            Só local: nada desta conversa vai para modelos na nuvem
          </label>
          {save.error && <div className="error-text">{errorMessage(save.error)}</div>}
          <div className="team-actions">
            {count > 0 && (
              <button
                type="button"
                className="ghost-btn small"
                disabled={save.isPending}
                onClick={() => save.mutate({ members: [], localOnly })}
              >
                Desfazer o time
              </button>
            )}
            <button
              type="button"
              className="primary-btn small"
              disabled={save.isPending}
              onClick={() => save.mutate({ members: draft, localOnly }, { onSuccess: () => setOpen(false) })}
            >
              {save.isPending ? 'Salvando…' : 'Salvar'}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
