import { create } from 'zustand';
import type { StagedAttachment } from '@buro/shared-types';

export type AgentMode = 'auto' | 'computer' | 'code';

/** What is in the message box of one conversation, not sent yet. */
export interface Draft {
  text: string;
  files: StagedAttachment[];
  keepWorking: boolean;
  agentMode: AgentMode;
  updatedAt: number;
}

const KEY = 'buro.drafts';
/** Drafts and characters kept on disk (the message box itself takes 100k). */
const MAX_DRAFTS = 30;
const MAX_CHARS = 100_000;
const SAVE_AFTER_MS = 500;
/** The conversation not created yet. */
export const NEW_CHAT = '';

export const EMPTY_DRAFT: Draft = { text: '', files: [], keepWorking: false, agentMode: 'auto', updatedAt: 0 };

const MODES: AgentMode[] = ['auto', 'computer', 'code'];

/** Whether something was written or attached (a mode alone is not a draft). */
export const hasDraft = (d: Draft | undefined): boolean => !!d && (d.text.trim() !== '' || d.files.length > 0);

function readDrafts(): Record<string, Draft> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? '{}');
    if (!saved || typeof saved !== 'object' || Array.isArray(saved)) return {};
    const drafts: Record<string, Draft> = {};
    for (const [id, value] of Object.entries(saved)) {
      if (!value || typeof value !== 'object') continue;
      const v = value as Record<string, unknown>;
      if (typeof v.text !== 'string') continue;
      drafts[id] = {
        text: v.text,
        // The computer drops files not sent when it closes: none to show.
        files: [],
        keepWorking: v.keepWorking === true,
        agentMode: MODES.find((m) => m === v.agentMode) ?? 'auto',
        updatedAt: typeof v.updatedAt === 'number' ? v.updatedAt : 0,
      };
    }
    return drafts;
  } catch {
    return {};
  }
}

function writeDrafts(state: Pick<DraftStore, 'drafts' | 'onDisk'>) {
  const written = (d: Draft) => Number(d.text.trim() !== '');
  let kept = Object.entries(state.drafts)
    .filter(([id, d]) => state.onDisk[id] && (d.text.trim() || d.keepWorking || d.agentMode !== 'auto'))
    // Something written never leaves to make room for a mode alone.
    .sort(([, a], [, b]) => written(b) - written(a) || b.updatedAt - a.updatedAt)
    .slice(0, MAX_DRAFTS)
    .map(([id, { text, keepWorking, agentMode, updatedAt }]) => [
      id,
      { text: text.slice(0, MAX_CHARS), keepWorking, agentMode, updatedAt },
    ]);
  for (;;) {
    try {
      if (kept.length === 0) localStorage.removeItem(KEY);
      else localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(kept)));
      return;
    } catch {
      // Storage full: the newest ones matter more. Unavailable: this session only.
      if (kept.length === 0) return;
      kept = kept.slice(0, Math.floor(kept.length / 2));
    }
  }
}

interface DraftStore {
  drafts: Record<string, Draft>;
  /**
   * Conversations whose draft may be saved on disk. One marked "só local"
   * keeps it in memory, and so does one not known to be otherwise yet.
   */
  onDisk: Record<string, boolean>;
  /** False when the conversation was deleted: nothing was kept. */
  update: (id: string, change: Partial<Draft> | ((d: Draft) => Partial<Draft>)) => boolean;
  addFiles: (id: string, files: StagedAttachment[]) => boolean;
  removeFile: (id: string, fileId: string) => void;
  /** Empties the box after sending; who does the work stays as chosen. */
  sent: (id: string) => void;
  /** The new chat became the conversation `id`: its draft goes along. */
  moveNewChatTo: (id: string) => void;
  /** The conversation was deleted: returns the files that were waiting there. */
  discard: (id: string) => StagedAttachment[];
  setLocalOnly: (id: string, localOnly: boolean) => void;
}

/** Deleted conversations: what still arrives for them (a slow file, a dictation) is dropped. */
const deleted = new Set<string>();
/** Whether the conversation was deleted while this window was open. */
export const isForgotten = (id: string): boolean => deleted.has(id);
/** The conversations the new chat became, in order. */
const newChats: string[] = [];

/**
 * Where something started now (choosing files, dictating) must land when it
 * is ready: the conversation on screen now, even if it is the new chat and
 * becomes a conversation in the meantime.
 */
export function draftTarget(id: string): () => string {
  const next = newChats.length;
  return () => (id === NEW_CHAT ? (newChats[next] ?? NEW_CHAT) : id);
}

function without<T>(record: Record<string, T>, id: string): Record<string, T> {
  return Object.fromEntries(Object.entries(record).filter(([k]) => k !== id));
}

const restored = readDrafts();

export const useDrafts = create<DraftStore>((set, get) => ({
  drafts: restored,
  onDisk: { ...Object.fromEntries(Object.keys(restored).map((id) => [id, true])), [NEW_CHAT]: true },
  update: (id, change) => {
    if (isForgotten(id)) return false;
    set((s) => {
      const cur = s.drafts[id] ?? EMPTY_DRAFT;
      const next = { ...cur, ...(typeof change === 'function' ? change(cur) : change), updatedAt: Date.now() };
      const blank = !next.text && next.files.length === 0 && !next.keepWorking && next.agentMode === 'auto';
      return { drafts: blank ? without(s.drafts, id) : { ...s.drafts, [id]: next } };
    });
    return true;
  },
  addFiles: (id, files) => get().update(id, (d) => ({ files: [...d.files, ...files] })),
  removeFile: (id, fileId) => void get().update(id, (d) => ({ files: d.files.filter((f) => f.id !== fileId) })),
  sent: (id) => void get().update(id, { text: '', files: [] }),
  moveNewChatTo: (id) => {
    newChats.push(id);
    set((s) => {
      const draft = s.drafts[NEW_CHAT];
      return {
        drafts: draft ? { ...without(s.drafts, NEW_CHAT), [id]: draft } : s.drafts,
        // Just created: nobody marked it "só local".
        onDisk: { ...s.onDisk, [id]: true },
      };
    });
  },
  discard: (id) => {
    const files = get().drafts[id]?.files ?? [];
    deleted.add(id);
    set((s) => ({ drafts: without(s.drafts, id), onDisk: without(s.onDisk, id) }));
    flushDrafts();
    return files;
  },
  setLocalOnly: (id, localOnly) => {
    if ((get().onDisk[id] ?? null) === !localOnly) return;
    set((s) => ({ onDisk: { ...s.onDisk, [id]: !localOnly } }));
    // What was saved before leaves the disk now, not at the next letter.
    if (localOnly) flushDrafts();
  },
}));

let timer: ReturnType<typeof setTimeout> | null = null;

/** Saves now what the short wait after typing would save. */
export function flushDrafts() {
  if (timer) clearTimeout(timer);
  timer = null;
  writeDrafts(useDrafts.getState());
}

useDrafts.subscribe(() => {
  if (!timer) timer = setTimeout(flushDrafts, SAVE_AFTER_MS);
});

if (typeof window !== 'undefined') {
  // Closing, reloading or restarting for an update.
  window.addEventListener('pagehide', () => {
    if (timer) flushDrafts();
  });
}
