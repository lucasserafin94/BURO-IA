export interface ThinkSplit {
  /** Model reasoning (inside <think>…</think>), if any. */
  thinking: string;
  /** Visible answer. */
  answer: string;
  /** True while the reasoning block is still open (streaming). */
  thinkingOpen: boolean;
}

/** Separates reasoning blocks from the answer; tolerant of partial streams. */
export function splitThinking(content: string): ThinkSplit {
  let thinking = '';
  let answer = '';
  let rest = content;
  let thinkingOpen = false;
  for (;;) {
    const start = rest.indexOf('<think>');
    if (start === -1) {
      answer += rest;
      break;
    }
    answer += rest.slice(0, start);
    const afterOpen = rest.slice(start + '<think>'.length);
    const end = afterOpen.indexOf('</think>');
    if (end === -1) {
      thinking += afterOpen;
      thinkingOpen = true;
      break;
    }
    thinking += afterOpen.slice(0, end);
    rest = afterOpen.slice(end + '</think>'.length);
  }
  return { thinking: thinking.trim(), answer: answer.trim(), thinkingOpen };
}
