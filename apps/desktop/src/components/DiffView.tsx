import { useState } from 'react';

export type DiffLine = { kind: 'add' | 'del' | 'ctx' | 'hunk' | 'file'; text: string };

/** A unified diff split into lines the view can color. */
export function parseDiff(diff: string): DiffLine[] {
  return diff
    .split('\n')
    .filter((l, i, all) => !(i === all.length - 1 && l === ''))
    .map((text): DiffLine => {
      if (text.startsWith('+++') || text.startsWith('---')) return { kind: 'file', text };
      if (text.startsWith('@@')) return { kind: 'hunk', text };
      if (text.startsWith('+')) return { kind: 'add', text };
      if (text.startsWith('-')) return { kind: 'del', text };
      return { kind: 'ctx', text };
    });
}

/** "+3 −1": lines added and removed. */
export function diffStats(lines: DiffLine[]): { added: number; removed: number } {
  return {
    added: lines.filter((l) => l.kind === 'add').length,
    removed: lines.filter((l) => l.kind === 'del').length,
  };
}

/** The lines a step changed in a project file, folded by default. */
export function DiffView({ diff }: { diff: string }) {
  const [open, setOpen] = useState(false);
  const lines = parseDiff(diff);
  const { added, removed } = diffStats(lines);
  return (
    <div className="diff-view">
      <button type="button" className="diff-toggle" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <span className="diff-add">+{added}</span> <span className="diff-del">−{removed}</span>{' '}
        {open ? 'Ocultar mudanças' : 'Ver mudanças'}
      </button>
      {open && (
        <pre className="diff-lines" aria-label="Mudanças no arquivo">
          {lines
            .filter((l) => l.kind !== 'file')
            .map((l, i) => (
              <span key={i} className={`diff-line diff-${l.kind}`}>
                {l.text || ' '}
                {'\n'}
              </span>
            ))}
        </pre>
      )}
    </div>
  );
}
