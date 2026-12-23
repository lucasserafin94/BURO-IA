import { create } from 'zustand';
import type { DownloadState, Effort, AgentEvent, AgentStep, ApprovalRequest, RouteRecord } from '@buro/shared-types';
import { isForgotten, useDrafts } from './drafts';

/** Effort / fast mode picked before the conversation exists (saved on the first message). */
export interface ControlsDraft {
  model: string;
  effort: Effort | null;
  fast: boolean;
}

export type SettingsSection =
  | 'general'
  | 'models'
  | 'cloud'
  | 'memory'
  | 'skills'
  | 'tools'
  | 'tasks'
  | 'agents'
  | 'connections'
  | 'api'
  | 'audio'
  | 'privacy'
  | 'updates'
  | 'advanced';

export type ChatResult = 'complete' | 'error' | 'cancelled' | 'pending';

export const chatResultLabel: Record<ChatResult, string> = {
  complete: 'Resposta concluída',
  error: 'A resposta falhou',
  cancelled: 'Resposta interrompida',
  pending: 'Tarefa ficou pendente',
};

interface ChatNotice {
  conversationId: string;
  result: ChatResult;
}

const PANEL_KEY = 'buro.panelOpen';
const SIDEBAR_KEY = 'buro.sidebarOpen';
const MODELS_KEY = 'buro.conversationModels';
export const ACTIVITY_MIN_WIDTH = 280;
export const ACTIVITY_MAX_WIDTH = 760;
export const ACTIVITY_DEFAULT_WIDTH = 460;

function readConversationModels(): Record<string, string | null> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(MODELS_KEY) ?? '{}');
    if (!saved || typeof saved !== 'object' || Array.isArray(saved)) return {};
    return Object.fromEntries(Object.entries(saved).filter(([id, model]) => id && typeof model === 'string'));
  } catch {
    return {};
  }
}

function saveConversationModel(models: Record<string, string | null>, id: string, model: string | null) {
  const next = model ? { ...models, [id]: model } : without(models, id);
  try {
    localStorage.setItem(MODELS_KEY, JSON.stringify(without(next, '')));
  } catch {
    // If storage is unavailable, the choice still works for this session.
  }
  return next;
}

function readOpenPref(key: string): boolean {
  try {
    return localStorage.getItem(key) !== '0';
  } catch {
    return true;
  }
}

function writeOpenPref(key: string, open: boolean) {
  try {
    localStorage.setItem(key, open ? '1' : '0');
  } catch {
    // Storage may be unavailable; the panel still toggles for this session.
  }
}

interface UiState {
  activeConversationId: string | null;
  /** Model chosen in the chat header for the active conversation (null = auto). */
  modelOverride: string | null;
  /** The choice of each conversation visited ('' = the new conversation not created yet). */
  modelOverrides: Record<string, string | null>;
  panelOpen: boolean;
  /** The conversation list on the left. */
  sidebarOpen: boolean;
  /** The live browser panel replaces the info panel while open. */
  browserOpen: boolean;
  setBrowserOpen: (open: boolean) => void;
  /** The agent's live activity; the browser panel covers it when both are open. */
  activityOpen: boolean;
  activityAutoOpen: boolean;
  activityWidth: number;
  setActivityWidth: (width: number) => void;
  setActivityOpen: (open: boolean) => void;
  /** Conversation whose work the activity panel shows (null = the active one). */
  activityConversationId: string | null;
  /** Opens the activity panel on that conversation's work, even one in the background. */
  showActivity: (conversationId: string | null) => void;
  setModelOverride: (model: string | null) => void;
  rememberConversationModel: (id: string, model: string | null) => void;
  /** The model-switch bar closed ("Manter tudo" or ×), per conversation: the switch it was about. */
  switchDismissed: Record<string, string>;
  dismissSwitch: (conversationId: string, key: string) => void;
  controlsDraft: ControlsDraft | null;
  setControlsDraft: (d: ControlsDraft | null) => void;
  togglePanel: () => void;
  /** The header's "Painel" button: brings the info panel forward, or hides it when it is on screen. */
  toggleInfoPanel: () => void;
  toggleSidebar: () => void;
  settingsOpen: boolean;
  settingsSection: SettingsSection;
  setActiveConversation: (id: string | null) => void;
  /** The conversation just created: keeps the model picked and the message written on the new-chat screen. */
  startConversation: (id: string) => void;
  /** A message found in a search, to show once its conversation is read. */
  focusMessage: { conversationId: string; messageId: string } | null;
  /** Opens the conversation at that message. */
  openMessage: (conversationId: string, messageId: string) => void;
  clearFocusMessage: () => void;
  /** Ctrl+K: conversations, commands and settings in one box. */
  paletteOpen: boolean;
  setPaletteOpen: (open: boolean) => void;
  unreadChatResults: Record<string, ChatResult>;
  chatNotice: ChatNotice | null;
  notifyChatResult: (id: string, result: ChatResult) => void;
  dismissChatNotice: (notice: ChatNotice) => void;
  clearChatResult: (id: string) => void;
  openSettings: (section?: SettingsSection) => void;
  closeSettings: () => void;
}

