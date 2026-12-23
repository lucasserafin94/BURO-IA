// Loaded only when an answer has a formula. The fonts and the style come in the app's own files.
import 'katex/dist/katex.min.css';
import katex from 'katex';

/** The formula as HTML (with MathML for screen readers), or `null` when it is not valid TeX. */
export function drawFormula(tex: string, display: boolean): string | null {
  try {
    // `trust` stays off: a formula never brings links, images or HTML of its own.
    return katex.renderToString(tex, {
      displayMode: display,
      strict: 'ignore',
      trust: false,
      maxSize: 20,
      maxExpand: 500,
    });
  } catch {
    return null;
  }
}
