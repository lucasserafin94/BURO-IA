import { describe, expect, it } from 'vitest';
import css from './styles.css?raw';

/** The colours a block of `styles.css` sets, by name. */
function colours(selector: string): Record<string, string> {
  const start = css.indexOf(`${selector} {`);
  const block = css.slice(start, css.indexOf('}', start));
  return Object.fromEntries([...block.matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1], m[2]]));
}

function luminance(hex: string): number {
  const [r = 0, g = 0, b = 0] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

const light = colours(':root');
const dark = { ...light, ...colours(":root[data-theme='dark']") };

const TEXT = ['text', 'text-soft', 'text-faint', 'accent-ink', 'warn', 'danger', 'ok', 'code-string'];
const PAPER = ['bg', 'bg-elev', 'bg-sunken', 'sidebar', 'accent-soft', 'user-bubble', 'ok-soft', 'warn-soft'];

describe('colours', () => {
  it.each([
    ['light', light],
    ['dark', dark],
  ])('of the %s theme read on every background (AA)', (_name, theme) => {
    const pairs = [
      ...TEXT.flatMap((t) => PAPER.map((p) => [t, p] as const)),
      ['danger', 'danger-soft'] as const,
      ['accent-text', 'accent'] as const,
      ['accent-text', 'accent-strong'] as const,
    ];
    const low = pairs.filter(([t, p]) => !(contrast(theme[t] ?? '', theme[p] ?? '') >= 4.5));
    expect(low).toEqual([]);
  });

  it('of the dark theme are the same when Windows asks for it', () => {
    const system = colours(":root:not([data-theme='light'])");
    expect(Object.keys(system)).toContain('text');
    expect(system).toEqual(colours(":root[data-theme='dark']"));
  });
});
