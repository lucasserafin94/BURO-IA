import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ModelPreset } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';

type Field = 'temperature' | 'topP' | 'topK' | 'minP' | 'repeatPenalty' | 'maxTokens' | 'seed';

const FIELDS: { key: Field; label: string; help: string; step: string; min: number; max: number }[] = [
  {
    key: 'temperature',
    label: 'Temperatura',
    help: '0 = sempre a mesma resposta; 1 = mais criativa.',
    step: '0.05',
    min: 0,
    max: 2,
  },
  {
    key: 'topP',
    label: 'Top-p',
    help: 'Considera só as palavras mais prováveis até essa soma.',
    step: '0.05',
    min: 0,
    max: 1,
  },
  { key: 'topK', label: 'Top-k', help: 'Considera só as K palavras mais prováveis.', step: '1', min: 0, max: 1000 },
  {
    key: 'minP',
    label: 'Min-p',
    help: 'Descarta palavras com chance menor que essa fração da melhor.',
    step: '0.01',
    min: 0,
    max: 1,
  },
  {
    key: 'repeatPenalty',
    label: 'Penalidade de repetição',
    help: 'Acima de 1 evita repetir frases.',
    step: '0.05',
    min: 0.5,
    max: 2,
  },
  {
    key: 'maxTokens',
    label: 'Tamanho máximo da resposta',
    help: 'Em tokens (cerca de ¾ de palavra cada).',
    step: '1',
    min: 1,
    max: 131072,
  },
  {
    key: 'seed',
    label: 'Semente',
    help: 'Mesma semente e mesmos ajustes, mesma resposta.',
    step: '1',
    min: -2147483648,
    max: 2147483647,
  },
];

function read(p: ModelPreset, k: Field): number | null {
  return k === 'temperature' ? p.temperature : p.sampling[k];
}

function write(p: ModelPreset, k: Field, v: number | null): ModelPreset {
  return k === 'temperature' ? { ...p, temperature: v } : { ...p, sampling: { ...p.sampling, [k]: v } };
}

/** "Ajustes" of each local chat model, like LM Studio's per-model settings. */
export function ModelPresets() {
  const qc = useQueryClient();
  const models = useQuery({ queryKey: ['installed-models'], queryFn: api.listInstalledModels });
  const chat = (models.data ?? []).filter((m) => m.runtime === 'llamaCpp' && m.capabilities.includes('CHAT'));
  const [model, setModel] = useState('');
  useEffect(() => {
    if (!model && chat[0]) setModel(chat[0].name);
  }, [chat, model]);
  const key = ['model-preset', model] as const;
  const preset = useQuery({ queryKey: key, queryFn: () => api.getModelPreset(model), enabled: !!model });
  const [draft, setDraft] = useState<ModelPreset | null>(null);
  useEffect(() => {
    if (preset.data) setDraft(preset.data);
  }, [preset.data]);
  const save = useMutation({
    mutationFn: (p: ModelPreset) => api.setModelPreset(model, p),
    onSuccess: (p) => {
      qc.setQueryData(key, p);
      setDraft(p);
    },
  });
  if (chat.length === 0) return <div className="muted small">Nenhum modelo de conversa instalado.</div>;
  const dirty = !!draft && JSON.stringify(draft) !== JSON.stringify(preset.data);
  return (
    <div className="presets">
      <p className="field-help">
        Valem para este modelo em todas as conversas. Campo vazio usa o padrão do BURO. A API local usa o que o programa
        pedir.
      </p>
      <label className="field-label" htmlFor="preset-model">
        Modelo
      </label>
      <select
        id="preset-model"
        value={model}
        onChange={(e) => setModel(e.target.value)}
        aria-label="Modelo dos ajustes"
      >
        {chat.map((m) => (
          <option key={m.name} value={m.name}>
            {m.displayName}
          </option>
        ))}
      </select>
      {draft && (
        <>
          {FIELDS.map((f) => (
            <div className="field" key={f.key}>
              <div>
                <div className="field-label">{f.label}</div>
                <div className="field-help">{f.help}</div>
              </div>
              <input
                className="text-input small"
                type="number"
                step={f.step}
                min={f.min}
                max={f.max}
                placeholder="Padrão"
                aria-label={f.label}
                value={read(draft, f.key) ?? ''}
                onChange={(e) => setDraft(write(draft, f.key, e.target.value === '' ? null : Number(e.target.value)))}
              />
            </div>
          ))}
          <div className="field-label">Instruções para este modelo</div>
          <textarea
            className="text-input"
            rows={4}
            maxLength={4000}
            placeholder="Ex.: responda sempre em tópicos curtos."
            aria-label="Instruções para este modelo"
            value={draft.instructions ?? ''}
            onChange={(e) => setDraft({ ...draft, instructions: e.target.value || null })}
          />
          <div className="presets-actions">
            <button
              type="button"
              className="primary-btn small"
              disabled={!dirty || save.isPending}
              onClick={() => save.mutate(draft)}
            >
              Salvar ajustes
            </button>
            <button
              type="button"
              className="ghost-btn small"
              onClick={() =>
                save.mutate({
                  temperature: null,
                  instructions: null,
                  sampling: { topP: null, topK: null, minP: null, repeatPenalty: null, maxTokens: null, seed: null },
                })
              }
            >
              Voltar ao padrão
            </button>
          </div>
        </>
      )}
      {(save.error ?? preset.error) && <div className="error-text">{errorMessage(save.error ?? preset.error)}</div>}
    </div>
  );
}