export const useUi = create<UiState>((set, get) => ({
  activeConversationId: null,
  modelOverride: null,
  modelOverrides: readConversationModels(),
  panelOpen: readOpenPref(PANEL_KEY),
  sidebarOpen: readOpenPref(SIDEBAR_KEY),
  browserOpen: false,
  setBrowserOpen: (open) => set({ browserOpen: open }),
  activityOpen: false,
  activityAutoOpen: true,
  activityWidth: ACTIVITY_DEFAULT_WIDTH,
  setActivityWidth: (width) =>
    set({ activityWidth: Math.max(ACTIVITY_MIN_WIDTH, Math.min(ACTIVITY_MAX_WIDTH, width)) }),
  setActivityOpen: (open) =>
    set(
      open
        ? { activityOpen: true }
        : {
            activityOpen: false,
            activityAutoOpen: false,
            activityConversationId: null,
            panelOpen: false,
          },
    ),
  activityConversationId: null,
  showActivity: (conversationId) => set({ activityOpen: true, activityConversationId: conversationId || null }),
  setModelOverride: (model) =>
    set((s) => ({
      modelOverride: model,
      modelOverrides: s.activeConversationId
        ? saveConversationModel(s.modelOverrides, s.activeConversationId, model)
        : { ...s.modelOverrides, '': model },
    })),
  rememberConversationModel: (id, model) =>
    set((s) => ({
      modelOverrides: saveConversationModel(s.modelOverrides, id, model),
      modelOverride: id === s.activeConversationId ? model : s.modelOverride,
    })),
  switchDismissed: {},
  dismissSwitch: (conversationId, key) =>
    set((s) => ({ switchDismissed: { ...s.switchDismissed, [conversationId]: key } })),
  controlsDraft: null,
  setControlsDraft: (d) => set({ controlsDraft: d }),
  togglePanel: () =>
    set((s) => {
      writeOpenPref(PANEL_KEY, !s.panelOpen);
      return { panelOpen: !s.panelOpen };
    }),
  toggleInfoPanel: () =>
    set((s) => {
      // The browser and the activity cover the info panel: close them and show it.
      const covered = s.browserOpen || s.activityOpen;
      const panelOpen = covered ? true : !s.panelOpen;
      writeOpenPref(PANEL_KEY, panelOpen);
      return covered
        ? {
            panelOpen,
            browserOpen: false,
            activityOpen: false,
            activityAutoOpen: !s.activityOpen && s.activityAutoOpen,
            activityConversationId: null,
          }
        : { panelOpen };
    }),
  toggleSidebar: () =>
    set((s) => {
      writeOpenPref(SIDEBAR_KEY, !s.sidebarOpen);
      return { sidebarOpen: !s.sidebarOpen };
    }),
  settingsOpen: false,
  settingsSection: 'general',
  setActiveConversation: (id) =>
    set((s) => ({
      activeConversationId: id,
      modelOverride: s.modelOverrides[id ?? ''] ?? null,
      controlsDraft: null,
      activityConversationId: null,
      unreadChatResults: id ? without(s.unreadChatResults, id) : s.unreadChatResults,
      chatNotice: s.chatNotice?.conversationId === id ? null : s.chatNotice,
    })),
  startConversation: (id) => {
    useDrafts.getState().moveNewChatTo(id);
    set((s) => {
      // The draft's choice moves to the conversation; the next new chat starts on auto.
      const { ['']: draft = null, ...rest } = s.modelOverrides;
      return {
        activeConversationId: id,
        modelOverride: draft,
        modelOverrides: saveConversationModel(rest, id, draft),
        controlsDraft: null,
        activityConversationId: null,
      };
    });
  },
  focusMessage: null,
  openMessage: (conversationId, messageId) => {
    get().setActiveConversation(conversationId);
    set({ focusMessage: { conversationId, messageId } });
  },
  clearFocusMessage: () => set({ focusMessage: null }),
  paletteOpen: false,
  setPaletteOpen: (open) => set({ paletteOpen: open }),
  unreadChatResults: {},
  chatNotice: null,
  notifyChatResult: (id, result) =>
    set((s) => {
      if (s.activeConversationId === id && !s.settingsOpen) return s;
      // Deleted while it answered: "Abrir conversa" would open nothing.
      if (isForgotten(id)) return s;
      return {
        unreadChatResults: { ...s.unreadChatResults, [id]: result },
        chatNotice: { conversationId: id, result },
      };
    }),
  dismissChatNotice: (notice) => set((s) => (s.chatNotice === notice ? { chatNotice: null } : s)),
  clearChatResult: (id) =>
    set((s) => ({
      unreadChatResults: without(s.unreadChatResults, id),
      chatNotice: s.chatNotice?.conversationId === id ? null : s.chatNotice,
    })),
  openSettings: (section) => set((s) => ({ settingsOpen: true, settingsSection: section ?? s.settingsSection })),
  closeSettings: () => set({ settingsOpen: false }),
}));

