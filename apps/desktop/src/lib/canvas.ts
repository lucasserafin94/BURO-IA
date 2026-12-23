// The Canvas: an answer opened as a document the person edits, with BURO
// rewriting all of it or only the selected part. The draft lives in this
// window (and in localStorage, so it survives a restart); saving goes
// through the backend (Word, PDF or Markdown).
import { create } from 'zustand';
import type { Message } from '@buro/shared-types';

/** Versions kept for "Desfazer". */
const MAX_HISTORY = 50;
const STORAGE_PREFIX = 'buro.canvas.';

/** Part of the text: [start, end) in characters. */
export type Selection = [number, number];

/** A rewrite asked of BURO, waiting for its answer. */
export interface PendingRevision {
  /** The part being rewritten (null = the whole text). */
  selection: Selection | null;
  /** Messages that already existed: the answer is the first assistant message after them. */
  knownIds: string[];
}

export interface CanvasDoc {
  title: string;
  text: string;
  /** Older versions, newest last. */
  history: string[];
  /** Versions undone, for "Refazer". */
  future: string[];
  pending: PendingRevision | null;
}

/** The message sent to the chat for a rewrite. */
export function revisionPrompt(instruction: string, text: string, partial: boolean): string {
  const what = partial ? 'o trecho abaixo (parte de um documento maior)' : 'o texto abaixo';
  return (
    `${instruction.trim()}\n\n` +
    `Reescreva ${what} seguindo o pedido. Responda só com o texto novo, em Markdown, ` +
    `sem comentários antes ou depois.\n\n<<<\n${text}\n>>>`
  );
}

/** The reply without the wrapping a model may add (a code fence, the markers, a lead-in line). */
export function cleanReply(reply: string): string {
  let t = reply.trim();
  const fence = /^```[\w-]*\n([\s\S]*?)\n```$/.exec(t);
  if (fence?.[1] !== undefined) t = fence[1].trim();
  if (t.startsWith('<<<')) t = t.slice(3);
  if (t.endsWith('>>>')) t = t.slice(0, -3);
  // "Aqui está o texto revisado:" before the text.
  const lines = t.trim().split('\n');
  const first = lines[0]?.trim() ?? '';
  if (lines.length > 2 && first.endsWith(':') && first.length < 80 && /^(aqui|segue|claro|pronto)/i.test(first)) {
    lines.shift();
  }
  return lines.join('\n').trim();
}

/** The text with the rewrite in place of the selection (or of everything). */
export function applyRevision(text: string, selection: Selection | null, reply: string): string {
  const clean = cleanReply(reply);
  if (!selection) return clean;
  const [start, end] = selection;
  return text.slice(0, start) + clean + text.slice(end);
}

/** BURO's answer to a pending rewrite, once it is complete. */
export function replyTo(pending: PendingRevision, messages: Message[]): Message | null {
  const known = new Set(pending.knownIds);
  const answer = messages.find((m) => m.role === 'assistant' && !known.has(m.id));
  return answer && answer.status === 'complete' && answer.content.trim() ? answer : null;
}

/** A title for a text: its first heading or first words. */
export function titleOf(text: string, fallback = 'Canvas'): string {
  const heading = /^#{1,6}\s+(.+)$/m.exec(text)?.[1]?.trim();
  if (heading) return heading.slice(0, 80);
  const words = text.trim().split(/\s+/).slice(0, 6).join(' ');
  return words ? words.slice(0, 80) : fallback;
}

function load(conversationId: string): CanvasDoc | null {
  try {
    const raw = localStorage.getItem(STORAGE_PREFIX + conversationId);
    if (!raw) return null;
    const d = JSON.parse(raw) as Partial<CanvasDoc>;
    if (typeof d.text !== 'string') return null;
    return { title: d.title ?? 'Canvas', text: d.text, history: [], future: [], pending: null };
  } catch {
    return null;
  }
}

/** The conversations with a canvas text kept on this computer. */
function savedCanvases(): string[] {
  try {
    return Object.keys(localStorage)
      .filter((k) => k.startsWith(STORAGE_PREFIX))
      .map((k) => k.slice(STORAGE_PREFIX.length));
  } catch {
    return [];
  }
}

