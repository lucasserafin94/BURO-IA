import { memo, useEffect, useState } from 'react';

/** A formula of an answer. Until it is drawn, or when it is not valid, what was written shows. */
export const Formula = memo(function Formula({
  tex,
  display,
  source,
}: {
  tex: string;
  display: boolean;
  source: string;
}) {
  const [html, setHtml] = useState<string | null>(null);
  useEffect(() => {
    let left = false;
    import('../lib/katex')
      .then((m) => !left && setHtml(m.drawFormula(tex, display)))
      .catch(() => !left && setHtml(null));
    return () => {
      left = true;
    };
  }, [tex, display]);
  const className = display ? 'math math-display' : 'math';
  if (!html) return <span className={className}>{source}</span>;
  return <span className={className} dangerouslySetInnerHTML={{ __html: html }} />;
});
