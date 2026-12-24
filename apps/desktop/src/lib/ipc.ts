// Typed wrappers over Tauri commands. The UI never calls `invoke` directly,
// so every backend call has a single, typed definition.

import { Channel, invoke as tauriInvoke, type InvokeArgs } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  ApiDeleteAsk,
  ApiServerStatus,
  ModelPreset,
  ModelLoadInfo,
  AppInfo,
  CustomModelAdded,
  HfFile,
  HfRepo,
  AppSettings,
  Capability,
  ChatEvent,
  CloudModelsView,
  CloudUsageView,
  Effort,
  ModelControlsView,
  CloudProvider,
  CloudStatus,
  CommandError,
  CompactResult,
  Compaction,
  SwitchChoice,
  ContextUsage,
  ConversationContext,
  Conversation,
  ConversationVersions,
  SearchHit,
  DownloadState,
  ExportFormat,
  HardwareView,
  InstalledModelView,
  LoadedModel,
  MemoryMode,
  MemoryStatus,
  Message,
  OutputView,
  OutputPreview,
  CodingTool,
  CodingToolView,
  EngineView,
  ModelsFolderView,
  PackageView,
  EngineUpdateView,
  RecommendationsView,
  RuntimeKind,
  RuntimeStatus,
  SpeechStatus,
  StagedAttachment,
  AuditEntry,
  AnswerChanges,
  ProjectView,
  TerminalEvent,
  UpdateInfo,
  TeamMember,
  TeamView,
  Memory,
  TelegramStatus,
  WhatsAppScope,
  WhatsAppStatus,
  RemoteStatus,
  TtsStatus,
  BrowserFrame,
  ImportedSkill,
  SkillDraft,
  SkillFilesView,
  SkillFileText,
  SkillView,
  SettingsPatch,
  TaskView,
  McpManualServer,
  McpOverview,
  McpToolPolicy,
} from '@buro/shared-types';

/** Half of an emoji (a lone UTF-16 surrogate, e.g. from a broken paste)
 * makes the JSON sent to Rust invalid and the whole message was lost. */
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;
function wellFormed(v: unknown): unknown {
  if (typeof v === 'string') return v.replace(LONE_SURROGATE, '\uFFFD');
  if (Array.isArray(v)) return v.map(wellFormed);
  // Plain objects only: a Channel must reach Tauri as it is.
  if (v && typeof v === 'object' && Object.getPrototypeOf(v) === Object.prototype) {
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, wellFormed(x)]));
  }
  return v;
}

