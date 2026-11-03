import { describe, expect, it } from 'vitest';
import { useUi } from './ui';

describe('side panels', () => {
  it('"Painel" brings the info panel forward when the activity covers it', () => {
    useUi.setState({ panelOpen: true, browserOpen: false, activityOpen: false });
    useUi.getState().showActivity('c1');
    useUi.getState().toggleInfoPanel();
    const s = useUi.getState();
    expect(s.activityOpen).toBe(false);
    expect(s.activityConversationId).toBeNull();
    // It was already "open" underneath: it must stay open, not be toggled off.
    expect(s.panelOpen).toBe(true);
    useUi.getState().toggleInfoPanel();
    expect(useUi.getState().panelOpen).toBe(false);
  });

  it('the activity panel follows the conversation that is working', () => {
    useUi.setState({ activeConversationId: 'c2' });
    useUi.getState().showActivity('c1');
    expect(useUi.getState().activityConversationId).toBe('c1');
    useUi.getState().setActivityOpen(false);
    expect(useUi.getState().activityConversationId).toBeNull();
  });

  it('switching conversation drops the pinned activity of the previous one', () => {
    useUi.getState().showActivity('c1');
    useUi.getState().setActiveConversation('c2');
    expect(useUi.getState().activityConversationId).toBeNull();
  });
});
