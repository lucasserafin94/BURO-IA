// Typed wrappers over Tauri commands. The UI never calls `invoke` directly,
// so every backend call has a single, typed definition.

import { Channel, invoke } from '@tauri-apps/api/core';
import type {
  AppInfo,
  AppSettings,
  Capability,
  ChatEvent,
  CommandError,
  Conversation,
  DownloadState,
  ExportFormat,
  HardwareView,
  InstalledModelView,
  LoadedModel,
  Message,
  RecommendationsView,
  RuntimeKind,
  RuntimeStatus,
} from '@buro/shared-types';

export function isCommandError(e: unknown): e is CommandError {
  return typeof e === 'object' && e !== null && 'code' in e && 'message' in e;
}

export function errorMessage(e: unknown): string {
  if (isCommandError(e)) return e.message;
  if (e instanceof Error) return e.message;
  return String(e);
}

export const api = {
  // system
  getHardwareProfile: (refresh = false) => invoke<HardwareView>('get_hardware_profile', { refresh }),
  getRuntimeStatus: () => invoke<RuntimeStatus[]>('get_runtime_status'),
  startRuntime: (kind: RuntimeKind) => invoke<RuntimeStatus>('start_runtime', { kind }),
  openRuntimeDownload: (kind: RuntimeKind) => invoke<null>('open_runtime_download', { kind }),
  getAppInfo: () => invoke<AppInfo>('get_app_info'),
  updateRegistry: () => invoke<boolean>('update_registry'),
  getSettings: () => invoke<AppSettings>('get_settings'),
  updateSettings: (settings: AppSettings) => invoke<AppSettings>('update_settings', { settings }),

  // models
  listInstalledModels: () => invoke<InstalledModelView[]>('list_installed_models'),
  getRecommendations: (capability: Capability = 'CHAT') =>
    invoke<RecommendationsView>('get_recommendations', { capability }),
  startModelDownload: (modelRef: string, modelId: string | null) =>
    invoke<DownloadState>('start_model_download', { modelRef, modelId }),
  cancelDownload: (id: string) => invoke<null>('cancel_download', { id }),
  listDownloads: () => invoke<DownloadState[]>('list_downloads'),
  clearFinishedDownloads: () => invoke<null>('clear_finished_downloads'),
  deleteModel: (runtime: RuntimeKind, name: string) => invoke<null>('delete_model', { runtime, name }),
  getLoadedModels: () => invoke<LoadedModel[]>('get_loaded_models'),
  unloadModel: (name: string) => invoke<null>('unload_model', { name }),

  // conversations
  listConversations: (query?: string) => invoke<Conversation[]>('list_conversations', { query: query ?? null }),
  createConversation: () => invoke<Conversation>('create_conversation'),
  renameConversation: (id: string, title: string) => invoke<null>('rename_conversation', { id, title }),
  deleteConversation: (id: string) => invoke<null>('delete_conversation', { id }),
  getMessages: (id: string) => invoke<Message[]>('get_messages', { id }),
  exportConversation: (id: string, format: ExportFormat, path: string) =>
    invoke<null>('export_conversation', { id, format, path }),

  // chat
  sendMessage: (conversationId: string, text: string, model: string | null, onEvent: (e: ChatEvent) => void) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('send_message', { conversationId, text, model, onEvent: channel });
  },
  stopGeneration: (conversationId: string) => invoke<boolean>('stop_generation', { conversationId }),
};

export const DOWNLOAD_EVENT = 'buro://download';
