// The model picker (top of the chat) and, under the message box, the
// chosen model's extra controls: reasoning effort, fast mode and, for cloud
// models, the usage popover. Each shows only when the model supports it;
// a model with nothing to adjust shows nothing there. The bar takes a list
// of models so a conversation with a team (F13) gets one row each.

import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { Effort, ModelControlsEntry, UsageBar } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { CLOUD_PICKER_KEY, amountLabel, isCloudRef, resetLabel, shortPrice } from '../lib/cloud';
import { useUi } from '../store/ui';
import { Icon } from './Icon';

export const EFFORT_LABEL: Record<Effort, string> = {
  off: 'Sem pensar',
  on: 'Pensar',
  minimal: 'Mínimo',
  low: 'Baixo',
  medium: 'Médio',
  high: 'Alto',
  xhigh: 'Muito alto',
  max: 'Máximo',
};

const controlsKey = (conversationId: string | null, model: string | null) =>
  ['model-controls', conversationId ?? '', model ?? ''] as const;

/** Cloud models of the picker, as a separate "☁ Nuvem" group with prices.
 *  Empty (nothing rendered) while cloud models are off. */
export function CloudOptions() {
  const { data } = useQuery({ queryKey: CLOUD_PICKER_KEY, queryFn: () => api.listCloudModels(false) });
  if (!data?.available || data.models.length === 0) return null;
  return (
    <optgroup label="☁ Nuvem (sai do computador)">
      {data.models.map((m) => (
        <option key={m.reference} value={m.reference} title={m.priceLabel}>
          ☁ {m.displayName} · {shortPrice(m)}
        </option>
      ))}
    </optgroup>
  );
}

export function ModelPicker({
  value,
  onChange,
  label = 'Modelo',
  localOnly = false,
}: {
  value: string | null;
  onChange: (v: string | null) => void;
  label?: string;
  localOnly?: boolean;
}) {
  const { data: models = [] } = useQuery({ queryKey: qk.installed, queryFn: api.listInstalledModels });
  const chat = models.filter((m) => m.capabilities.some((c) => c === 'CHAT' || c === 'CODING' || c === 'REASONING'));
  return (
    <label
      className={`model-picker${isCloudRef(value) ? ' cloud' : ''}`}
      title={isCloudRef(value) ? 'Modelo de nuvem: esta conversa sai do computador' : 'Modelo usado nesta conversa'}
    >
      <Icon name="bolt" size={14} />
      <select value={value ?? ''} onChange={(e) => onChange(e.target.value || null)} aria-label={label}>
        <option value="">Automático</option>
        <optgroup label="Neste computador">
          {chat.map((m) => (
            <option key={m.name} value={m.name}>
              {m.displayName}
            </option>
          ))}
        </optgroup>
        {!localOnly && <CloudOptions />}
      </select>
      <Icon name="chevronDown" size={14} />
    </label>
  );
}

export function ModelControlsBar({ conversationId, model }: { conversationId: string | null; model: string | null }) {
  const { data } = useQuery({
    queryKey: controlsKey(conversationId, model),
    queryFn: () => api.getModelControls(conversationId, model),
  });
  const adjustable = (data?.models ?? []).filter((e) => e.spec.effort || e.spec.fast || e.cloud);
  if (adjustable.length === 0) return null;
  return (
    <div className="model-controls">
      {adjustable.map((e) => (
        <ModelControlRow key={e.model} entry={e} conversationId={conversationId} requested={model} />
      ))}
    </div>
  );
}

