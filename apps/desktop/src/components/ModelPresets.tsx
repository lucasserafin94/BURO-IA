import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { LoadSettings, ModelPreset } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import {
  EMPTY_LOAD,
  MAX_GPU_LAYERS,
  MAX_LOAD_CONTEXT,
  MIN_LOAD_CONTEXT,
  contextNote,
  gpuLayersFor,
  gpuMode,
  validateLoad,
  type GpuMode,
} from '../lib/modelLoad';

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

const DEFAULT_PRESET: ModelPreset = {
  temperature: null,
  instructions: null,
  sampling: { topP: null, topK: null, minP: null, repeatPenalty: null, maxTokens: null, seed: null },
  load: EMPTY_LOAD,
};

const numberOrNull = (v: string): number | null => (v === '' ? null : Number(v));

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
  const infoKey = ['model-load-info', model] as const;
  const preset = useQuery({ queryKey: key, queryFn: () => api.getModelPreset(model), enabled: !!model });
  const loadInfo = useQuery({ queryKey: infoKey, queryFn: () => api.getModelLoadInfo(model), enabled: !!model });
  const [draft, setDraft] = useState<ModelPreset | null>(null);
  useEffect(() => {
    if (preset.data) setDraft({ ...preset.data, load: preset.data.load ?? EMPTY_LOAD });
  }, [preset.data]);
  const save = useMutation({
    mutationFn: (p: ModelPreset) => api.setModelPreset(model, p),
    onSuccess: (p) => {
      qc.setQueryData(key, p);
      setDraft(p);
      void qc.invalidateQueries({ queryKey: infoKey });
    },
  });
  if (chat.length === 0) return <div className="muted small">Nenhum modelo de conversa instalado.</div>;
  const info = loadInfo.data ?? null;
  const load = draft?.load ?? EMPTY_LOAD;
  const setLoad = (patch: Partial<LoadSettings>) => {
    if (draft) setDraft({ ...draft, load: { ...load, ...patch } });
  };
  const invalid = validateLoad(load, info);
  const note = contextNote(load, info);
  const saved = preset.data ? { ...preset.data, load: preset.data.load ?? EMPTY_LOAD } : null;
  const dirty = !!draft && JSON.stringify(draft) !== JSON.stringify(saved);
  const mode = gpuMode(load);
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
                onChange={(e) => setDraft(write(draft, f.key, numberOrNull(e.target.value)))}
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

          <div className="presets-section">Carregamento</div>
          <p className="field-help">
            Como o modelo é carregado na memória. Em &quot;Automático&quot; o BURO escolhe pelo espaço livre na placa de
            vídeo. Mudar aqui recarrega o modelo na próxima mensagem.
          </p>
          <div className="field">
            <div>
              <div className="field-label">Contexto (tokens)</div>
              <div className="field-help">
                Quanto da conversa o modelo lê de uma vez.
                {info?.maxContext ? ` Este modelo aceita até ${info.maxContext.toLocaleString('pt-BR')}.` : ''}
              </div>
            </div>
            <input
              className="text-input small"
              type="number"
              step="1024"
              min={MIN_LOAD_CONTEXT}
              max={info?.maxContext ?? MAX_LOAD_CONTEXT}
              placeholder="Automático"
              aria-label="Contexto (tokens)"
              value={load.contextLength ?? ''}
              onChange={(e) => setLoad({ contextLength: numberOrNull(e.target.value) })}
            />
          </div>
          {note && <div className="field-help">{note}</div>}
          <div className="field">
            <div>
              <div className="field-label">Camadas na placa de vídeo</div>
              <div className="field-help">
                Mais camadas na placa, mais rápido; as outras ficam na memória RAM.
                {info?.layers ? ` Este modelo tem ${info.layers}.` : ''}
              </div>
            </div>
            <div>
              <select
                aria-label="Camadas na placa de vídeo"
                value={mode}
                onChange={(e) => setLoad({ gpuLayers: gpuLayersFor(e.target.value as GpuMode, info?.layers ?? null) })}
              >
                <option value="auto">Automático</option>
                <option value="all">Todas</option>
                <option value="count">Escolher número</option>
              </select>
              {mode === 'count' && (
                <input
                  className="text-input small"
                  type="number"
                  step="1"
                  min={0}
                  max={info?.layers ?? MAX_GPU_LAYERS}
                  aria-label="Número de camadas na placa de vídeo"
                  value={typeof load.gpuLayers === 'number' ? load.gpuLayers : ''}
                  onChange={(e) => setLoad({ gpuLayers: numberOrNull(e.target.value) ?? 0 })}
                />
              )}
            </div>
          </div>
          <div className="field">
            <div>
              <div className="field-label">Memória do contexto</div>
              <div className="field-help">8 bits usa metade da memória, com qualidade quase igual.</div>
            </div>
            <select
              aria-label="Memória do contexto"
              value={load.kvCache ?? 'auto'}
              onChange={(e) =>
                setLoad({ kvCache: e.target.value === 'auto' ? null : (e.target.value as 'f16' | 'q8_0') })
              }
            >
              <option value="auto">Automático</option>
              <option value="f16">16 bits (f16)</option>
              <option value="q8_0">8 bits (q8_0)</option>
            </select>
          </div>
          <div className="field">
            <div>
              <div className="field-label">Flash attention</div>
              <div className="field-help">Lê textos longos mais rápido; desligue se o modelo falhar ao carregar.</div>
            </div>
            <select
              aria-label="Flash attention"
              value={load.flashAttention === null ? 'auto' : load.flashAttention ? 'on' : 'off'}
              onChange={(e) => setLoad({ flashAttention: e.target.value === 'auto' ? null : e.target.value === 'on' })}
            >
              <option value="auto">Automático</option>
              <option value="on">Ligado</option>
              <option value="off">Desligado</option>
            </select>
          </div>
          <div className="field">
            <div>
              <div className="field-label">Modelo de conversa</div>
              <div className="field-help">
                O formato das mensagens. Trocar o do arquivo do modelo desliga o uso de ferramentas (pesquisa, arquivos)
                por este modelo.
              </div>
            </div>
            <select
              aria-label="Modelo de conversa"
              value={load.chatTemplate ?? ''}
              onChange={(e) => setLoad({ chatTemplate: e.target.value || null })}
            >
              <option value="">Do arquivo do modelo</option>
              {(info?.templates ?? (load.chatTemplate ? [load.chatTemplate] : [])).map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
          </div>
          {info?.warning && !dirty && <div className="presets-load-warning">{info.warning}</div>}
          {invalid && <div className="error-text">{invalid}</div>}

          <div className="presets-actions">
            <button
              type="button"
              className="primary-btn small"
              disabled={!dirty || save.isPending || invalid !== null}
              onClick={() => save.mutate(draft)}
            >
              Salvar ajustes
            </button>
            <button type="button" className="ghost-btn small" onClick={() => save.mutate(DEFAULT_PRESET)}>
              Voltar ao padrão
            </button>
          </div>
        </>
      )}
      {(save.error ?? preset.error) && (
        <div className="error-text" role="alert">
          {errorMessage(save.error ?? preset.error)}
        </div>
      )}
    </div>
  );
}
