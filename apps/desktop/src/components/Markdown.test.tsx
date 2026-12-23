import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));
const colour = vi.hoisted(() => vi.fn());
vi.mock('../lib/highlight', async (original) => {
  const real = await original<typeof import('../lib/highlight')>();
  colour.mockImplementation(real.colourCode);
  return { colourCode: colour };
});

import { Markdown } from './Markdown';

const JS = '```js\nconst a = "<script>alert(1)</script>";\n```';

describe('code of an answer', () => {
  it('is coloured only when the answer ends, and copied as it was written', async () => {
    const user = userEvent.setup();
    const { container, rerender } = render(<Markdown text={JS} live />);
    // A formula loads in the same way: by the time it is drawn, a colour would be too.
    rerender(<Markdown text={`${JS}\n\n$x^2$`} live />);
    await waitFor(() => expect(container.querySelector('.katex')).not.toBeNull());
    expect(colour).not.toHaveBeenCalled();

    rerender(<Markdown text={JS} />);
    await waitFor(() => expect(container.querySelector('.hljs-keyword')).toHaveTextContent('const'));
    expect(container.querySelector('script')).toBeNull();
    expect(container.querySelector('pre')).toHaveTextContent('const a = "<script>alert(1)</script>";');
    await user.click(screen.getByRole('button', { name: 'Copiar código' }));
    expect(await navigator.clipboard.readText()).toBe('const a = "<script>alert(1)</script>";');
  });

  it('stays plain when the block was cut or the language is not known', async () => {
    const { container } = render(
      <Markdown text={'```js\nconst b = 1;\n```\n\n```inventada\nconst c = 1;\n```\n\n```js\nconst d = 1;'} />,
    );
    await waitFor(() => expect(container.querySelectorAll('.hljs-keyword')).toHaveLength(1));
    expect(container.querySelectorAll('pre')).toHaveLength(3);
    expect(container.querySelectorAll('pre')[2]).toHaveTextContent('const d = 1;');
  });
});

describe('formulas of an answer', () => {
  it('are drawn, inside a bold text, a list and a table too', async () => {
    const { container } = render(
      <Markdown text={'- **$x_1$**\n\n| a |\n| - |\n| \\(y^2\\) |\n\n$$\\frac{a}{b}$$'} />,
    );
    await waitFor(() => expect(container.querySelectorAll('.katex')).toHaveLength(3));
    expect(container.querySelector('li strong .katex')).not.toBeNull();
    expect(container.querySelector('td .katex')).not.toBeNull();
    expect(container.querySelectorAll('.math-display')).toHaveLength(1);
  });

  it('that are not valid show what was written', async () => {
    const { container } = render(<Markdown text={'$x^2$ e $$\\frac{1$$'} />);
    await waitFor(() => expect(container.querySelector('.katex')).not.toBeNull());
    expect(screen.getByText('$$\\frac{1$$')).toBeInTheDocument();
  });

  it('never replace money, code or HTML', () => {
    const { container } = render(<Markdown text={'R$ 10 e R$ 20\n\n    $x$\n\n<div>$y$</div>'} />);
    expect(container.querySelector('.math')).toBeNull();
    expect(container).toHaveTextContent('R$ 10 e R$ 20');
    expect(container.querySelector('pre')).toHaveTextContent('$x$');
    expect(container).toHaveTextContent('<div>$y$</div>');
  });
});