function ModelControlRow({
  entry,
  conversationId,
  requested,
}: {
  entry: ModelControlsEntry;
  conversationId: string | null;
  requested: string | null;
}) {
  const qc = useQueryClient();
  const draft = useUi((s) => s.controlsDraft);
  const setDraft = useUi((s) => s.setControlsDraft);
  const [error, setError] = useState<string | null>(null);
  // Before the first message there is no conversation yet: keep a draft,
  // saved when the conversation is created.
  const fromDraft = !conversationId && draft?.model === entry.model;
  const effort = fromDraft ? draft.effort : entry.effort;
  const fast = fromDraft ? draft.fast : entry.fast;
  const save = async (next: { effort: Effort | null; fast: boolean }) => {
    setError(null);
    if (!conversationId) {
      setDraft({ model: entry.model, ...next });
      return;
    }
    try {
      const v = await api.setModelControls(conversationId, entry.model, next.effort, next.fast);
      qc.setQueryData(controlsKey(conversationId, requested), v);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <>
      {entry.spec.effort && (
        <EffortMenu
          levels={entry.spec.effort.levels}
          value={effort ?? entry.spec.effort.default}
          modelName={entry.displayName}
          onChange={(e) => void save({ effort: e, fast })}
        />
      )}
      {entry.spec.fast && (
        <button
          type="button"
          className={`chip-btn${fast ? ' on' : ''}`}
          aria-pressed={fast}
          onClick={() => void save({ effort, fast: !fast })}
          title="Modo rápido: o OpenRouter usa o servidor mais veloz para este modelo (pode custar um pouco mais)."
        >
          <Icon name="bolt" size={13} /> Rápido
        </button>
      )}
      {entry.cloud && <UsageButton model={entry.model} conversationId={conversationId} />}
      {error && <span className="error-text small">{error}</span>}
    </>
  );
}

function EffortMenu({
  levels,
  value,
  modelName,
  onChange,
}: {
  levels: Effort[];
  value: Effort | null;
  modelName: string;
  onChange: (e: Effort) => void;
}) {
  const [open, setOpen] = useState(false);
  const onOff = levels.length === 2 && levels.includes('off') && levels.includes('on');
  const label = value ? EFFORT_LABEL[value] : 'Padrão';
  return (
    <div className="menu-wrap">
      <button
        type="button"
        className="chip-btn"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        title={`Quanto o ${modelName} pensa antes de responder`}
      >
        <Icon name="chip" size={13} /> {onOff ? label : `Esforço: ${label}`}
        <Icon name="chevronDown" size={12} />
      </button>
      {open && (
        <div className="menu up align-end" role="menu" onMouseLeave={() => setOpen(false)}>
          <div className="menu-title">{onOff ? 'Raciocínio' : 'Esforço de raciocínio'}</div>
          {[...levels].reverse().map((l) => (
            <button
              key={l}
              type="button"
              role="menuitemradio"
              aria-checked={l === value}
              className={l === value ? 'checked' : ''}
              onClick={() => {
                onChange(l);
                setOpen(false);
              }}
            >
              <span className="menu-check">{l === value && <Icon name="check" size={14} />}</span>
              <span>
                <strong>{EFFORT_LABEL[l]}</strong>
                <small>
                  {l === 'off'
                    ? 'Responde direto, mais rápido e mais barato.'
                    : l === 'on'
                      ? 'Pensa antes de responder.'
                      : l === levels[levels.length - 1]
                        ? 'Pensa o máximo: mais lento e mais tokens.'
                        : ''}
                </small>
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

function UsageLine({ bar }: { bar: UsageBar }) {
  const pct = bar.limit ? Math.min(100, Math.max(0, (bar.used / bar.limit) * 100)) : null;
  const reset = resetLabel(bar.resetsAt);
  return (
    <div className="usage-line">
      <div className="usage-head">
        <span>{bar.label}</span>
        <span className="muted">{pct != null ? `${Math.round(pct)}%` : ''}</span>
      </div>
      {pct != null && (
        <div
          className="usage-track"
          role="progressbar"
          aria-valuenow={Math.round(pct)}
          aria-valuemin={0}
          aria-valuemax={100}
        >
          <div className={`usage-fill${pct >= 90 ? ' warn' : ''}`} style={{ width: `${pct}%` }} />
        </div>
      )}
      <div className="usage-sub muted">
        {amountLabel(bar)}
        {reset ? ` · ${reset}` : ''}
      </div>
    </div>
  );
}

function UsageButton({ model, conversationId }: { model: string; conversationId: string | null }) {
  const [open, setOpen] = useState(false);
  const q = useQuery({
    queryKey: ['cloud-usage', conversationId ?? '', model],
    queryFn: () => api.cloudUsage(conversationId, model),
    enabled: open,
    staleTime: 60_000,
  });
  return (
    <div className="menu-wrap">
      <button
        type="button"
        className="chip-btn"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="dialog"
        title="Gasto e limites da nuvem"
      >
        ☁ Uso
      </button>
      {open && (
        <div
          className="menu up usage-popover"
          role="dialog"
          aria-label="Uso da nuvem"
          onMouseLeave={() => setOpen(false)}
        >
          {q.isLoading && <div className="muted small">Buscando o uso…</div>}
          {q.error && <div className="error-text">{errorMessage(q.error)}</div>}
          {q.data && (
            <>
              <div className="menu-title">Limites do BURO</div>
              {q.data.buro.map((b) => (
                <UsageLine key={b.label} bar={b} />
              ))}
              {q.data.providerBars.length > 0 && <div className="menu-title">{q.data.providerLabel}</div>}
              {q.data.providerBars.map((b) => (
                <UsageLine key={b.label} bar={b} />
              ))}
              {q.data.notes.map((n) => (
                <p key={n} className="usage-note muted">
                  {n}
                </p>
              ))}
            </>
          )}
        </div>
      )}
    </div>
  );
}
