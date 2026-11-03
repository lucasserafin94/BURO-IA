import { describe, expect, it } from 'vitest';
import { useUi } from './ui';

describe('model chosen in the chat header', () => {
  it('stays with the conversation created from the new chat and comes back after switching', () => {
    useUi.setState({ activeConversationId: null, modelOverride: null, modelOverrides: {} });
    const ui = () => useUi.getState();
    ui().setModelOverride('qwen3-14b');
    // First message: the conversation is created and keeps the choice.
    ui().startConversation('c1');
    expect(ui().modelOverride).toBe('qwen3-14b');
    ui().setActiveConversation('c2');
    expect(ui().modelOverride).toBeNull();
    ui().setActiveConversation('c1');
    expect(ui().modelOverride).toBe('qwen3-14b');
    // The next new chat starts on auto.
    ui().setActiveConversation(null);
    expect(ui().modelOverride).toBeNull();
  });
});
