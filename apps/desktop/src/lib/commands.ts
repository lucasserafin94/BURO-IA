import type { SettingsSection } from '../store/ui';

export const IS_MAC = /mac/i.test(navigator.userAgent);
/** What opens the command palette, as written on screen. */
export const PALETTE_KEYS = IS_MAC ? '⌘K' : 'Ctrl+K';

/** On a Mac, Ctrl+K erases to the end of the line in any text box: only ⌘K counts there. */
export function isPaletteKey(e: KeyboardEvent, mac = IS_MAC): boolean {
  const main = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  return main && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k';
}

/** The sections of Configurações, as its menu calls them (a missing one does not compile). */
const SECTION_LABELS: Record<SettingsSection, string> = {
  general: 'Geral',
  models: 'Modelos',
  cloud: 'Nuvem',
  tasks: 'Tarefas',
  skills: 'Skills',
  tools: 'Ferramentas (MCP)',
  memory: 'Memória',
  agents: 'Agente',
  connections: 'Conexões',
  api: 'Servidor local (API)',
  audio: 'Áudio',
  privacy: 'Privacidade',
  updates: 'Atualizações',
  advanced: 'Avançado',
};

export const settingsSections = Object.entries(SECTION_LABELS) as [SettingsSection, string][];

const plain = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** Every word asked is in the label, without accents or case. */
export function matches(label: string, asked: string): boolean {
  const text = plain(label);
  return plain(asked)
    .split(/\s+/)
    .every((word) => text.includes(word));
}
