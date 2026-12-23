import { memo, useEffect, useState, type ReactNode } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { ExternalLink } from './ExternalLink';
import { Formula } from './Formula';
import { Icon } from './Icon';
import { api, errorMessage } from '../lib/ipc';
import { protectBareNumbers } from '../lib/format';
import { COLOURABLE, extractMath, finishTree, type TreeNode } from '../lib/math';

const EXT: Record<string, string> = {
  python: 'py',
  py: 'py',
  javascript: 'js',
  js: 'js',
  typescript: 'ts',
  ts: 'ts',
  tsx: 'tsx',
  jsx: 'jsx',
  rust: 'rs',
  go: 'go',
  java: 'java',
  kotlin: 'kt',
  c: 'c',
  cpp: 'cpp',
  csharp: 'cs',
  cs: 'cs',
  ruby: 'rb',
  php: 'php',
  swift: 'swift',
  sql: 'sql',
  bash: 'sh',
  sh: 'sh',
  shell: 'sh',
  // Windows script types are saved as plain text (backend allowlist).
  powershell: 'txt',
  ps1: 'txt',
  html: 'html',
  css: 'css',
  json: 'json',
  yaml: 'yml',
  yml: 'yml',
  toml: 'toml',
  xml: 'xml',
  markdown: 'md',
  md: 'md',
  lua: 'lua',
  r: 'r',
  dart: 'dart',
  dockerfile: 'Dockerfile',
};

function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(textOf).join('');
  if (node && typeof node === 'object' && 'props' in node) {
    const props = (node as { props: { children?: ReactNode } }).props;
    return textOf(props.children);
  }
  return '';
}

/** The code coloured, or `null` while it is plain (not finished, not loaded yet, a language not known). */
function useColoured(code: string, lang: string, ready: boolean): string | null {
  const [done, setDone] = useState<{ code: string; html: string | null } | null>(null);
  useEffect(() => {
    if (!ready) return;
    let left = false;
    import('../lib/highlight')
      .then((m) => !left && setDone({ code, html: m.colourCode(code, lang) }))
      .catch(() => {});
    return () => {
      left = true;
    };
  }, [code, lang, ready]);
  return ready && done?.code === code ? done.html : null;
}

function CodeBlock({ children }: { children?: ReactNode }) {
  const [copied, setCopied] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [wrap, setWrap] = useState(false);
  const child = Array.isArray(children) ? children[0] : children;
  const className =
    child && typeof child === 'object' && 'props' in child
      ? ((child as { props: { className?: string } }).props.className ?? '')
      : '';
  const lang = /language-([\w+-]+)/.exec(className)?.[1] ?? '';
  const coloured = useColoured(textOf(children), lang, className.split(' ').includes(COLOURABLE));
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(textOf(children).replace(/\n$/, ''));
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };
  const download = async () => {
    const ext = EXT[lang.toLowerCase()] ?? 'txt';
    try {
      const name = ext === 'Dockerfile' ? 'Dockerfile' : `codigo.${ext}`;
      if (!(await api.saveTextFile(name, textOf(children).replace(/\n$/, '')))) return;
      setSaved('Salvo');
    } catch (e) {
      setSaved(errorMessage(e));
    }
    setTimeout(() => setSaved(null), 2500);
  };
  return (
    <div className={`codeblock${wrap ? ' wrap-lines' : ''}`}>
      <div className="codeblock-bar">
        <span>{lang || 'código'}</span>
        <span className="codeblock-actions">
          <button type="button" className="ghost-btn small" aria-pressed={wrap} onClick={() => setWrap((v) => !v)}>
            Quebrar linhas
          </button>
          <button type="button" className="ghost-btn small" onClick={() => void download()} aria-label="Baixar código">
            <Icon name="download" size={14} />
            {saved ?? 'Baixar'}
          </button>
          <button type="button" className="ghost-btn small" onClick={copy} aria-label="Copiar código">
            <Icon name={copied ? 'check' : 'copy'} size={14} />
            {copied ? 'Copiado' : 'Copiar'}
          </button>
        </span>
      </div>
      <pre>{coloured ? <code dangerouslySetInnerHTML={{ __html: coloured }} /> : children}</pre>
    </div>
  );
}

const components: Components = {
  pre: ({ children }) => <CodeBlock>{children}</CodeBlock>,
  table: ({ children }) => (
    <div className="markdown-table-scroll" role="region" aria-label="Tabela da resposta" tabIndex={0}>
      <table>{children}</table>
    </div>
  ),
  // Model output must not navigate the app webview: a link asks first and
  // opens in the person's browser. Remote images are not fetched.
  a: ({ children, href }) => (
    <ExternalLink url={href} text={textOf(children)}>
      {children}
    </ExternalLink>
  ),
  // Only formulas become spans with TeX; the rest are what Markdown made.
  span: ({ children, className, node }) => {
    const tex = node?.properties.dataTex;
    if (typeof tex !== 'string') return <span className={className}>{children}</span>;
    return <Formula tex={tex} display={!!className?.includes('math-display')} source={textOf(children)} />;
  },
  img: ({ alt }) => <span className="md-link">[imagem: {alt}]</span>,
};

/** `live`: the text is still being written, so its code is not coloured yet. */
export const Markdown = memo(function Markdown({ text, live = false }: { text: string; live?: boolean }) {
  const { text: source, formulas } = extractMath(text);
  const finish = () => (tree: TreeNode, file: { toString: () => string }) =>
    finishTree(tree, file.toString(), formulas, !live);
  return (
    <div className="markdown">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={[finish]} components={components}>
        {protectBareNumbers(source)}
      </ReactMarkdown>
    </div>
  );
});
