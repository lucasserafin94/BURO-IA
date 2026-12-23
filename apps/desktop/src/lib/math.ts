// Finds the formulas of an answer before Markdown reads it. Markdown eats the
// backslashes of `\(` and turns `_`, `*` and `=` lines inside a formula into
// formatting, so each one leaves the text and a mark stays in its place.

export interface Formula {
  tex: string;
  display: boolean;
  /** As it was written, delimiters included: shown until it is drawn, or if it cannot be. */
  source: string;
}

/** The mark: private-use characters, which Markdown treats as part of a word. */
const mark = (index: number) => `\uE000${index}\uE001`;
const MARK = /\uE000(\d+)\uE001/;

const FENCE = /(?:[ \t>]|[-*+] |\d+[.)] )*(?:(`{3,})[^`\n]*|(~{3,})[^\n]*)(?:\n|$)/y;
/** A bare address, or the `](target)` of a link: a `$` in there is not a formula. */
const ADDRESS = /https?:\/\/[^\s<>)]*|\]\([^()\n]*(?:\([^()\n]*\)[^()\n]*)*\)/y;
const MAX_FORMULA = 5000;

function matchAt(re: RegExp, text: string, at: number): RegExpExecArray | null {
  re.lastIndex = at;
  return re.exec(text);
}

function fenceEnd(text: string, at: number, fence: RegExpExecArray): number {
  const run = fence[1] ?? fence[2] ?? '';
  const close = new RegExp(`^[ \\t>]*${run.charAt(0)}{${run.length},}[ \\t]*$`, 'gm');
  close.lastIndex = at + fence[0].length;
  return close.exec(text) ? close.lastIndex : text.length;
}

/** Where the `code` that starts here ends, or just its opening when nothing closes it. */
function codeEnd(text: string, at: number): number {
  const run = /`+/.exec(text.slice(at))?.[0].length ?? 1;
  const next = /`+|\n[ \t]*(?=\n)/g;
  next.lastIndex = at + run;
  for (let m = next.exec(text); m; m = next.exec(text)) {
    if (!m[0].startsWith('`')) break;
    if (m[0].length === run) return next.lastIndex;
  }
  return at + run;
}

/** Escaped brackets, prices and shell variables use the same signs: only what reads like math is math. */
function readsLikeMath(tex: string): boolean {
  const t = tex.trim();
  if (!t || t.length > MAX_FORMULA || t.includes('`') || t.endsWith('=')) return false;
  if (/\\[a-zA-Z]|[=^_]/.test(t)) return true;
  // Words make it a sentence.
  return !/\p{Ll}{4,}|[À-ÖØ-öø-ÿ]|\p{L}{2,}\s|\s\p{L}{2,}/u.test(t);
}

/** Where the `$…$` that starts here closes, by rules that leave "R$ 10 e R$ 20" and "$HOME:$PATH" alone. */
function dollarClose(text: string, at: number): number {
  if (/[\p{L}\p{N}]/u.test(text.charAt(at - 1)) || /^\s?$/.test(text.charAt(at + 1))) return -1;
  let end = at + 1;
  while (end < text.length && text[end] !== '$' && text[end] !== '\n') end += text[end] === '\\' ? 2 : 1;
  if (text[end] !== '$' || /\s/.test(text.charAt(end - 1))) return -1;
  const after = text.slice(end + 1, end + 3);
  if (/^[\p{L}\p{N}$]/u.test(after)) return -1;
  // The next price: "$5 a US$ 10".
  if (/[A-Z]/.test(text.charAt(end - 1)) && /^\s\d/.test(after)) return -1;
  return end;
}

function formulaAt(text: string, at: number): { formula: Formula; end: number } | null {
  const opening = text.slice(at, at + 2);
  const bracket = opening === '\\[';
  const display = bracket || opening === '$$';
  let size = 2;
  let close: number;
  if (display) close = text.indexOf(bracket ? '\\]' : '$$', at + 2);
  else if (opening === '\\(') close = text.indexOf('\\)', at + 2);
  else if (opening.startsWith('$')) {
    size = 1;
    close = dollarClose(text, at);
  } else return null;
  if (close < 0) return null;

  let tex = text.slice(at + size, close);
  if (!readsLikeMath(tex)) return null;
  // "\[1\]" and "\[x\]" are escaped brackets: a reference, a checkbox.
  if (bracket && /^\s*(\d+|[xX])\s*$/.test(tex)) return null;
  const line = text.slice(text.lastIndexOf('\n', at - 1) + 1, at);
  // The cells of a table are not one formula.
  if (size === 1 && /^\s*\|/.test(line) && /[^\\]\|/.test(tex)) return null;
  if (/^\s*>/.test(line)) tex = tex.replace(/\n[ \t]*>[ \t]?/g, '\n');
  const end = close + size;
  return { formula: { tex: tex.trim(), display, source: text.slice(at, end) }, end };
}

