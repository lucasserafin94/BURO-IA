import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DiffView, diffStats, parseDiff } from './DiffView';

const DIFF =
  '--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,3 +1,3 @@\n fn main() {\n-    println!("oi");\n+    println!("olá");\n }\n';

describe('DiffView', () => {
  it('counts and colors the changed lines', () => {
    const lines = parseDiff(DIFF);
    expect(diffStats(lines)).toEqual({ added: 1, removed: 1 });
    expect(lines.filter((l) => l.kind === 'file')).toHaveLength(2);
  });

  it('opens folded and shows the lines on click', async () => {
    render(<DiffView diff={DIFF} />);
    expect(screen.queryByLabelText('Mudanças no arquivo')).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: /Ver mudanças/ }));
    expect(screen.getByLabelText('Mudanças no arquivo').textContent).toContain('+    println!("olá");');
  });
});
