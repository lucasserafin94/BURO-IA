import type { Capability, MachineTier, Placement, Rating, ReasonCode } from '@buro/shared-types';

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB'];

/** Human-readable size using decimal units, as storage vendors do. */
export function formatBytes(bytes: number | null | undefined, digits = 1): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes < 0) return '—';
  let v = bytes;
  let i = 0;
  while (v >= 1000 && i < UNITS.length - 1) {
    v /= 1000;
    i++;
  }
  const d = i === 0 ? 0 : v >= 100 ? 0 : digits;
  return `${v.toFixed(d).replace('.', ',')} ${UNITS[i]}`;
}

/** Memory sizes (RAM/VRAM) use binary units so "24 GB" cards read as 24. */
export function formatMemory(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || bytes <= 0) return '—';
  const gib = bytes / 1024 ** 3;
  return gib >= 1 ? `${Math.round(gib)} GB` : `${Math.round(bytes / 1024 ** 2)} MB`;
}

export function formatSpeed(bps: number): string {
  return bps > 0 ? `${formatBytes(bps)}/s` : '';
}

export function formatEta(seconds: number | null): string {
  if (seconds === null || seconds <= 0) return '';
  if (seconds < 60) return `${seconds}s restantes`;
  const m = Math.floor(seconds / 60);
  if (m < 60) return `${m} min restantes`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}min restantes`;
}

export function formatDuration(ms: number | null): string {
  if (ms === null) return '—';
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1).replace('.', ',')} s`;
}

export const RATING_LABEL: Record<Rating, string> = {
  excellent: 'Excelente',
  good: 'Boa',
  compatible: 'Compatível',
  slow: 'Lenta',
  notRecommended: 'Não recomendada',
  incompatible: 'Incompatível',
};

export const TIER_LABEL: Record<MachineTier, string> = {
  excellent: 'Excelente para IA local',
  good: 'Muito bom para IA local',
  basic: 'Bom para modelos compactos',
  limited: 'Recursos limitados — use modelos pequenos',
};

export const PLACEMENT_LABEL: Record<Placement, string> = {
  gpu: 'Roda na placa de vídeo',
  hybrid: 'Divide entre placa de vídeo e memória',
  cpu: 'Roda no processador',
  none: 'Não cabe neste computador',
};

export const REASON_LABEL: Record<ReasonCode, string> = {
  fitsInGpu: 'Cabe inteiro na memória de vídeo',
  partialGpuOffload: 'Parte do modelo fica na memória do sistema',
  cpuOnly: 'Sem aceleração de GPU compatível',
  tightMemory: 'Usa quase toda a memória disponível',
  insufficientMemory: 'Memória insuficiente',
  insufficientDisk: 'Espaço em disco insuficiente',
  runtimeUnavailable: 'Runtime indisponível',
  alreadyInstalled: 'Já instalado',
  mixtureOfExperts: 'Arquitetura eficiente (MoE)',
};

export const CAPABILITY_LABEL: Record<Capability, string> = {
  CHAT: 'Conversa',
  REASONING: 'Raciocínio',
  CODING: 'Código',
  TOOLS: 'Ferramentas',
  VISION: 'Visão',
  IMAGE_GENERATION: 'Imagem',
  IMAGE_EDITING: 'Edição de imagem',
  SPEECH_TO_TEXT: 'Transcrição',
  TEXT_TO_SPEECH: 'Voz',
  VIDEO_GENERATION: 'Vídeo',
  EMBEDDINGS: 'Embeddings',
  RERANKING: 'Reranking',
  BROWSER_AGENT: 'Navegador',
  COMPUTER_USE: 'Controle do PC',
  WEB_SEARCH: 'Pesquisa web',
};

export function formatParams(n: number): string {
  return n >= 1e9 ? `${(n / 1e9).toFixed(n >= 1e10 ? 0 : 1).replace('.', ',')}B` : `${Math.round(n / 1e6)}M`;
}

/**
 * A line that is only "21." (or "3)") is an empty numbered-list item in
 * Markdown, so a short answer like "21." rendered as nothing. Escape the
 * marker outside code blocks so the number shows.
 */
export function protectBareNumbers(text: string): string {
  let fenced = false;
  return text
    .split('\n')
    .map((line) => {
      if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
      return fenced ? line : line.replace(/^(\s*)(\d+)([.)])\s*$/, '$1$2\\$3');
    })
    .join('\n');
}
