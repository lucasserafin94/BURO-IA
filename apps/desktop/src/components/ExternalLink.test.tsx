import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import { api } from '../lib/ipc';
import { claimedHost, webHost } from './ExternalLink';
import { Markdown } from './Markdown';

const open = vi.spyOn(api, 'openExternalUrl');

describe('links of an answer', () => {
  beforeEach(() => {
    open.mockReset();
    open.mockResolvedValue(null);
  });

  it('ask first, showing the site, and open only after the yes', async () => {
    render(<Markdown text="Veja [a página](https://pt.wikipedia.org/wiki/Gato?x=1)." />);
    await userEvent.click(screen.getByRole('link', { name: 'a página' }));
    const dialog = screen.getByRole('dialog', { name: 'Abrir pt.wikipedia.org' });
    expect(dialog).toHaveTextContent('https://pt.wikipedia.org/wiki/Gato?x=1');
    expect(open).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Abrir no navegador' }));
    expect(open).toHaveBeenCalledExactlyOnceWith('https://pt.wikipedia.org/wiki/Gato?x=1');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('open nothing when cancelled', async () => {
    render(<Markdown text="[a](https://a.com)" />);
    await userEvent.click(screen.getByRole('link'));
    await userEvent.click(screen.getByRole('button', { name: 'Cancelar' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(open).not.toHaveBeenCalled();
  });

  it('work with the keyboard and copy the address', async () => {
    const user = userEvent.setup();
    render(<Markdown text="[a](https://a.com/b)" />);
    await user.tab();
    await user.keyboard('{Enter}');
    await user.click(screen.getByRole('button', { name: 'Copiar endereço' }));
    expect(await navigator.clipboard.readText()).toBe('https://a.com/b');
    expect(open).not.toHaveBeenCalled();
  });

  it('say why a link did not open and stay there', async () => {
    open.mockRejectedValue({ code: 'open_failed', message: 'Não consegui abrir o navegador.' });
    render(<Markdown text="[a](https://a.com)" />);
    await userEvent.click(screen.getByRole('link'));
    await userEvent.click(screen.getByRole('button', { name: 'Abrir no navegador' }));
    expect(await screen.findByText('Não consegui abrir o navegador.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Abrir no navegador' })).toBeEnabled();
  });

  it('warn when the text names another site', async () => {
    render(<Markdown text="[https://banco.com.br/entrar](https://golpe.example/entrar)" />);
    await userEvent.click(screen.getByRole('link'));
    expect(screen.getByRole('alert')).toHaveTextContent('diz banco.com.br, mas ele abre golpe.example');
  });

  it('never navigate the app: no href, and other schemes and images stay text', () => {
    const { container } = render(
      <Markdown
        text={
          '[a](https://a.com) [b](file:///C:/x.exe) [c](javascript:alert(1)) [d](#topo) ![foto](https://a.com/f.png)'
        }
      />,
    );
    expect(screen.getAllByRole('link')).toHaveLength(1);
    expect(container.querySelector('a, img')).toBeNull();
    expect(screen.getByText('[imagem: foto]')).toBeInTheDocument();
  });
});

describe('webHost', () => {
  it('accepts only http and https, and shows the real form of a look-alike', () => {
    expect(webHost('http://localhost:3000/a')).toBe('localhost');
    expect(webHost('https://аpple.com/')).toBe('xn--pple-43d.com');
    for (const u of [undefined, '', 'www.a.com', 'mailto:a@b.com', 'file:///c:/x', 'ms-settings:privacy']) {
      expect(webHost(u)).toBeNull();
    }
  });
});

describe('claimedHost', () => {
  it('notices another site, not a name that looks like one', () => {
    expect(claimedHost('www.banco.com', 'golpe.net')).toBe('banco.com');
    expect(claimedHost('banco.com/entrar', 'golpe.net')).toBe('banco.com');
    expect(claimedHost('wikipedia.org', 'pt.wikipedia.org')).toBeNull();
    expect(claimedHost('https://www.a.com', 'a.com')).toBeNull();
    expect(claimedHost('Node.js', 'nodejs.org')).toBeNull();
    expect(claimedHost('a documentação', 'a.com')).toBeNull();
    // "banco.com" inside another site's name is still another site.
    expect(claimedHost('banco.com', 'banco.com.golpe.net')).toBe('banco.com');
  });
});