/**
 * Removes the canvas texts of conversations that no longer exist. `existing`
 * gives their ids, or `null` when they could not be read: then nothing goes.
 */
export async function removeOrphanCanvases(existing: () => Promise<string[] | null>): Promise<void> {
  // Before asking: a conversation created meanwhile is not in the answer.
  const saved = savedCanvases();
  if (saved.length === 0) return;
  const ids = await existing();
  if (!ids) return;
  for (const id of saved) if (!ids.includes(id)) useCanvas.getState().discard(id);
}

function save(conversationId: string, doc: CanvasDoc | null) {
  try {
    if (doc)
      localStorage.setItem(STORAGE_PREFIX + conversationId, JSON.stringify({ title: doc.title, text: doc.text }));
    else localStorage.removeItem(STORAGE_PREFIX + conversationId);
  } catch {
    // Private window or storage off: the draft lives until the app closes.
  }
}

interface CanvasState {
  /** The conversation whose canvas is on screen (null = closed). */
  openFor: string | null;
  docs: Record<string, CanvasDoc>;
  /** Opens the canvas with `text` (an answer), keeping the previous text one "Desfazer" away. */
  openWith: (conversationId: string, text: string, title?: string) => void;
  /** Opens the conversation's saved draft, if any. */
  reopen: (conversationId: string) => boolean;
  close: () => void;
  /** An edit by the person; `checkpoint` keeps the previous text for "Desfazer". */
  setText: (conversationId: string, text: string, checkpoint: boolean) => void;
  setTitle: (conversationId: string, title: string) => void;
  undo: (conversationId: string) => void;
  redo: (conversationId: string) => void;
  setPending: (conversationId: string, pending: PendingRevision | null) => void;
  discard: (conversationId: string) => void;
}

function withVersion(doc: CanvasDoc, text: string): CanvasDoc {
  if (text === doc.text) return doc;
  return { ...doc, text, history: [...doc.history, doc.text].slice(-MAX_HISTORY), future: [] };
}

export const useCanvas = create<CanvasState>((set, get) => {
  const update = (conversationId: string, f: (d: CanvasDoc) => CanvasDoc) =>
    set((s) => {
      const doc = s.docs[conversationId];
      if (!doc) return s;
      const next = f(doc);
      save(conversationId, next);
      return { docs: { ...s.docs, [conversationId]: next } };
    });
  return {
    openFor: null,
    docs: {},
    openWith: (conversationId, text, title) =>
      set((s) => {
        const existing = s.docs[conversationId] ?? load(conversationId);
        const doc: CanvasDoc = existing
          ? { ...withVersion(existing, text), title: title ?? titleOf(text), pending: null }
          : { title: title ?? titleOf(text), text, history: [], future: [], pending: null };
        save(conversationId, doc);
        return { openFor: conversationId, docs: { ...s.docs, [conversationId]: doc } };
      }),
    reopen: (conversationId) => {
      const doc = get().docs[conversationId] ?? load(conversationId);
      if (!doc) return false;
      set((s) => ({ openFor: conversationId, docs: { ...s.docs, [conversationId]: doc } }));
      return true;
    },
    close: () => set({ openFor: null }),
    setText: (conversationId, text, checkpoint) =>
      update(conversationId, (d) => (checkpoint ? withVersion(d, text) : { ...d, text })),
    setTitle: (conversationId, title) => update(conversationId, (d) => ({ ...d, title })),
    undo: (conversationId) =>
      update(conversationId, (d) => {
        const prev = d.history[d.history.length - 1];
        if (prev === undefined) return d;
        return { ...d, text: prev, history: d.history.slice(0, -1), future: [...d.future, d.text] };
      }),
    redo: (conversationId) =>
      update(conversationId, (d) => {
        const next = d.future[d.future.length - 1];
        if (next === undefined) return d;
        return { ...d, text: next, future: d.future.slice(0, -1), history: [...d.history, d.text] };
      }),
    setPending: (conversationId, pending) => update(conversationId, (d) => ({ ...d, pending })),
    discard: (conversationId) =>
      set((s) => {
        save(conversationId, null);
        const docs = Object.fromEntries(Object.entries(s.docs).filter(([id]) => id !== conversationId));
        return { docs, openFor: s.openFor === conversationId ? null : s.openFor };
      }),
  };
});
