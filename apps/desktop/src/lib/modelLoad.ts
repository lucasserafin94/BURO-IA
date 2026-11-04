// Rules of the "Carregamento" form (per-model load settings). The backend
// validates again; these give the person the reason before saving.

import type { LoadSettings, ModelLoadInfo } from '@buro/shared-types';

export const EMPTY_LOAD: LoadSettings = {
  contextLength: null,
  gpuLayers: null,
  kvCache: null,
  flashAttention: null,
  chatTemplate: null,
};

export const MIN_LOAD_CONTEXT = 2048;
export const MAX_LOAD_CONTEXT = 1_048_576;
/** `-ngl` for "all" in the backend; a number above it is refused. */
export const MAX_GPU_LAYERS = 999;

export type GpuMode = 'auto' | 'all' | 'count';

export function gpuMode(load: LoadSettings): GpuMode {
  if (load.gpuLayers === null) return 'auto';
  return load.gpuLayers === 'all' ? 'all' : 'count';
}

/** The GPU layers value for a mode picked in the form. */
export function gpuLayersFor(mode: GpuMode, layers: number | null): LoadSettings['gpuLayers'] {
  if (mode === 'auto') return null;
  if (mode === 'all') return 'all';
  return layers ?? 0;
}

const fmt = (n: number) => n.toLocaleString('pt-BR');

/** Why the load settings cannot be saved, or null when they can. */
export function validateLoad(load: LoadSettings, info: ModelLoadInfo | null): string | null {
  const c = load.contextLength;
  if (c !== null && (!Number.isInteger(c) || c < MIN_LOAD_CONTEXT || c > MAX_LOAD_CONTEXT)) {
    return `O contexto vai de ${fmt(MIN_LOAD_CONTEXT)} a ${fmt(MAX_LOAD_CONTEXT)} tokens.`;
  }
  const g = load.gpuLayers;
  if (typeof g === 'number' && (!Number.isInteger(g) || g < 0 || g > MAX_GPU_LAYERS)) {
    return `As camadas na placa de vídeo vão de 0 a ${MAX_GPU_LAYERS}.`;
  }
  if (load.chatTemplate !== null && info !== null && !info.templates.includes(load.chatTemplate)) {
    return 'Modelo de conversa desconhecido.';
  }
  // llama.cpp refuses a quantized V cache without flash attention.
  if (load.kvCache === 'q8_0' && load.flashAttention === false) {
    return 'A memória do contexto em 8 bits precisa do flash attention.';
  }
  return null;
}

/** A note when the context asked for is above what the model takes. */
export function contextNote(load: LoadSettings, info: ModelLoadInfo | null): string | null {
  const max = info?.maxContext ?? null;
  if (load.contextLength === null || max === null || load.contextLength <= max) return null;
  return `Este modelo aceita até ${fmt(max)} tokens: será usado ${fmt(max)}.`;
}
