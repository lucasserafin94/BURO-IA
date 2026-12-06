import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { FollowLatest } from './FollowLatest';

afterEach(() => vi.unstubAllGlobals());

it('holds the reading position when new content arrives and resumes following after the jump', () => {
  let resize: () => void = () => {};
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(callback: () => void) {
        resize = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  render(
    <FollowLatest label="Mensagens" latestLabel="Ir para a última">
      Histórico
    </FollowLatest>,
  );
  const viewport = screen.getByLabelText('Mensagens');
  let height = 900;
  Object.defineProperties(viewport, {
    clientHeight: { value: 300 },
    scrollHeight: { get: () => height },
  });
  act(resize);
  expect(viewport.scrollTop).toBe(900);

  viewport.scrollTop = 240;
  fireEvent.scroll(viewport);
  height = 1200;
  act(resize);
  expect(viewport.scrollTop).toBe(240);

  fireEvent.click(screen.getByRole('button', { name: 'Ir para a última' }));
  expect(viewport.scrollTop).toBe(1200);
  expect(screen.queryByRole('button')).not.toBeInTheDocument();
  height = 1500;
  act(resize);
  expect(viewport.scrollTop).toBe(1500);
});
