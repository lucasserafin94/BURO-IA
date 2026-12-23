import { describe, expect, it } from 'vitest';
import settingsSource from '../components/Settings.tsx?raw';
import { isPaletteKey, matches, settingsSections } from './commands';

const key = (init: KeyboardEventInit) => new KeyboardEvent('keydown', { key: 'k', ...init });

describe('the palette key', () => {
  it('is Ctrl+K, and only ⌘K on a Mac', () => {
    expect(isPaletteKey(key({ ctrlKey: true }), false)).toBe(true);
    expect(isPaletteKey(key({ ctrlKey: true, key: 'K' }), false)).toBe(true);
    expect(isPaletteKey(key({ metaKey: true }), true)).toBe(true);
    // Erases to the end of the line there.
    expect(isPaletteKey(key({ ctrlKey: true }), true)).toBe(false);
    for (const other of [{}, { ctrlKey: true, shiftKey: true }, { ctrlKey: true, altKey: true }]) {
      expect(isPaletteKey(key(other), false)).toBe(false);
    }
    expect(isPaletteKey(key({ ctrlKey: true, key: 'j' }), false)).toBe(false);
  });
});

describe('what is written finds', () => {
  it('without accents or case, every word in any order', () => {
    expect(matches('Configurações Atualizações', 'atualizacoes CONFIG')).toBe(true);
    expect(matches('Memória', 'memoria')).toBe(true);
    expect(matches('Memória', 'memoria nuvem')).toBe(false);
    expect(matches('Memória', '')).toBe(true);
  });

  it('the sections by the names they have in Configurações', () => {
    const menu = settingsSource.slice(settingsSource.indexOf('const SECTIONS'));
    const names = [...menu.slice(0, menu.indexOf('];')).matchAll(/id: '(\w+)', label: '([^']+)'/g)];
    expect(settingsSections).toEqual(names.map((n) => [n[1], n[2]]));
  });
});
