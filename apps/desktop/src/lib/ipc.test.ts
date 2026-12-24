import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: unknown = null;
  },
}));

import libRs from '../../src-tauri/src/lib.rs?raw';
import { api } from './ipc';

const mocked = vi.mocked(invoke);

// The webview must never choose filesystem paths: file commands only send a
// suggested file name and the backend opens the native dialog.
describe('file commands send no paths', () => {
  beforeEach(() => {
    mocked.mockReset();
    mocked.mockResolvedValue(true);
  });

  it('saveTextFile sends a suggested name', async () => {
    await api.saveTextFile('codigo.py', 'print(1)');
    expect(mocked).toHaveBeenCalledWith('save_text_file', { suggestedName: 'codigo.py', content: 'print(1)' });
  });

  it('saveAssetCopy sends a suggested name', async () => {
    await api.saveAssetCopy('a1', 'img.png');
    expect(mocked).toHaveBeenCalledWith('save_asset_copy', { id: 'a1', suggestedName: 'img.png' });
  });

  it('exportConversation sends no path', async () => {
    await api.exportConversation('c1', 'markdown');
    expect(mocked).toHaveBeenCalledWith('export_conversation', { id: 'c1', format: 'markdown' });
  });

  it('attachments are picked or dropped natively', async () => {
    mocked.mockResolvedValue([]);
    await api.pickAttachments();
    await api.attachDroppedFiles();
    expect(mocked).toHaveBeenNthCalledWith(1, 'pick_attachments');
    expect(mocked).toHaveBeenNthCalledWith(2, 'attach_dropped_files');
  });
});

it('a link goes to the backend, which checks it and opens the browser', async () => {
  mocked.mockReset();
  mocked.mockResolvedValue(null);
  await api.openExternalUrl('https://a.com/x');
  expect(mocked).toHaveBeenCalledWith('open_external_url', { url: 'https://a.com/x' });
});

// The scripts are run by hand, outside CI: a renamed command would go unseen there.
it('the window test scripts call only commands the app has', () => {
  const scripts = import.meta.glob<string>('../../../../scripts/e2e/*.js', {
    query: '?raw',
    import: 'default',
    eager: true,
  });
  const handlers = /generate_handler!\[([\s\S]*?)\n\s*\]/.exec(libRs)?.[1] ?? '';
  const known = new Set([...handlers.matchAll(/(\w+),/g)].map((m) => m[1]));
  const called = Object.values(scripts).flatMap((text) => [...text.matchAll(/\binvoke\(\s*'(\w+)'/g)].map((m) => m[1]));
  expect(called).toContain('patch_settings');
  expect(called.filter((c) => !known.has(c))).toEqual([]);
});

describe('text sent to the computer', () => {
  beforeEach(() => {
    mocked.mockReset();
    mocked.mockResolvedValue(null);
  });

  it('replaces half an emoji instead of breaking the JSON', async () => {
    await api.renameConversation('c1', 'a\ud800b 😀 \udc00');
    expect(mocked).toHaveBeenCalledWith('rename_conversation', { id: 'c1', title: 'a�b 😀 �' });
  });
});
