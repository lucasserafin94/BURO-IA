import { useEffect, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import type { OutputView } from '@buro/shared-types';
import { api, errorMessage } from '../lib/ipc';
import { qk } from '../lib/chat';
import { Icon } from './Icon';

/** Files BURO shows inside the app: documents and plain text. */
const PREVIEWABLE = new Set([
  'docx',
  'docm',
  'xlsx',
  'xlsm',
  'pptx',
  'pptm',
  'pdf',
  'odt',
  'ods',
  'odp',
  'txt',
  'md',
  'csv',
  'tsv',
  'json',
  'log',
  'xml',
  'yaml',
  'yml',
  'toml',
  'ini',
  'html',
  'css',
  'js',
  'ts',
  'tsx',
  'jsx',
  'py',
  'rs',
  'go',
  'java',
  'c',
  'cpp',
  'h',
  'cs',
  'sql',
  'sh',
  'ps1',
]);

/** Documents made for people (Word, Excel, PowerPoint, PDF, OpenDocument). */
const DOCUMENTS = new Set(['docx', 'xlsx', 'pptx', 'pdf', 'odt', 'ods', 'odp']);

function extension(name: string): string {
  const i = name.lastIndexOf('.');
  return i < 0 ? '' : name.slice(i + 1).toLowerCase();
}

export function canPreview(fileName: string): boolean {
  return PREVIEWABLE.has(extension(fileName));
}

export function isDocument(fileName: string): boolean {
  return DOCUMENTS.has(extension(fileName));
}

export interface SheetView {
  name: string;
  rows: string[][];
}

/** "Planilha: nome" sections with "a | b" rows (the extractor's format) → grids. */
export function parseSheets(text: string): SheetView[] {
  const sheets: SheetView[] = [];
  let current: SheetView | null = null;
  for (const line of text.split('\n')) {
    const head = /^Planilha: (.*)$/.exec(line);
    if (head) {
      current = { name: head[1]?.trim() ?? '', rows: [] };
      sheets.push(current);
      continue;
    }
    if (!line.trim()) continue;
    if (!current) {
      current = { name: 'Planilha', rows: [] };
      sheets.push(current);
    }
    current.rows.push(line.split(' | ').map((c) => c.trim()));
  }
  return sheets;
}

export interface SlideView {
  number: number;
  lines: string[];
}

/** "Slide N:" sections → slides with their lines. */
export function parseSlides(text: string): SlideView[] {
  const slides: SlideView[] = [];
  for (const line of text.split('\n')) {
    const head = /^Slide (\d+):\s*(.*)$/.exec(line);
    if (head) {
      const rest = head[2]?.trim() ?? '';
      slides.push({ number: Number(head[1]), lines: rest ? [rest] : [] });
      continue;
    }
    const last = slides[slides.length - 1];
    if (line.trim() && last) last.lines.push(line.trim());
  }
  return slides;
}

function Sheets({ text }: { text: string }) {
  const sheets = parseSheets(text);
  const [tab, setTab] = useState(0);
  const sheet = sheets[Math.min(tab, sheets.length - 1)];
  if (!sheet) return <div className="muted small">A planilha está vazia.</div>;
  const width = Math.max(...sheet.rows.map((r) => r.length), 1);
  return (
    <>
      {sheets.length > 1 && (
        <div className="preview-tabs" role="tablist">
          {sheets.map((s, i) => (
            <button
              key={i}
              type="button"
              role="tab"
              aria-selected={i === tab}
              className={i === tab ? 'active' : ''}
              onClick={() => setTab(i)}
            >
              {s.name}
            </button>
          ))}
        </div>
      )}
      <div className="preview-grid-wrap">
        <table className="preview-grid">
          <tbody>
            {sheet.rows.map((row, r) => (
              <tr key={r} className={r === 0 ? 'head' : ''}>
                <th scope="row">{r + 1}</th>
                {Array.from({ length: width }, (_, c) => (
                  <td key={c}>{row[c] ?? ''}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

function Slides({ text }: { text: string }) {
  const slides = parseSlides(text);
  if (slides.length === 0) return <div className="muted small">A apresentação não tem texto.</div>;
  return (
    <div className="preview-slides">
      {slides.map((s) => (
        <div key={s.number} className="preview-slide">
          <span className="preview-slide-n">{s.number}</span>
          {s.lines.length === 0 ? (
            <div className="muted small">(sem texto)</div>
          ) : (
            <>
              <div className="preview-slide-title">{s.lines[0]}</div>
              {s.lines.slice(1).map((l, i) => (
                <div key={i} className="preview-slide-line">
                  {l}
                </div>
              ))}
            </>
          )}
        </div>
      ))}
    </div>
  );
}

/** The file inside BURO, without opening Office: text, sheets as grids, slides as cards. */
export function DocumentPreview({ output, onClose }: { output: OutputView; onClose: () => void }) {
  const { data, error, isLoading } = useQuery({
    queryKey: ['output-preview', output.id],
    queryFn: () => api.previewOutput(output.id),
    staleTime: 0,
    gcTime: 0,
  });
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const run = (p: Promise<unknown>) => {
    setActionError(null);
    p.catch((e: unknown) => setActionError(errorMessage(e)));
  };

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="preview-modal" role="dialog" aria-modal="true" aria-label={`Prévia de ${output.fileName}`}>
        <header className="preview-head">
          <Icon name="file" size={16} />
          <span className="preview-name" title={output.path}>
            {output.fileName}
          </span>
          <button type="button" className="ghost-btn small" onClick={() => run(api.openOutput(output.id))}>
            Abrir
          </button>
          <button
            type="button"
            className="ghost-btn small"
            onClick={() => run(api.saveAssetCopy(output.id, output.fileName))}
          >
            Baixar
          </button>
          <button type="button" className="icon-btn" onClick={onClose} aria-label="Fechar">
            <Icon name="x" />
          </button>
        </header>
        <div className="preview-body">
          {isLoading && <div className="muted small">Lendo o arquivo…</div>}
          {error && <div className="error-text">{errorMessage(error)}</div>}
          {data && data.kind === 'sheets' && <Sheets text={data.text} />}
          {data && data.kind === 'slides' && <Slides text={data.text} />}
          {data && data.kind === 'text' && <pre className="preview-text">{data.text}</pre>}
          {data?.truncated && (
            <div className="muted small preview-cut">A prévia mostra só o começo. Use "Abrir" para ver tudo.</div>
          )}
          {actionError && <div className="error-text">{actionError}</div>}
        </div>
      </div>
    </div>
  );
}

/** Documents an agent answer made ("fs_document"), ready to see, open or find. */
export function AnswerDocuments({ conversationId, messageId }: { conversationId: string; messageId: string }) {
  const { data } = useQuery({
    queryKey: qk.outputs(conversationId),
    queryFn: () => api.listOutputs(conversationId),
  });
  const [open, setOpen] = useState<OutputView | null>(null);
  const docs = (data ?? []).filter((o) => o.messageId === messageId && o.exists && isDocument(o.fileName));
  if (docs.length === 0) return null;
  return (
    <div className="answer-files">
      {docs.map((d) => (
        <span key={d.id} className="file-chip">
          <Icon name="file" size={13} />
          <span className="file-chip-name">{d.fileName}</span>
          <button type="button" className="ghost-btn small" onClick={() => setOpen(d)}>
            Ver
          </button>
          <button type="button" className="ghost-btn small" onClick={() => void api.openOutput(d.id)}>
            Abrir
          </button>
          <button type="button" className="ghost-btn small" onClick={() => void api.revealOutput(d.id)}>
            Pasta
          </button>
        </span>
      ))}
      {open && <DocumentPreview output={open} onClose={() => setOpen(null)} />}
    </div>
  );
}
