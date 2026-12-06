import { beforeEach, describe, expect, it } from 'vitest';
import type { Message } from '@buro/shared-types';
import { applyRevision, cleanReply, replyTo, revisionPrompt, titleOf, useCanvas } from './canvas';

const msg = (id: string, role: 'user' | 'assistant', content: string, status = 'complete'): Message =>
  ({ id, conversationId: 'c', role, content, status, createdAt: '', execution: null, meta: null }) as Message;

describe('canvas', () => {
  beforeEach(() => {
    localStorage.clear();
    useCanvas.setState({ openFor: null, docs: {} });
  });

  it('asks for the new text only, with the part to rewrite', () => {
    const p = revisionPrompt('deixe mais formal', 'oi gente', true);
    expect(p.startsWith('deixe mais formal')).toBe(true);
    expect(p).toContain('o trecho abaixo');
    expect(p).toContain('<<<\noi gente\n>>>');
  });

  it('cleans what models wrap around the text', () => {
    expect(cleanReply('```markdown\n# Título\n\nTexto\n```')).toBe('# Título\n\nTexto');
    expect(cleanReply('<<<\nnovo\n>>>')).toBe('novo');
    expect(cleanReply('Aqui está o texto revisado:\nLinha 1\nLinha 2')).toBe('Linha 1\nLinha 2');
    expect(cleanReply('Texto normal: com dois pontos\nfim\nmais')).toBe('Texto normal: com dois pontos\nfim\nmais');
  });

  it('replaces only the selection, or everything', () => {
    expect(applyRevision('um dois três', [3, 7], 'DOIS')).toBe('um DOIS três');
    expect(applyRevision('velho', null, 'novo')).toBe('novo');
  });

  it("waits for BURO's complete answer after the request", () => {
    const pending = { selection: null, knownIds: ['1', '2'] };
    const before = [msg('1', 'user', 'a'), msg('2', 'assistant', 'b')];
    expect(replyTo(pending, before)).toBeNull();
    const streaming = [...before, msg('3', 'user', 'pedido'), msg('4', 'assistant', 'parcial', 'streaming')];
    expect(replyTo(pending, streaming)).toBeNull();
    const done = [...before, msg('3', 'user', 'pedido'), msg('4', 'assistant', 'final')];
    expect(replyTo(pending, done)?.content).toBe('final');
  });

  it('keeps versions for undo and redo, and the draft across restarts', () => {
    const c = useCanvas.getState();
    c.openWith('c1', '# Plano\n\nv1');
    expect(useCanvas.getState().docs.c1?.title).toBe('Plano');
    c.setText('c1', 'v2', true);
    c.setText('c1', 'v2 mais', false);
    c.undo('c1');
    expect(useCanvas.getState().docs.c1?.text).toBe('# Plano\n\nv1');
    c.redo('c1');
    expect(useCanvas.getState().docs.c1?.text).toBe('v2 mais');
    // A new window: the draft comes back from storage.
    useCanvas.setState({ openFor: null, docs: {} });
    expect(useCanvas.getState().reopen('c1')).toBe(true);
    expect(useCanvas.getState().docs.c1?.text).toBe('v2 mais');
    c.discard('c1');
    expect(useCanvas.getState().reopen('c1')).toBe(false);
  });

  it('titles come from the first heading or the first words', () => {
    expect(titleOf('texto\n## Seção\n')).toBe('Seção');
    expect(titleOf('um dois três quatro cinco seis sete')).toBe('um dois três quatro cinco seis');
    expect(titleOf('   ')).toBe('Canvas');
  });
});