export interface StreamState {
  /** Text the user sent, shown until the backend confirms the message ('' = a redone turn: nothing to show). */
  pendingUserText: string | null;
  assistantId: string | null;
  model: string | null;
  text: string;
  error: string | null;
  /** When the user sent the message (ms), for the elapsed timer. */
  startedAt: number | null;
  /** Runtime answering (`sdCpp` = image or video generation). */
  runtime: string | null;
  /** What an `sdCpp` run produces. */
  media: 'image' | 'video' | null;
  /** Agent tool steps of the running message. */
  steps: AgentStep[];
  /** Action waiting for the user's confirmation. */
  approval: ApprovalRequest | null;
  /** How the running turn was routed (the "Depuração" panel). */
  route: RouteRecord | null;
  /** Step of a long-running message (image generation). */
  progress: { label: string; current: number | null; total: number | null } | null;
  /** Steps already finished in this message (model load, …), with how long each took. */
  doneStages: { label: string; ms: number }[];
  /** When the current step started. */
  progressAt: number | null;
}

interface ChatStore {
  streams: Record<string, StreamState>;
  begin: (conversationId: string, text: string) => void;
  /** A redone turn ("Regenerar", "Editar"): busy and "Pensando", with no new bubble of yours. */
  beginRedo: (conversationId: string) => void;
  started: (
    conversationId: string,
    assistantId: string,
    model: string,
    runtime: string,
    media?: 'image' | 'video' | null,
    route?: RouteRecord | null,
  ) => void;
  delta: (conversationId: string, text: string) => void;
  progress: (conversationId: string, label: string, current: number | null, total: number | null) => void;
  fail: (conversationId: string, error: string) => void;
  end: (conversationId: string) => void;
  clearError: (conversationId: string) => void;
  agent: (conversationId: string, e: AgentEvent) => void;
}

const empty: StreamState = {
  pendingUserText: null,
  assistantId: null,
  model: null,
  text: '',
  error: null,
  progress: null,
  doneStages: [],
  progressAt: null,
  startedAt: null,
  runtime: null,
  media: null,
  steps: [],
  approval: null,
  route: null,
};

function without<T>(record: Record<string, T>, key: string): Record<string, T> {
  return Object.fromEntries(Object.entries(record).filter(([k]) => k !== key));
}

