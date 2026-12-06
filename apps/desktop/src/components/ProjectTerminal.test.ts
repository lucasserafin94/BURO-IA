import { describe, expect, it } from 'vitest';
import { lineOf } from './ProjectTerminal';

describe('project terminal', () => {
  it('turns events into screen lines', () => {
    expect(lineOf({ event: 'line', data: { text: 'ok', stderr: false } })).toEqual({ text: 'ok', kind: 'out' });
    expect(lineOf({ event: 'line', data: { text: 'falhou', stderr: true } }).kind).toBe('err');
    expect(lineOf({ event: 'exit', data: { code: 0, stopped: false } }).text).toBe('Concluído.');
    expect(lineOf({ event: 'exit', data: { code: 1, stopped: false } }).text).toBe('Terminou com código 1.');
    expect(lineOf({ event: 'exit', data: { code: null, stopped: true } }).text).toBe('Comando interrompido.');
  });
});
