import { describe, expect, it } from 'vitest';
import { useChat } from './ui';

describe('chat stages', () => {
  it('keeps finished steps, in order, when the label changes or clears', () => {
    const c = useChat.getState();
    c.begin('c1', 'ola');
    c.started('c1', 'a1', 'm', 'llamaCpp');
    c.progress('c1', 'Carregando o modelo', null, null);
    c.progress('c1', 'Carregando o modelo', null, null);
    c.progress('c1', 'Lendo a conversa', null, null);
    c.progress('c1', '', null, null);
    const s = useChat.getState().streams.c1;
    expect(s?.doneStages.map((d) => d.label)).toEqual(['Carregando o modelo', 'Lendo a conversa']);
    expect(s?.progress).toBeNull();
  });
});