/** The text with a mark in the place of each formula, and the formulas in order. */
export function extractMath(text: string): { text: string; formulas: Formula[] } {
  const formulas: Formula[] = [];
  if (!/\$|\\[([]/.test(text)) return { text, formulas };
  let out = '';
  let i = 0;
  while (i < text.length) {
    const c = text.charAt(i);
    const fence = i === 0 || text[i - 1] === '\n' ? matchAt(FENCE, text, i) : null;
    let end = i + 1;
    if (fence) end = fenceEnd(text, i, fence);
    else if (c === '`') end = codeEnd(text, i);
    else if (c === 'h' || c === ']') end = i + (matchAt(ADDRESS, text, i)?.[0].length ?? 1);
    else if (c === '$' || c === '\\') {
      const found = formulaAt(text, i);
      if (found) {
        out += mark(formulas.length);
        formulas.push(found.formula);
        i = found.end;
        continue;
      }
      // An escaped character, or a run of `$` that opens nothing.
      if (c === '\\') end = i + 2;
      else while (text[end] === '$') end++;
    }
    out += text.slice(i, end);
    i = end;
  }
  return { text: out, formulas };
}

/** The part of a Markdown tree (hast) used here. */
export interface TreeNode {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: TreeNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
}

/** Whether a code block of the source ends with its own fence (not cut, not still being written). */
export function isClosedFence(block: string): boolean {
  const run = /^(`{3,}|~{3,})/.exec(block)?.[0];
  return !!run && new RegExp(`\\n[ \\t>]*${run.charAt(0)}{${run.length},}[ \\t]*$`).test(block);
}

/** Class of the code of a finished block with a language: it can be coloured. */
export const COLOURABLE = 'colourable';

/**
 * Puts the formulas back in the tree Markdown made, as elements; inside code,
 * raw HTML and attributes, as the text they were. With `finished`, it also
 * marks the code blocks that can be coloured.
 */
export function finishTree(tree: TreeNode, source: string, formulas: Formula[], finished: boolean) {
  const asText = (value: string) =>
    value.replace(new RegExp(MARK, 'g'), (found, index: string) => formulas[Number(index)]?.source ?? found);

  const split = (value: string): TreeNode[] =>
    // Odd places are the numbers of the marks.
    value.split(MARK).flatMap((part, i): TreeNode[] => {
      if (i % 2 === 0) return part ? [{ type: 'text', value: part }] : [];
      const formula = formulas[Number(part)];
      if (!formula) return [];
      return [
        {
          type: 'element',
          tagName: 'span',
          properties: { className: formula.display ? ['math', 'math-display'] : ['math'], dataTex: formula.tex },
          children: [{ type: 'text', value: formula.source }],
        },
      ];
    });

  const walk = (node: TreeNode, inCode: boolean) => {
    node.children = node.children?.flatMap((child) => {
      if (child.type === 'text' && !inCode) return MARK.test(child.value ?? '') ? split(child.value ?? '') : [child];
      if (child.value !== undefined) child.value = asText(child.value);
      for (const [name, value] of Object.entries(child.properties ?? {})) {
        if (typeof value === 'string' && child.properties) child.properties[name] = asText(value);
      }
      const { start, end } = child.position ?? {};
      if (finished && child.tagName === 'pre' && isClosedFence(source.slice(start?.offset ?? 0, end?.offset ?? 0))) {
        const code = child.children?.[0];
        const language = code?.properties?.className;
        if (code?.properties && Array.isArray(language)) code.properties.className = [...language, COLOURABLE];
      }
      walk(child, inCode || child.tagName === 'code');
      return [child];
    });
  };
  walk(tree, false);
}
