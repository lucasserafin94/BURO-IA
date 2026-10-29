import { beforeEach, describe, expect, it } from 'vitest';
import { formatElapsed } from './Activity';
import { useChat } from '../store/ui';

describe('activity', () => {
  beforeEach(() => useChat.setState({ streams: {} }));

  it('formats elapsed time', () => {
    expect(formatElapsed(4200)).toBe('4 s');
    expect(formatElapsed(72_000)).toBe('1 min 12 s');
  });

  it('keeps the start time and clears empty progress labels', () => {
    const chat = useChat.getState();
    chat.begin('c', 'Oi');
    const t0 = useChat.getState().streams.c?.startedAt;
    expect(t0).toBeTypeOf('number');
    chat.started('c', 'a1', 'qwen3:8b', 'ollama');
    expect(useChat.getState().streams.c?.startedAt).toBe(t0);
    expect(useChat.getState().streams.c?.runtime).toBe('ollama');
    chat.progress('c', 'Pesquisando na web', null, null);
    expect(useChat.getState().streams.c?.progress?.label).toBe('Pesquisando na web');
    chat.progress('c', '', null, null);
    expect(useChat.getState().streams.c?.progress).toBeNull();
  });
});
