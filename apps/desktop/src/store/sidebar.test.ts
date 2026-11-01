import { describe, expect, it } from 'vitest';
import { useUi } from './ui';

describe('sidebar toggle', () => {
  it('hides and shows the conversation list and remembers it', () => {
    const start = useUi.getState().sidebarOpen;
    useUi.getState().toggleSidebar();
    expect(useUi.getState().sidebarOpen).toBe(!start);
    expect(localStorage.getItem('buro.sidebarOpen')).toBe(start ? '0' : '1');
    useUi.getState().toggleSidebar();
    expect(useUi.getState().sidebarOpen).toBe(start);
  });
});
