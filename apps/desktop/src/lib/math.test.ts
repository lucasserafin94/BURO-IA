import { describe, expect, it } from 'vitest';
import { extractMath, isClosedFence } from './math';

const tex = (text: string) => extractMath(text).formulas.map((f) => f.tex);

describe('formulas', () => {
  it('are found in the four ways of writing them', () => {
    const { formulas, text } = extractMath('Seja $x^2$, \\(y_1\\), $$a = b$$ e\n\\[\n\\frac{1}{2}\n- c\n\\]\nfim');
    expect(formulas.map((f) => [f.tex, f.display])).toEqual([
      ['x^2', false],
      ['y_1', false],
      ['a = b', true],
      ['\\frac{1}{2}\n- c', true],
    ]);
    // One mark each, on one line: Markdown never sees the "- c" as a list.
    expect(text).toBe('Seja \uE0000\uE001, \uE0001\uE001, \uE0002\uE001 e\n\uE0003\uE001\nfim');
    expect(formulas[3]?.source).toBe('\\[\n\\frac{1}{2}\n- c\n\\]');
  });

  it('may be a single letter, a number, a figure or a set', () => {
    expect(tex('$x$, $5$, $V = IR$, $R$, triângulo \\(ABC\\) e $A^+$.')).toEqual([
      'x',
      '5',
      'V = IR',
      'R',
      'ABC',
      'A^+',
    ]);
  });

  it('lose the quote marks of a quoted block', () => {
    expect(tex('> $$\n> a\n> = b\n> $$')).toEqual(['a\n= b']);
  });
});

describe('what stays text', () => {
  it.each([
    'De R$ 10 e R$ 20',
    'R$10 a R$20, ou US$ 5 e US$ 7',
    'custa $5 e vende por $10',
    'de $100 a US$ 200',
    'de $5-$10',
    'cerca de $5 (ou 5$).',
    'use $HOME/bin:$PATH e $USER',
    'echo $A$B; $x=$y',
    'o processo $$ e kill $$',
    'preço em R\\$ 10 e R\\$ 20',
    'preencha \\[Seu nome\\] \\(ou não\\)',
    'veja \\[1\\] e \\[x\\]',
    'um $ sozinho, um $$ aberto',
    '`$x$` e ``a ` $y$``',
    '```bash\necho $a$ $$b=1$$\n```',
    '- item\n  ~~~\n  $x$\n  ~~~',
    '```\n$x$ sem fim',
    'https://a.com/?q=$x$ e [a](https://a.com/$x$)',
    '| $5 | 3$ |',
  ])('%s', (text) => {
    expect(extractMath(text)).toEqual({ text, formulas: [] });
  });

  it('does not hide the formula that comes after it', () => {
    expect(tex('R$ 10, `$a$`, \\\\ e $b$')).toEqual(['b']);
    expect(tex('```\n$a$\n```\n$b$')).toEqual(['b']);
  });
});

describe('isClosedFence', () => {
  it('tells a finished block from one still being written or cut', () => {
    expect(isClosedFence('```js\na\n```')).toBe(true);
    expect(isClosedFence('~~~~\n~~~\n~~~~')).toBe(true);
    expect(isClosedFence('```js\na')).toBe(false);
    expect(isClosedFence('````js\n```')).toBe(false);
    expect(isClosedFence('    a')).toBe(false);
  });
});
