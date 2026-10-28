import { describe, expect, it } from 'vitest';
import { splitThinking } from './think';

describe('splitThinking', () => {
  it('returns plain answers untouched', () => {
    expect(splitThinking('Olá!')).toEqual({ thinking: '', answer: 'Olá!', thinkingOpen: false });
  });

  it('separates closed reasoning blocks', () => {
    expect(splitThinking('<think>hmm</think>\nResposta')).toEqual({
      thinking: 'hmm',
      answer: 'Resposta',
      thinkingOpen: false,
    });
  });

  it('handles an open block while streaming', () => {
    const r = splitThinking('<think>ainda pensando');
    expect(r.thinkingOpen).toBe(true);
    expect(r.answer).toBe('');
    expect(r.thinking).toBe('ainda pensando');
  });
});
