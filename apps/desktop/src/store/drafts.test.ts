import { beforeEach, describe, expect, it, vi } from 'vitest';

const KEY = 'buro.drafts';
const file = { id: 'f1', name: 'nota.txt', kind: 'text' as const, size: 10 };

/** The store as it is when the window opens. */
async function open() {
  vi.resetModules();
  return import('./drafts');
}
const saved = () => JSON.parse(localStorage.getItem(KEY) ?? '{}') as Record<string, Record<string, unknown>>;

beforeEach(() => localStorage.clear());

describe('drafts', () => {
  it('come back after closing, without the files (the computer drops those)', async () => {
    let m = await open();
    m.useDrafts.getState().setLocalOnly('a', false);
    m.useDrafts.getState().update('a', { text: 'pela metade', keepWorking: true, agentMode: 'code' });
    m.useDrafts.getState().addFiles('a', [file]);
    m.flushDrafts();
    expect(saved().a).not.toHaveProperty('files');
    m = await open();
    expect(m.useDrafts.getState().drafts.a).toMatchObject({
      text: 'pela metade',
      keepWorking: true,
      agentMode: 'code',
      files: [],
    });
  });

  it('are saved by themselves a moment after typing', async () => {
    vi.useFakeTimers();
    const m = await open();
    m.useDrafts.getState().update('', { text: 'o' });
    m.useDrafts.getState().update('', { text: 'oi' });
    expect(localStorage.getItem(KEY)).toBeNull();
    vi.advanceTimersByTime(600);
    expect(saved()['']?.text).toBe('oi');
    vi.useRealTimers();
  });

  it('of a "só local" conversation, or one not known yet, never reach the disk', async () => {
    const m = await open();
    const s = m.useDrafts.getState();
    s.update('x', { text: 'segredo' });
    m.flushDrafts();
    expect(localStorage.getItem(KEY)).toBeNull();
    s.setLocalOnly('x', false);
    m.flushDrafts();
    expect(saved().x?.text).toBe('segredo');
    // Marked now: what was saved leaves at once, and the box keeps it.
    s.setLocalOnly('x', true);
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(m.useDrafts.getState().drafts.x?.text).toBe('segredo');
  });

  it('of the new chat go to the conversation created, and so does what was on its way', async () => {
    const m = await open();
    const late = m.draftTarget('');
    m.useDrafts.getState().update('', { text: 'plano' });
    expect(late()).toBe('');
    m.useDrafts.getState().moveNewChatTo('c1');
    m.useDrafts.getState().moveNewChatTo('c2');
    expect(late()).toBe('c1');
    expect(m.useDrafts.getState().drafts.c1?.text).toBe('plano');
    expect(m.useDrafts.getState().drafts['']).toBeUndefined();
  });

  it('go away with the conversation, and nothing late brings them back', async () => {
    const m = await open();
    const s = m.useDrafts.getState();
    s.setLocalOnly('a', false);
    s.update('a', { text: 'x' });
    s.addFiles('a', [file]);
    m.flushDrafts();
    expect(s.discard('a')).toEqual([file]);
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(s.addFiles('a', [file])).toBe(false);
    expect(m.useDrafts.getState().drafts.a).toBeUndefined();
  });

  it('keep the newest 30 on disk, each up to the size of a message', async () => {
    const m = await open();
    const s = m.useDrafts.getState();
    const now = vi.spyOn(Date, 'now');
    for (let i = 0; i < 35; i++) {
      now.mockReturnValue(1000 + i);
      s.setLocalOnly(`c${i}`, false);
      s.update(`c${i}`, { text: 'y'.repeat(i === 34 ? 100_050 : 1) });
    }
    now.mockRestore();
    m.flushDrafts();
    expect(Object.keys(saved())).toHaveLength(30);
    expect(saved().c0).toBeUndefined();
    expect(saved().c34?.text).toHaveLength(100_000);
  });

  it('keep an old text on disk before a newer choice of mode alone', async () => {
    const m = await open();
    const s = m.useDrafts.getState();
    const now = vi.spyOn(Date, 'now').mockReturnValue(1);
    s.setLocalOnly('escrito', false);
    s.update('escrito', { text: 'não mandei' });
    for (let i = 0; i < 30; i++) {
      now.mockReturnValue(1000 + i);
      s.setLocalOnly(`m${i}`, false);
      s.update(`m${i}`, { agentMode: 'code' });
    }
    now.mockRestore();
    m.flushDrafts();
    expect(Object.keys(saved())).toHaveLength(30);
    expect(saved().escrito?.text).toBe('não mandei');
  });

  it('ignore storage that is damaged', async () => {
    localStorage.setItem(KEY, '{nada');
    expect((await open()).useDrafts.getState().drafts).toEqual({});
    localStorage.setItem(KEY, JSON.stringify({ a: null, b: { text: 3 }, c: { text: 'ok', agentMode: 'root' } }));
    const { drafts } = (await open()).useDrafts.getState();
    expect(Object.keys(drafts)).toEqual(['c']);
    expect(drafts.c?.agentMode).toBe('auto');
  });
});
