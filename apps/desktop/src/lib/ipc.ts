// Typed wrappers over Tauri commands. The UI never calls `invoke` directly,
// so every backend call has a single, typed definition.

import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  AppInfo,
  AppSettings,
  Capability,
  ChatEvent,
  CommandError,
  ContextUsage,
  Conversation,
  ConversationDocument,
  DownloadState,
  ExportFormat,
  HardwareView,
  InstalledModelView,
  LoadedModel,
  MemoryStatus,
  Message,
  OutputView,
  RecommendationsView,
  RuntimeKind,
  RuntimeStatus,
  SpeechStatus,
  StagedAttachment,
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
  /** Opens the native save dialog in the backend. `false` = cancelled. */
  exportConversation: (id: string, format: ExportFormat) => invoke<boolean>('export_conversation', { id, format }),

  // chat
  sendMessage: (
    conversationId: string,
    text: string,
    model: string | null,
    attachments: string[],
    onEvent: (e: ChatEvent) => void,
  ) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('send_message', { conversationId, text, model, attachments, onEvent: channel });
  },

  // files
  /** Opens the native file picker in the backend and stages the picked files. */
  pickAttachments: () => invoke<StagedAttachment[]>('pick_attachments'),
  /** Stages the files of the last native drop (paths never leave the backend). */
  attachDroppedFiles: () => invoke<StagedAttachment[]>('attach_dropped_files'),
  /** Fires after the backend recorded a native file drop. */
  onFilesDropped: (cb: () => void) => listen<number>('buro://files-dropped', () => cb()),
  removeAttachment: (id: string) => invoke<null>('remove_attachment', { id }),
  /** Opens the native document dialog in the backend. Paths never leave Rust. */
  pickDocuments: (conversationId: string) => invoke<ConversationDocument[]>('pick_documents', { conversationId }),
  listDocuments: (conversationId: string) => invoke<ConversationDocument[]>('list_documents', { conversationId }),
  removeDocument: (id: string) => invoke<null>('remove_document', { id }),
  cancelDocument: (id: string) => invoke<boolean>('cancel_document', { id }),
  onDocument: (cb: (doc: ConversationDocument) => void) =>
    listen<ConversationDocument>('buro://document', (e) => cb(e.payload)),
  /** Opens the native save dialog in the backend. `false` = cancelled. */
  saveTextFile: (suggestedName: string, content: string) =>
    invoke<boolean>('save_text_file', { suggestedName, content }),
  stopGeneration: (conversationId: string) => invoke<boolean>('stop_generation', { conversationId }),
  getContextUsage: (conversationId: string | null, model: string | null) =>
    invoke<ContextUsage>('get_context_usage', { conversationId, model }),

  // outputs
  listOutputs: (conversationId: string | null) => invoke<OutputView[]>('list_outputs', { conversationId }),
  openOutput: (id: string) => invoke<null>('open_output', { id }),
  revealOutput: (id: string) => invoke<null>('reveal_output', { id }),
  getAssetData: (id: string) => invoke<string>('get_asset_data', { id }),
  /** Opens the native save dialog in the backend. `false` = cancelled. */
  saveAssetCopy: (id: string, suggestedName: string | null) =>
    invoke<boolean>('save_asset_copy', { id, suggestedName }),

  // memory connector
  getMemoryStatus: () => invoke<MemoryStatus>('get_memory_status'),
  setModelGpuSplit: (model: string, percent: number | null) => invoke<null>('set_model_gpu_split', { model, percent }),
  resolveMemorySplit: (pendingId: string, model: string, percent: number, neverAsk: boolean) =>
    invoke<null>('resolve_memory_split', { pendingId, model, percent, neverAsk }),

  // voice
  getSpeechStatus: () => invoke<SpeechStatus>('get_speech_status'),
  prepareSpeech: () => invoke<DownloadState | null>('prepare_speech'),
  transcribeAudio: (wavBase64: string, language: string | null) =>
    invoke<string>('transcribe_audio', { wavBase64, language }),
};

export const DOWNLOAD_EVENT = 'buro://download';
export const CHAT_EVENT = 'buro://chat-event';