function invoke<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  return args === undefined ? tauriInvoke<T>(cmd) : tauriInvoke<T>(cmd, wellFormed(args) as InvokeArgs);
}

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
  getAppInfo: () => invoke<AppInfo>('get_app_info'),
  checkUpdate: () => invoke<UpdateInfo>('check_update'),

  // code projects
  getProject: (conversationId: string) => invoke<ProjectView | null>('get_project', { conversationId }),
  chooseProject: (conversationId: string) => invoke<ProjectView | null>('choose_project', { conversationId }),
  closeProject: (conversationId: string) => invoke<null>('close_project', { conversationId }),
  listProjectChanges: (conversationId: string) => invoke<AnswerChanges[]>('list_project_changes', { conversationId }),
  undoProjectChanges: (conversationId: string, messageId: string) =>
    invoke<string[]>('undo_project_changes', { conversationId, messageId }),
  runProjectCommand: (conversationId: string, commandText: string, onEvent: (e: TerminalEvent) => void) => {
    const channel = new Channel<TerminalEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('run_project_command', { conversationId, commandText, onEvent: channel });
  },
  stopProjectCommand: (conversationId: string) => invoke<boolean>('stop_project_command', { conversationId }),

  // voice keyboard (the dictation pill window)
  voiceKeyboardType: (text: string) => invoke<null>('voice_keyboard_type', { text }),
  voiceKeyboardCancel: () => invoke<null>('voice_keyboard_cancel'),

  // team (Guru)
  getTeam: (conversationId: string) => invoke<TeamView>('get_team', { conversationId }),
  planBranchTasks: (
    conversationId: string,
    messageId: string,
    model: string | null,
    objective: string,
    branchCount: number,
  ) => invoke<string[]>('plan_branch_tasks', { conversationId, messageId, model, objective, branchCount }),
  setTeam: (conversationId: string, members: TeamMember[], localOnly: boolean) =>
    invoke<TeamView>('set_team', { conversationId, members, localOnly }),
  installUpdate: () => invoke<null>('install_update'),
  /** Looks for the latest version and installs it (BURO restarts); returns the check when already up to date. */
  updateNow: () => invoke<UpdateInfo>('update_now'),
  updateRegistry: () => invoke<boolean>('update_registry'),
  getSettings: () => invoke<AppSettings>('get_settings'),
  /** Saves only the settings named in `patch`; returns all of them. */
  patchSettings: (patch: SettingsPatch) => invoke<AppSettings>('patch_settings', { patch }),

  // models
  listInstalledModels: () => invoke<InstalledModelView[]>('list_installed_models'),
  getRecommendations: (capability: Capability = 'CHAT') =>
    invoke<RecommendationsView>('get_recommendations', { capability }),
  startModelDownload: (modelRef: string, modelId: string | null) =>
    invoke<DownloadState>('start_model_download', { modelRef, modelId }),
  cancelDownload: (id: string) => invoke<null>('cancel_download', { id }),
  listDownloads: () => invoke<DownloadState[]>('list_downloads'),
  // the person's own models (Hugging Face / a .gguf on this computer)
  hfSearch: (query: string) => invoke<HfRepo[]>('hf_search', { query }),
  // web search engine (Brave Search key in the OS credential store)
  searchKeyStatus: () => invoke<boolean>('search_key_status'),
  apiServerStatus: () => invoke<ApiServerStatus>('api_server_status'),
  getModelPreset: (model: string) => invoke<ModelPreset>('get_model_preset', { model }),
  setModelPreset: (model: string, preset: ModelPreset) => invoke<ModelPreset>('set_model_preset', { model, preset }),
  setApiServer: (enabled: boolean, port: number, requireKey: boolean) =>
    invoke<ApiServerStatus>('set_api_server', { enabled, port, requireKey }),
  newApiServerKey: () => invoke<ApiServerStatus>('new_api_server_key'),
  /** null removes the key. */
  setSearchKey: (key: string | null) => invoke<boolean>('set_search_key', { key }),
  hfRepoFiles: (repo: string) => invoke<HfFile[]>('hf_repo_files', { repo }),
  // cloud models with the user's key (keys in the OS credential store)
  cloudStatus: (conversationId: string | null = null) => invoke<CloudStatus>('cloud_status', { conversationId }),
  /** null removes the key (and the cached model list). */
  setCloudKey: (provider: CloudProvider, key: string | null) => invoke<CloudStatus>('set_cloud_key', { provider, key }),
  refreshCloudModels: (provider: CloudProvider) => invoke<CloudStatus>('refresh_cloud_models', { provider }),
  /** all = every cached model (settings); otherwise the picker's list. */
  listCloudModels: (all = false) => invoke<CloudModelsView>('list_cloud_models', { all }),
  cloudUsage: (conversationId: string | null, model: string) =>
    invoke<CloudUsageView>('cloud_usage', { conversationId, model }),
  // effort / fast mode under the message box, per conversation and model
  getModelControls: (conversationId: string | null, model: string | null) =>
    invoke<ModelControlsView>('get_model_controls', { conversationId, model }),
  setModelControls: (conversationId: string, model: string, effort: Effort | null, fast: boolean) =>
    invoke<ModelControlsView>('set_model_controls', { conversationId, model, effort, fast }),
  addHfModel: (repo: string, file: string, mmproj: string | null) =>
    invoke<CustomModelAdded>('add_hf_model', { repo, file, mmproj }),
  /** Opens the native file picker in the backend; null = cancelled. */
  importLocalGguf: () => invoke<CustomModelAdded | null>('import_local_gguf'),
  removeCustomModel: (modelId: string) => invoke<null>('remove_custom_model', { modelId }),
  clearFinishedDownloads: () => invoke<null>('clear_finished_downloads'),
  deleteModel: (runtime: RuntimeKind, name: string) => invoke<null>('delete_model', { runtime, name }),
  getLoadedModels: () => invoke<LoadedModel[]>('get_loaded_models'),
  unloadModel: (name: string) => invoke<null>('unload_model', { name }),

  // conversations
  listConversations: () => invoke<Conversation[]>('list_conversations'),
  /** By title and by the text of the messages, without accents. */
  searchConversations: (query: string) => invoke<SearchHit[]>('search_conversations', { query }),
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
    keepWorking: boolean,
    agentMode: 'auto' | 'computer' | 'code',
    onEvent: (e: ChatEvent) => void,
  ) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('send_message', {
      conversationId,
      text,
      model,
      attachments,
      keepWorking,
      agentMode,
      onEvent: channel,
    });
  },

  // files
  /** Opens the native file picker in the backend and stages the picked files. */
  pickAttachments: () => invoke<StagedAttachment[]>('pick_attachments'),
  /** Stages the files of the last native drop (paths never leave the backend). */
  attachDroppedFiles: () => invoke<StagedAttachment[]>('attach_dropped_files'),
  /** Fires after the backend recorded a native file drop. */
  onFilesDropped: (cb: () => void) => listen<number>('buro://files-dropped', () => cb()),
  removeAttachment: (id: string) => invoke<null>('remove_attachment', { id }),
  /** A long pasted text, staged as "texto-colado.txt". */
  attachPastedText: (text: string) => invoke<StagedAttachment>('attach_pasted_text', { text }),
  /** Opens the native save dialog in the backend. `false` = cancelled. */
  saveTextFile: (suggestedName: string, content: string) =>
    invoke<boolean>('save_text_file', { suggestedName, content }),
  telegramStatus: () => invoke<TelegramStatus>('telegram_status'),
  telegramConnect: (token: string) => invoke<TelegramStatus>('telegram_connect', { token }),
  telegramSetEnabled: (enabled: boolean) => invoke<TelegramStatus>('telegram_set_enabled', { enabled }),
  telegramDisconnect: () => invoke<TelegramStatus>('telegram_disconnect'),
  telegramStartPairing: () => invoke<TelegramStatus>('telegram_start_pairing'),
  telegramRemoveChat: (chatId: number) => invoke<TelegramStatus>('telegram_remove_chat', { chatId }),
  whatsappStatus: () => invoke<WhatsAppStatus>('whatsapp_status'),
  whatsappSetEnabled: (enabled: boolean) => invoke<WhatsAppStatus>('whatsapp_set_enabled', { enabled }),
  whatsappForget: () => invoke<WhatsAppStatus>('whatsapp_forget'),
  whatsappSetScope: (scope: WhatsAppScope) => invoke<WhatsAppStatus>('whatsapp_set_scope', { scope }),
  whatsappAddContact: (number: string, name: string) =>
    invoke<WhatsAppStatus>('whatsapp_add_contact', { number, name }),
  whatsappRemoveContact: (number: string) => invoke<WhatsAppStatus>('whatsapp_remove_contact', { number }),
  remoteStatus: () => invoke<RemoteStatus>('remote_status'),
  remoteConfigure: (enabled: boolean, relayUrl: string) =>
    invoke<RemoteStatus>('remote_configure', { enabled, relayUrl }),
  /** BURO runs the relay itself on the home network (phone on the same Wi-Fi). */
  remoteEnableHome: () => invoke<RemoteStatus>('remote_enable_home'),
  /** Natural voice (Piper): installed? which one to install? */
  ttsStatus: () => invoke<TtsStatus>('tts_status'),
  /** Speaks one message with the natural voice; returns the audio asset id. */
  speakMessage: (conversationId: string, messageId: string) =>
    invoke<string>('speak_message', { conversationId, messageId }),
  remoteStartPairing: () => invoke<RemoteStatus>('remote_start_pairing'),
  remoteConfirmPairing: (accept: boolean) => invoke<RemoteStatus>('remote_confirm_pairing', { accept }),
  remoteRevokeDevice: (deviceId: string) => invoke<RemoteStatus>('remote_revoke_device', { deviceId }),
  remoteSetDeviceScope: (deviceId: string, scope: string, allowed: boolean) =>
    invoke<RemoteStatus>('remote_set_device_scope', { deviceId, scope, allowed }),
  browserFrame: () => invoke<BrowserFrame | null>('browser_frame'),
  browserGo: (url: string) => invoke<BrowserFrame | null>('browser_go', { url }),
  browserClick: (x: number, y: number) => invoke<BrowserFrame | null>('browser_click', { x, y }),
  browserInput: (text: string | null, key: string | null) =>
    invoke<BrowserFrame | null>('browser_input', { text, key }),
  browserNav: (action: 'back' | 'forward' | 'reload' | 'up' | 'down') =>
    invoke<BrowserFrame | null>('browser_nav', { action }),
  browserClose: () => invoke<null>('browser_close'),
  /** Moves the browser into a window of its own (true) or back into the panel. */
  browserWindow: (on: boolean) => invoke<BrowserFrame | null>('browser_window', { on }),
  listTasks: () => invoke<TaskView[]>('list_tasks'),
  createTask: (text: string) => invoke<TaskView>('create_task', { text }),
  setTaskEnabled: (id: string, enabled: boolean) => invoke<TaskView[]>('set_task_enabled', { id, enabled }),
  deleteTask: (id: string) => invoke<TaskView[]>('delete_task', { id }),
  runTaskNow: (id: string) => invoke<null>('run_task_now', { id }),
  listSkills: () => invoke<SkillView[]>('list_skills'),
  setSkillEnabled: (id: string, enabled: boolean) => invoke<SkillView[]>('set_skill_enabled', { id, enabled }),
  saveCustomSkill: (skill: SkillDraft) =>
    invoke<SkillView[]>('save_custom_skill', {
      skill: {
        ...skill,
        category: '',
        builtin: null,
        needsUrl: false,
        needsDocument: false,
        requires: [],
        examples: [],
        official: false,
      },
    }),
  deleteCustomSkill: (id: string) => invoke<SkillView[]>('delete_custom_skill', { id }),
  listSkillFiles: (conversationId: string | null) => invoke<SkillFilesView>('list_skill_files', { conversationId }),
  readSkillFile: (id: string, conversationId: string | null) =>
    invoke<SkillFileText>('read_skill_file', { id, conversationId }),
  /** `hash`: of the text the person saw; needed to enable. */
  setSkillFileEnabled: (id: string, enabled: boolean, hash: string | null, conversationId: string | null) =>
    invoke<SkillFilesView>('set_skill_file_enabled', { id, enabled, hash, conversationId }),
  importSkill: (zip: boolean, conversationId: string | null) =>
    invoke<ImportedSkill | null>('import_skill', { zip, conversationId }),
  deleteImportedSkill: (id: string, conversationId: string | null) =>
    invoke<SkillFilesView>('delete_imported_skill', { id, conversationId }),
  mcpOverview: () => invoke<McpOverview>('mcp_overview'),
  mcpAddCatalog: (catalogId: string) => invoke<McpOverview>('mcp_add_catalog', { catalogId }),
  mcpAddManual: (server: McpManualServer) => invoke<McpOverview>('mcp_add_manual', { server }),
  mcpStart: (id: string) => invoke<McpOverview>('mcp_start', { id }),
  mcpStop: (id: string) => invoke<McpOverview>('mcp_stop', { id }),
  mcpSetEnabled: (id: string, enabled: boolean) => invoke<McpOverview>('mcp_set_enabled', { id, enabled }),
  mcpSetAllowReads: (id: string, allow: boolean) => invoke<McpOverview>('mcp_set_allow_reads', { id, allow }),
  mcpSetToolPolicy: (id: string, tool: string, policy: McpToolPolicy) =>
    invoke<McpOverview>('mcp_set_tool_policy', { id, tool, policy }),
  mcpSetSecret: (id: string, key: string, value: string) => invoke<McpOverview>('mcp_set_secret', { id, key, value }),
  mcpLogin: (id: string) => invoke<McpOverview>('mcp_login', { id }),
  mcpLoginCancel: () => invoke<boolean>('mcp_login_cancel'),
  mcpLogout: (id: string) => invoke<McpOverview>('mcp_logout', { id }),
  mcpRemove: (id: string) => invoke<McpOverview>('mcp_remove', { id }),
  listMemories: () => invoke<Memory[]>('list_memories'),
  addMemory: (content: string) => invoke<Memory>('add_memory', { content }),
  deleteMemory: (id: string) => invoke<boolean>('delete_memory', { id }),
  listAuditLog: (limit: number) => invoke<AuditEntry[]>('list_audit_log', { limit }),
  respondApproval: (approvalId: string, answer: 'once' | 'conversation' | 'deny') =>
    invoke<boolean>('respond_approval', { approvalId, answer }),
  stopGeneration: (conversationId: string) => invoke<boolean>('stop_generation', { conversationId }),
  getContextUsage: (conversationId: string | null, model: string | null) =>
    invoke<ContextUsage>('get_context_usage', { conversationId, model }),
  getConversationContext: (conversationId: string | null, model: string | null) =>
    invoke<ConversationContext>('get_conversation_context', { conversationId, model }),
  /** `member` null compacts every model of the conversation ("Compactar todos"). */
  compactContext: (conversationId: string, model: string | null, member: string | null) =>
    invoke<CompactResult[]>('compact_context', { conversationId, model, member }),
  undoCompaction: (conversationId: string, compactionId: string) =>
    invoke<Compaction>('undo_compaction', { conversationId, compactionId }),
  /** The bar after switching models: a summary by the new model, or a cutoff ("Começar do zero aqui"). */
  switchModelContext: (conversationId: string, model: string, choice: SwitchChoice) =>
    invoke<CompactResult>('switch_model_context', { conversationId, model, choice }),

  // outputs
  listOutputs: (conversationId: string | null) => invoke<OutputView[]>('list_outputs', { conversationId }),
  openOutput: (id: string) => invoke<null>('open_output', { id }),
  revealOutput: (id: string) => invoke<null>('reveal_output', { id }),
  /** Only after the person confirmed the site (`ExternalLink`). http and https only, checked again in Rust. */
  openExternalUrl: (url: string) => invoke<null>('open_external_url', { url }),
  previewOutput: (id: string) => invoke<OutputPreview>('preview_output', { id }),
  listCodingTools: () => invoke<CodingToolView[]>('list_coding_tools'),
  engineStatus: () => invoke<EngineView>('engine_status'),
  listPackages: () => invoke<PackageView[]>('list_packages'),
  /** Reads the models folder again (new files join, missing ones leave). */
  getModelsFolder: () => invoke<ModelsFolderView>('get_models_folder'),
  /** Native folder dialog; null = cancelled. */
  chooseModelsFolder: () => invoke<ModelsFolderView | null>('choose_models_folder'),
  resetModelsFolder: () => invoke<ModelsFolderView>('reset_models_folder'),
  /** Asks GitHub for the newest llama.cpp release (only on this click). */
  checkEngineUpdate: () => invoke<EngineUpdateView>('check_engine_update'),
  /** Installs a variant of the newest release (`latest`) or of the pinned one and puts it in use. */
  installEngine: (variantId: string, latest: boolean) => invoke<EngineView>('install_engine', { variantId, latest }),
  rollbackEngine: () => invoke<EngineView>('rollback_engine'),
  /** Asks for the folder (native dialog), then opens the tool in a terminal. `false` = cancelled. */
  launchCodingTool: (tool: CodingTool, model: string) => invoke<boolean>('launch_coding_tool', { tool, model }),
  /** Saves the Canvas text (native dialog in the backend). `null` = cancelled. */
  saveCanvas: (conversationId: string, title: string, text: string, format: 'docx' | 'pdf' | 'md') =>
    invoke<string | null>('save_canvas', { conversationId, title, text, format }),
  getAssetData: (id: string) => invoke<string>('get_asset_data', { id }),
  /** Opens the native save dialog in the backend. `false` = cancelled. */
  saveAssetCopy: (id: string, suggestedName: string | null) =>
    invoke<boolean>('save_asset_copy', { id, suggestedName }),

  // memory connector
  getMemoryStatus: () => invoke<MemoryStatus>('get_memory_status'),
  setModelGpuSplit: (model: string, percent: number | null) => invoke<null>('set_model_gpu_split', { model, percent }),
  resolveMemorySplit: (pendingId: string, model: string, percent: number, neverAsk: boolean) =>
    invoke<null>('resolve_memory_split', { pendingId, model, percent, neverAsk }),
  declineMemorySplit: (pendingId: string, gpuOnlyAlways: boolean) =>
    invoke<null>('decline_memory_split', { pendingId, gpuOnlyAlways }),
  setMemoryMode: (mode: MemoryMode) => invoke<null>('set_memory_mode', { mode }),

  // voice
  getSpeechStatus: () => invoke<SpeechStatus>('get_speech_status'),
  prepareSpeech: () => invoke<DownloadState | null>('prepare_speech'),
  transcribeAudio: (wavBase64: string, language: string | null) =>
    invoke<string>('transcribe_audio', { wavBase64, language }),

  // Group A: chat history controls (Regenerar, Editar, Ramificar daqui)
  /** Answers the last message again; `model` null = the model that wrote the answer. */
  regenerateMessage: (
    conversationId: string,
    messageId: string,
    model: string | null,
    onEvent: (e: ChatEvent) => void,
  ) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('regenerate_message', { conversationId, messageId, model, onEvent: channel });
  },
  getVersions: (conversationId: string) => invoke<ConversationVersions>('get_versions', { conversationId }),
  /** Puts another version of what follows the question `messageId` on screen. */
  showVersion: (conversationId: string, messageId: string, version: number) =>
    invoke<null>('show_version', { conversationId, messageId, version }),
  /** New text for a message of yours, answered again; what there was becomes another version. */
  editMessage: (
    conversationId: string,
    messageId: string,
    text: string,
    model: string | null,
    onEvent: (e: ChatEvent) => void,
  ) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<null>('edit_message', { conversationId, messageId, text, model, onEvent: channel });
  },
  /** A new conversation with the messages up to and including `messageId`. */
  forkConversation: (conversationId: string, messageId: string, title?: string) =>
    invoke<Conversation>('fork_conversation', { conversationId, messageId, title }),
  // Group B: local API server on the local network
  setApiServerLan: (enabled: boolean) => invoke<ApiServerStatus>('set_api_server_lan', { enabled }),
  /** Whether other programs may install models, and ask to delete them, through the API. */
  setApiServerManage: (enabled: boolean) => invoke<ApiServerStatus>('set_api_server_manage', { enabled }),
  /** "Respostas ao mesmo tempo": the model loads again with it at the next request. */
  setApiServerParallel: (parallel: number) => invoke<ApiServerStatus>('set_api_server_parallel', { parallel }),
  listApiDeleteAsks: () => invoke<ApiDeleteAsk[]>('list_api_delete_asks'),
  /** `false`: the request had already ended (2 minutes, or the program left). */
  answerApiDelete: (id: string, allow: boolean) => invoke<boolean>('answer_api_delete', { id, allow }),
  // Group D: per-model load settings ("Carregamento")
  getModelLoadInfo: (model: string) => invoke<ModelLoadInfo>('get_model_load_info', { model }),
  // Group L: agent work delegated to a local model, checked by the cloud
  /** Answer to the "Rodar no modelo local?" card; `remember` saves it as the policy. */
  resolveDelegateLocal: (pendingId: string, choice: 'local' | 'cloud', remember: boolean) =>
    invoke<null>('resolve_delegate_local', { pendingId, choice, remember }),
  /** "Gerar" / "Baixar e gerar" (`generate`) or "Só responder" (`chat`) on a "confirmMedia" card. */
  resolveMediaConfirm: (pendingId: string, choice: 'generate' | 'chat') =>
    invoke<null>('resolve_media_confirm', { pendingId, choice }),
  /** "Responder à mensagem": answers a message as plain chat (no image, video or action). */
  answerAsChat: (conversationId: string, userMessageId: string) =>
    invoke<null>('answer_as_chat', { conversationId, userMessageId }),
  /** "Refazer na nuvem" on a delegated answer the check rejected. */
  redoAgentInCloud: (conversationId: string, messageId: string) =>
    invoke<null>('redo_agent_in_cloud', { conversationId, messageId }),
  // Group O: "Conectar com OpenRouter" (OAuth PKCE in the system browser)
  /** Opens the browser, waits (up to 5 min) for the authorization and saves the key. */
  openrouterConnect: (enableCloud: boolean) => invoke<CloudStatus>('openrouter_connect', { enableCloud }),
  /** Cancels the connection in progress. `false`: none, or the key is already being saved. */
  openrouterConnectCancel: () => invoke<boolean>('openrouter_connect_cancel'),
};

export const DOWNLOAD_EVENT = 'buro://download';
/** Other programs asking to delete a model: carries the open requests, each time one opens or ends. */
export const API_DELETE_ASKS_EVENT = 'buro://api-delete-asks';
export const UPDATE_EVENT = 'buro://update';
/** Download progress of an engine change. */
export const ENGINE_EVENT = 'buro://engine-progress';
export const UPDATE_AVAILABLE_EVENT = 'buro://update-available';
export const JOB_EVENT = 'buro://job-event';
export const VOICE_EVENT = 'buro://voice-keyboard';
export const CHAT_EVENT = 'buro://chat-event';
/** The settings changed, here or on a paired phone: carries all of them. */
export const SETTINGS_EVENT = 'buro://settings-changed';
/** A paired phone deleted a conversation: carries its id. */
export const CONVERSATION_DELETED_EVENT = 'buro://conversation-deleted';