export const useChat = create<ChatStore>((set) => ({
  streams: {},
  begin: (cid, text) =>
    set((s) => ({ streams: { ...s.streams, [cid]: { ...empty, pendingUserText: text, startedAt: Date.now() } } })),
  beginRedo: (cid) =>
    set((s) => ({ streams: { ...s.streams, [cid]: { ...empty, pendingUserText: '', startedAt: Date.now() } } })),
  started: (cid, assistantId, model, runtime, media = null, route = null) =>
    set((s) => ({
      streams: {
        ...s.streams,
        [cid]: {
          ...empty,
          assistantId,
          model,
          runtime,
          media,
          route,
          startedAt: s.streams[cid]?.startedAt ?? Date.now(),
        },
      },
    })),
  delta: (cid, text) =>
    set((s) => {
      const cur = s.streams[cid];
      if (!cur) return s;
      return { streams: { ...s.streams, [cid]: { ...cur, text: cur.text + text } } };
    }),
  progress: (cid, label, current, total) =>
    set((s) => {
      const cur = s.streams[cid];
      if (!cur) return s;
      // An empty label clears the step (back to the default activity).
      const progress = label ? { label, current, total } : null;
      const now = Date.now();
      const prev = cur.progress?.label;
      if (prev === label) return { streams: { ...s.streams, [cid]: { ...cur, progress } } };
      // A finished step stays listed with its duration ("Carregando o modelo · 1 min 4 s").
      const doneStages =
        prev && cur.progressAt !== null
          ? [...cur.doneStages, { label: prev, ms: now - cur.progressAt }]
          : cur.doneStages;
      return { streams: { ...s.streams, [cid]: { ...cur, progress, doneStages, progressAt: label ? now : null } } };
    }),
  fail: (cid, error) => set((s) => ({ streams: { ...s.streams, [cid]: { ...(s.streams[cid] ?? empty), error } } })),
  end: (cid) =>
    set((s) => {
      const cur = s.streams[cid];
      if (!cur) return s;
      // Keep only an error to show; drop the finished stream.
      return {
        streams: cur.error ? { ...s.streams, [cid]: { ...empty, error: cur.error } } : without(s.streams, cid),
      };
    }),
  clearError: (cid) => set((s) => ({ streams: without(s.streams, cid) })),
  agent: (cid, e) =>
    set((s) => {
      const cur = s.streams[cid];
      if (!cur) return s;
      let next = cur;
      switch (e.kind) {
        case 'stepStarted':
          next = {
            ...cur,
            steps: [...cur.steps, { stepId: e.stepId, tool: e.tool, summary: e.summary, startedAt: Date.now() }],
          };
          break;
        case 'stepCompleted':
          next = {
            ...cur,
            steps: cur.steps.map((st) =>
              st.stepId === e.stepId
                ? {
                    ...st,
                    ok: e.ok,
                    summary: e.summary,
                    detail: e.detail,
                    images: e.images,
                    diff: e.diff ?? null,
                    exitCode: e.exitCode ?? null,
                    ms: st.startedAt ? Date.now() - st.startedAt : undefined,
                  }
                : st,
            ),
          };
          break;
        case 'approvalRequired': {
          next = {
            ...cur,
            approval: {
              approvalId: e.approvalId,
              permission: e.permission,
              risk: e.risk,
              target: e.target,
              summary: e.summary,
              canAllowConversation: e.canAllowConversation,
              origin: e.origin,
              afterInjection: e.afterInjection,
              diff: e.diff,
            },
          };
          break;
        }
        case 'approvalResolved':
          next = { ...cur, approval: null };
          break;
        case 'textReset':
          next = { ...cur, text: '' };
          break;
      }
      return { streams: { ...s.streams, [cid]: next } };
    }),
}));

interface DownloadStore {
  byId: Record<string, DownloadState>;
  upsert: (d: DownloadState) => void;
  setAll: (list: DownloadState[]) => void;
}

export const useDownloads = create<DownloadStore>((set) => ({
  byId: {},
  upsert: (d) => set((s) => ({ byId: { ...s.byId, [d.id]: d } })),
  setAll: (list) => set({ byId: Object.fromEntries(list.map((d) => [d.id, d])) }),
}));

/** Latest download for a model reference, if any. */
export function selectDownloadFor(byId: Record<string, DownloadState>, modelRef: string | null) {
  if (!modelRef) return undefined;
  return Object.values(byId)
    .filter((d) => d.modelRef === modelRef)
    .sort((a, b) => b.startedAt.localeCompare(a.startedAt))[0];
}

// ------------------------------------------------------------ team jobs (Guru)

/**
 * Background work of a team member (an image), shown in its own message
 * while the chat goes on. Keyed by the assistant message of the job.
 */
interface JobsStore {
  jobs: Record<string, StreamState>;
  start: (assistantId: string, model: string, runtime: string) => void;
  progress: (assistantId: string, label: string, current: number | null, total: number | null) => void;
  end: (assistantId: string) => void;
}

export const useJobs = create<JobsStore>((set) => ({
  jobs: {},
  start: (assistantId, model, runtime) =>
    set((s) => ({
      jobs: {
        ...s.jobs,
        [assistantId]: { ...empty, assistantId, model, runtime, media: 'image', startedAt: Date.now() },
      },
    })),
  progress: (assistantId, label, current, total) =>
    set((s) => {
      const cur = s.jobs[assistantId];
      if (!cur) return s;
      return { jobs: { ...s.jobs, [assistantId]: { ...cur, progress: label ? { label, current, total } : null } } };
    }),
  end: (assistantId) => set((s) => ({ jobs: without(s.jobs, assistantId) })),
}));
