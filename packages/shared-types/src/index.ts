// IPC contract between the Rust core and the UI. These types mirror the
// serde representation of the Rust structs (camelCase fields). When a Rust
// type changes, update it here in the same commit.

export type Capability =
  | 'CHAT'
  | 'REASONING'
  | 'CODING'
  | 'TOOLS'
  | 'VISION'
  | 'IMAGE_GENERATION'
  | 'IMAGE_EDITING'
  | 'SPEECH_TO_TEXT'
  | 'TEXT_TO_SPEECH'
  | 'VIDEO_GENERATION'
  | 'EMBEDDINGS'
  | 'RERANKING'
  | 'BROWSER_AGENT'
  | 'COMPUTER_USE'
  | 'WEB_SEARCH';

export type RuntimeKind = 'ollama' | 'llamaCpp' | 'sdCpp' | 'whisperCpp' | 'piper' | 'cloud';

// ---------------------------------------------------------------- hardware

export type OsFamily = 'windows' | 'linux' | 'macOs' | 'other';
export type GpuVendor = 'nvidia' | 'amd' | 'intel' | 'apple' | 'other';
export type Backend = 'cuda' | 'rocm' | 'vulkan' | 'metal' | 'directMl' | 'cpu';
export type MachineTier = 'excellent' | 'good' | 'basic' | 'limited';

export interface GpuInfo {
  vendor: GpuVendor;
  model: string;
  vramTotal: number | null;
  vramAvailable: number | null;
  driver: string | null;
  computeCapability: string | null;
  unifiedMemory: boolean;
  integrated: boolean;
  backends: Backend[];
}

export interface StorageInfo {
  name: string;
  mountPoint: string;
  total: number;
  available: number;
  removable: boolean;
}

export interface HardwareProfile {
  os: { family: OsFamily; name: string; version: string };
  architecture: string;
  cpu: { brand: string; physicalCores: number | null; threads: number };
  ramTotal: number;
  ramAvailable: number;
  gpus: GpuInfo[];
  storage: StorageInfo[];
  detectedAt: string;
}

export interface HardwareView {
  profile: HardwareProfile;
  tier: MachineTier;
}

// ---------------------------------------------------------------- runtimes

export interface RuntimeStatus {
  kind: RuntimeKind;
  installed: boolean;
  running: boolean;
  version: string | null;
  executable: string | null;
  endpoint: string;
  managed: boolean;
}

export interface LoadedModel {
  name: string;
  size: number;
  sizeVram: number;
  expiresAt: string | null;
}

// ---------------------------------------------------------------- registry

export type TrustLevel = 'verified' | 'curated' | 'community';

export interface ModelVariant {
  id: string;
  label: string;
  quantization: string;
  downloadSize: number;
  memoryRequired: number;
  runtimeRefs: {
    ollama: string | null;
    huggingFace: {
      repo: string;
      file: string;
      size: number | null;
      sha256: string | null;
      mmproj?: { file: string; size: number; sha256: string };
    } | null;
  };
  default: boolean;
}

export interface ModelDescriptor {
  id: string;
  name: string;
  provider: string;
  source: 'curated' | 'community';
  family: string;
  version: string;
  description: string;
  capabilities: Capability[];
  variants: ModelVariant[];
  license: { id: string; name: string; url: string | null; commercialUse: boolean };
  parameters: number;
  activeParameters: number | null;
  contextLength: number;
  supportedRuntimes: RuntimeKind[];
  hardwareRequirements: { minMemory: number; gpuRecommended: boolean };
  quality: number;
  trustLevel: TrustLevel;
  tags: string[];
  lastUpdated: string;
}

export type Rating = 'excellent' | 'good' | 'compatible' | 'slow' | 'notRecommended' | 'incompatible';

export type Placement = 'gpu' | 'hybrid' | 'cpu' | 'none';

export type ReasonCode =
  | 'fitsInGpu'
  | 'partialGpuOffload'
  | 'cpuOnly'
  | 'tightMemory'
  | 'insufficientMemory'
  | 'insufficientDisk'
  | 'runtimeUnavailable'
  | 'alreadyInstalled'
  | 'mixtureOfExperts';

export interface Recommendation {
  modelId: string;
  modelName: string;
  variantId: string;
  variantLabel: string;
  ollamaRef: string | null;
  installRef: string | null;
  rating: Rating;
  placement: Placement;
  score: number;
  downloadSize: number;
  memoryRequired: number;
  installed: boolean;
  reasons: ReasonCode[];
}

export interface CatalogEntry {
  descriptor: ModelDescriptor;
  recommendation: Recommendation;
  unverified: boolean;
}

export interface RecommendationsView {
  capability: Capability;
  top: CatalogEntry | null;
  others: CatalogEntry[];
  freeDisk: number | null;
}

export interface InstalledModelView {
  name: string;
  runtime: RuntimeKind;
  size: number;
  displayName: string;
  modelId: string | null;
  description: string | null;
  capabilities: Capability[];
  quantization: string | null;
  parameterSize: string | null;
  curated: boolean;
  /** The files belong to another program (the person's models folder): never deleted by BURO. */
  linked: boolean;
}

/** Configurações → Modelos → Funções. */
export interface RoleModels {
  vision: string | null;
  coding: string | null;
  reasoning: string | null;
  agent: string | null;
  subagent: string | null;
}

/** Configurações → Modelos → "Pasta dos modelos". */
export interface ModelsFolderView {
  folder: string;
  defaultFolder: string;
  isDefault: boolean;
  /** False when the disk is unplugged or the folder was moved. */
  available: boolean;
  freeBytes: number | null;
  /** Models of other programs in use from the folder. */
  found: number;
  skipped: { file: string; reason: string }[];
}

/** An engine BURO uses ("Pacotes instalados"). */
export interface PackageView {
  name: string;
  purpose: string;
  version: string;
  installed: boolean;
  ownUpdate: boolean;
}

// ---------------------------------------------------------------- downloads

export type DownloadStatus = 'queued' | 'downloading' | 'verifying' | 'completed' | 'failed' | 'cancelled';

export interface DownloadState {
  id: string;
  modelRef: string;
  modelId: string | null;
  status: DownloadStatus;
  phase: string;
  totalBytes: number;
  completedBytes: number;
  bytesPerSecond: number;
  etaSeconds: number | null;
  attempts: number;
  error: string | null;
  startedAt: string;
  updatedAt: string;
}

// ---------------------------------------------------------------- settings

export type Theme = 'system' | 'light' | 'dark';

export interface AppSettings {
  onboardingCompleted: boolean;
  autoMode: boolean;
  chatModel: string | null;
  /** A model for each kind of work; null = the main model or BURO's choice. */
  roleModels: RoleModels;
  theme: Theme;
  showDetails: boolean;
  /** Tokens; 0 = "Automático" (BURO picks per model). */
  contextWindow: number;
  /** Set by the desktop when it saves (an explicit 8192 is not the old default). */
  contextMigrated?: boolean;
  autoInstall: boolean;
  /** "Modo sem censura": regras de prompt relaxadas e respostas mesmo com capacidade pendente. */
  uncensoredMode: boolean;
  /** Teclado de voz: Ctrl+Alt+Espaço dictates into any program (off by default). */
  voiceKeyboard: boolean;
  /** Looks for a new BURO version on GitHub at launch (nothing installs without a click). */
  checkUpdates: boolean;
  /** Installs a version found at launch without a click (BURO restarts). Off by default. */
  installUpdates: boolean;
  /** Loads the chat model in the background when the app opens (only when it fits without asking). */
  preloadModel: boolean;
  /** Frees the GPU after this many idle minutes (0 = never). */
  freeGpuAfterMinutes: number;
  imageModel: string | null;
  speechModel: string | null;
  /** Language spoken to BURO (`pt`, `en`, … or `auto`); the phone and audio attachments use it. */
  speechLanguage: string;
  /** After a transcription, the loaded local model fixes technical names (off by default; never the cloud). */
  speechFixNames: boolean;
  internet: InternetAccess;
  searxngUrl: string | null;
  memoryMode: MemoryMode;
  agentPermissions: AgentPermissions;
  /** "Ouvir": system voice or BURO's natural voice; null until chosen. */
  speakMode: 'system' | 'neural' | null;
  /** Preferred natural voice install reference (`piper:<model>/<variant>`). */
  ttsVoice: string | null;
  modelGpuPercent: Record<string, number>;
  /** Cloud models with the user's own key (off by default). */
  cloud: CloudSettings;
}

/** A change to the settings: only what it names is saved, the rest stays as it is on the computer. */
export type SettingsPatch = Partial<Omit<AppSettings, 'cloud' | 'roleModels'>> & {
  cloud?: Partial<CloudSettings>;
  roleModels?: Partial<RoleModels>;
};

export interface CloudSettings {
  /** OpenAI image model; null/absent keeps image generation local. */
  imageModel?: string | null;
  enabled: boolean;
  /** "Automático" may answer with a cloud model when no local model can. */
  useInAuto: boolean;
  dailyLimitCents: number;
  conversationLimitCents: number;
  /** API root of "Outro provedor compatível". */
  customUrl: string | null;
  /** Cloud model references shown in the picker besides the curated ones. */
  pinned: string[];
  /** Agent work of a cloud model done by a local model, then checked by the cloud. */
  delegateAgents: DelegateAgents;
}

/** `ask`: a card each time; `local`: an installed local model without asking; `off`: never. */
export type DelegateAgents = 'ask' | 'local' | 'off';

/** How a local model's agent work fared in the cloud model's check. */
/** `failed`: the local model stopped with an error before anything was checked. */
export type DelegationVerdict = 'running' | 'approved' | 'fixed' | 'rejected' | 'failed' | 'unchecked';

/** "Feito no <local> · conferido por <cloud>". */
export interface AgentDelegation {
  executor: string;
  executorRef: string;
  reviewer: string;
  reviewerRef: string;
  verdict: DelegationVerdict;
  /** Local runs (1, or 2 after a redo). */
  rounds: number;
  localTokens: number;
  cloudTokens: number;
  problems: string[];
  /** Why the check did not happen (spending limit, unreadable answer). */
  note?: string;
  userMessageId: string;
  /** The agent intent (`computerTask` or `browserTask`), for "Refazer na nuvem". */
  intent?: string;
  /** "Refazer na nuvem" was used. */
  redone?: boolean;
}

// ---------------------------------------------------------------- cloud

export type CloudProvider = 'openrouter' | 'anthropic' | 'openai' | 'google' | 'ollama' | 'custom';
export type ModelRole =
  | 'coordinator'
  | 'reasoning'
  | 'coding'
  | 'agent'
  | 'vision'
  | 'longContext'
  | 'writing'
  | 'multilingual'
  | 'fast'
  | 'cheap';
export type Tier = 'low' | 'medium' | 'high';

export interface Pricing {
  /** US dollars per million tokens. */
  inputPerMillion: number;
  outputPerMillion: number;
}

export interface CuratedNotes {
  family: string;
  name: string;
  maker: string;
  summary: string;
  strengths: string[];
  bestFor: string[];
  cautions: string[];
  roles: ModelRole[];
  speed: Tier;
  quality: Tier;
}

/** A cloud model's card ("ficha"): from the provider's API plus BURO's notes. */
export interface CloudModelCard {
  /** `cloud:<provider>/<id>`. */
  reference: string;
  provider: CloudProvider;
  id: string;
  name: string;
  description: string | null;
  contextLength: number | null;
  maxOutputTokens: number | null;
  /** null: paid by plan (Ollama Cloud) or not reported. */
  pricing: Pricing | null;
  input: { text: boolean; image: boolean; audio: boolean; video: boolean; file: boolean };
  tools: boolean;
  reasoning: boolean;
  parametersB: number | null;
  activeParametersB: number | null;
  openWeights: boolean | null;
  curated: CuratedNotes | null;
  /** Reasoning effort the provider lets BURO choose. */
  effort: EffortControl | null;
  /** The provider has a paid fast mode for it (Claude Opus). */
  fastMode: boolean;
}

// ------------------------------------------------- controls under the message box

/** `off`/`on`: thinking switch; the rest: named effort levels. */
export type Effort = 'off' | 'on' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';

export interface EffortControl {
  /** Lowest first; `off` first when thinking can be turned off. */
  levels: Effort[];
  default: Effort | null;
}

export interface ModelControlSpec {
  effort: EffortControl | null;
  /** The provider can route to its fastest servers (OpenRouter). */
  fast: boolean;
}

export interface ModelControlsEntry {
  /** The model these controls apply to (the one "Automático" would use). */
  model: string;
  displayName: string;
  cloud: boolean;
  spec: ModelControlSpec;
  effort: Effort | null;
  fast: boolean;
}

/** One entry per model of the conversation (one today; a team in F13). */
export interface ModelControlsView {
  models: ModelControlsEntry[];
}

export type UsageUnit = 'usd' | 'percent' | 'requests';

export interface UsageBar {
  label: string;
  used: number;
  /** null: just a number, no limit. */
  limit: number | null;
  unit: UsageUnit;
  resetsAt: string | null;
}

export interface CloudUsageView {
  provider: CloudProvider;
  providerLabel: string;
  /** Spending counted by BURO against its own limits. */
  buro: UsageBar[];
  /** What the provider reports (empty when it reports nothing). */
  providerBars: UsageBar[];
  notes: string[];
}

export interface CloudModelView extends CloudModelCard {
  displayName: string;
  capabilities: Capability[];
  pinned: boolean;
  priceLabel: string;
}

export interface CloudModelsView {
  available: boolean;
  reason: string | null;
  models: CloudModelView[];
}

export interface CloudProviderStatus {
  id: CloudProvider;
  label: string;
  hasKey: boolean;
  requiresKey: boolean;
  baseUrl: string | null;
  keysUrl: string | null;
  modelCount: number;
  fetchedAt: string | null;
}

export interface CloudStatus {
  available: boolean;
  reason: string | null;
  providers: CloudProviderStatus[];
  spentTodayUsd: number;
  spentConversationUsd: number;
  dailyLimitUsd: number;
  conversationLimitUsd: number;
}

export type MemoryMode = 'ask' | 'allowRam' | 'gpuOnly';

export interface GpuStatus {
  name: string;
  total: number;
  free: number | null;
  integrated: boolean;
}

export interface LoadedSplit {
  name: string;
  size: number;
  sizeVram: number;
  sizeRam: number;
  gpuPercent: number;
  chosenPercent: number | null;
}

export interface MemoryStatus {
  gpus: GpuStatus[];
  vramTotal: number;
  ramTotal: number;
  ramAvailable: number;
  loaded: LoadedSplit[];
  mode: MemoryMode;
}

export type InternetAccess = 'off' | 'limited' | 'full';

/** What the agent may do on the PC without asking. */
export type AgentPermissions = 'ask' | 'allowEdits' | 'allowAll';

export interface WebSource {
  index: number;
  title: string;
  url: string;
  provider: string;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  logDir: string;
  dbPath: string;
  modelsDir: string;
  registryVersion: number;
  registryUpdatedAt: string;
  registryOrigin: 'bundled' | 'cached';
  registryModels: number;
  /** Build has a signing key and can fetch the signed official catalog. */
  registryRemoteEnabled: boolean;
  /** Running on another data folder (BURO_DATA_DIR), which the window's own storage does not follow. */
  customDataDir: boolean;
}

// ---------------------------------------------------------------- conversations

export type Role = 'user' | 'assistant' | 'system' | 'notice';
export type MessageStatus = 'complete' | 'streaming' | 'error' | 'cancelled';

export interface Conversation {
  id: string;
  title: string;
  createdAt: string;
  updatedAt: string;
  parentId?: string;
}

/** A piece of the text around a match; `hit`: it is what was searched for. */
export interface SnippetPart {
  text: string;
  hit: boolean;
}

export interface MessageHit {
  messageId: string;
  role: Role;
  snippet: SnippetPart[];
}

/** A conversation found by its title, by its messages (the newest ones) or both. */
export interface SearchHit {
  conversation: Conversation;
  messages: MessageHit[];
}

/** A question on screen with more than one version of what follows ("Regenerar", "Editar"). */
export interface TurnVersions {
  /** The question. */
  messageId: string;
  /** The one on screen, from 1. */
  active: number;
  total: number;
  /** The question is not the same in all of them. */
  edited: boolean;
}

export interface ConversationVersions {
  turns: TurnVersions[];
  /** Messages in the versions that are not on screen. */
  archived: string[];
}

export interface Execution {
  id: string;
  messageId: string;
  plan: unknown;
  model: string | null;
  runtime: string | null;
  locality: 'LOCAL' | 'CLOUD';
  promptTokens: number | null;
  completionTokens: number | null;
  latencyMs: number | null;
  firstTokenMs: number | null;
  error: string | null;
  createdAt: string;
  /** US dollars (cloud models only). */
  costUsd: number | null;
}

export interface Message {
  id: string;
  conversationId: string;
  role: Role;
  content: string;
  status: MessageStatus;
  createdAt: string;
  execution: Execution | null;
  meta: MessageMeta | null;
}

/** What a confirmed media request makes. */
export type MediaKind = 'image' | 'imageEdit' | 'video';

/** `stop`: the person clicked "Parar"; `newMessage`: a newer message took over; `appClosed`: the app was closed. */
export type MediaCancelReason = 'stop' | 'newMessage' | 'appClosed';

/** Structured payload of non-text messages. */
export type MessageMeta =
  | {
      /** Generated media: a still image, or a short WebM video. */
      type: 'image' | 'video';
      status: 'generating' | 'done' | 'failed' | 'cancelled';
      model?: string;
      assetId?: string;
      prompt?: string;
      request?: string;
      seed?: number;
      width?: number;
      height?: number;
      steps?: number;
      durationMs?: number;
      freedModels?: string[];
      error?: string;
      /** Why a cancelled generation stopped: "Parar" or a newer message. */
      cancelReason?: MediaCancelReason;
      /** The message that asked for it ("Responder à mensagem" answers it). */
      userMessageId?: string;
    }
  | {
      /** "Quer que eu gere…?": every image, edit, video (or its model download) waits for a click. */
      type: 'confirmMedia';
      pendingId: string;
      kind: MediaKind;
      /** What will be made (the subject of the request). */
      prompt: string;
      /** The model is not installed: "Baixar e gerar" downloads it first. */
      needsDownload?: { modelName: string; size: number } | null;
      /** `accepted`: generating; `answered`: answered as plain chat; `branched`: a copy in a branch. */
      status: 'waiting' | 'accepted' | 'answered' | 'declined' | 'branched';
      /** The turn was already answered as chat (Telegram, WhatsApp, the phone, a scheduled task, a Guru team): only "Gerar". */
      remote?: boolean;
      /** A Guru member makes it with its own model. */
      team?: { model: string; alias: string };
    }
  | {
      type: 'agent';
      status: 'running' | 'done' | 'cancelled' | 'failed';
      steps: AgentStep[];
      durationMs?: number;
      error?: string;
      stoppedReason?: string | null;
      /** What the steps show about the project's last change; null: nothing to check changed. */
      verification?: 'passed' | 'failed' | 'notRun' | null;
      /** The work was done by a local model and checked by a cloud one. */
      delegation?: AgentDelegation;
    }
  | {
      type: 'answer';
      web: boolean;
      query: string;
      sources: WebSource[];
      searchErrors: string[];
      /** Skill that produced this answer. */
      skill?: string | null;
      /** Files saved with the answer (e.g. a full transcript). */
      files?: { assetId: string; name: string }[];
    }
  | { type: 'fix'; fix: 'internetFull'; retry: string; skill?: string }
  /** The model struggled: a stronger one that fits, installed or to install. */
  | {
      type: 'escalate';
      modelRef: string;
      modelId: string;
      modelName: string;
      installed: boolean;
      downloadSize: number;
      retry: string;
      /** "Instalar sozinho" + "Autorizar tudo": done without a click. */
      auto: boolean;
    }
  /** A settings change the person asked for in the chat, applied on confirmation. */
  | { type: 'appAction'; patch: Partial<AppSettings>; label: string; route?: RouteRecord }
  /** A spoken answer (natural voice), played in the chat. */
  | { type: 'audio'; assetId: string; autoplay?: boolean }
  | { type: 'browser'; url: string }
  | { type: 'task'; taskId: string; route?: RouteRecord }
  /** "Guardei na memória" / "Apaguei da memória": a chat memory command's result. */
  | { type: 'memory'; route?: RouteRecord }
  /**
   * A rule answered on its own (clock, arithmetic, an app opened…): only its
   * route record, for the "Depuração" panel. Notices with a meta of their own
   * (task, memory, appAction) carry it under `route` instead.
   */
  | { type: 'route'; route: RouteRecord }
  /** `transcript`: what was heard in an audio file (the model read it too). */
  | { type: 'attachments'; items: (StagedAttachment & { transcript?: string })[] }
  /** The "Contexto compactado" line; `summary` is shown by "Ver resumo". */
  | {
      type: 'compaction';
      status: 'running' | 'active' | 'superseded' | 'undone' | 'failed';
      progress?: string;
      compactionId?: string;
      member?: string;
      model?: string | null;
      messageCount?: number;
      tokensBefore?: number;
      tokensAfter?: number;
      automatic?: boolean;
      summary?: string;
      /** "Começar do zero aqui": the earlier messages are out, with no summary. */
      cutoff?: boolean;
    }
  /** A chat command ("compacte a conversa"); not part of what the model reads. */
  | { type: 'contextCommand' }
  | {
      type: 'memorySplit';
      pendingId: string;
      model: string;
      neededBytes: number;
      vramBytes: number;
      ramAvailable: number;
      suggestedPercent: number;
      /** `branched`: a copy in a branch; the request stayed in the original (no `pendingId`). */
      status: 'waiting' | 'resumed' | 'declined' | 'branched';
      chosenPercent?: number;
    }
  | {
      type: 'installRequired';
      capability: Capability;
      pendingId: string;
      /** `branched`: a copy in a branch; the request stayed in the original (no `pendingId`). */
      status: 'waiting' | 'resumed' | 'branched';
      autoInstall: boolean;
      installRef?: string;
      modelName?: string;
      /** Confirmed on a "confirmMedia" card: what runs after the install, without routing again. */
      mediaKind?: MediaKind;
      prompt?: string;
      /** Parked by a message typed in the desktop: the resumed turn can show cards. */
      desktop?: boolean;
    }
  | {
      /** "Rodar no modelo local?": a cloud model's agent work offered to a local model. */
      type: 'delegateLocal';
      pendingId: string;
      /** `cloud`: the person chose the cloud; `branched`: a copy in a branch (no `pendingId`). */
      status: 'waiting' | 'downloading' | 'resumed' | 'cloud' | 'branched';
      executor: {
        ref: string;
        name: string;
        modelId: string | null;
        installed: boolean;
        downloadSize: number;
      };
      reviewer: { ref: string; name: string };
      /** The cloud model was picked by hand under the message box. */
      explicit: boolean;
      /** The model picked by hand (`null`: "Automático"), kept for the resumed request. */
      explicitModel?: string | null;
      /** The agent intent the turn had found (`computerTask` or `browserTask`). */
      intent?: string;
    }
  | {
      /** Guru: the coordinator handed a part of the request to a team member. */
      type: 'delegation';
      from: string;
      to: string;
      task: string;
    }
  | {
      /** Guru: background work of a team member (an image). */
      type: 'teamJob';
      alias: string;
      ok?: boolean;
      status?: 'running';
    };

// ---------------------------------------------------------------- team (Guru)

export interface TeamMember {
  alias: string;
  model: string;
  role: 'coordinator' | 'member';
}

export type TeamKind = 'chat' | 'image';

export interface TeamMemberView extends TeamMember {
  displayName: string;
  cloud: boolean;
  kind: TeamKind;
}

export interface TeamCandidate {
  model: string;
  displayName: string;
  cloud: boolean;
  kind: TeamKind;
  suggestedAlias: string;
}

export interface TeamView {
  members: TeamMemberView[];
  localOnly: boolean;
  candidates: TeamCandidate[];
}

// ---------------------------------------------------------------- updates

export interface UpdateInfo {
  currentVersion: string;
  /** `null` when this is the latest version. */
  version: string | null;
  notes: string | null;
  date: string | null;
}

export interface UpdateProgress {
  done: number;
  total: number | null;
  status: 'downloading' | 'installing' | 'failed';
  error: string | null;
}

export type ExportFormat = 'markdown' | 'json' | 'html';

export interface TtsStatus {
  supported: boolean;
  ready: boolean;
  recommendedRef: string | null;
  recommendedName: string | null;
  recommendedSize: number | null;
}

export interface ContextUsage {
  model: string | null;
  /** Catalog name ("Qwen3 4B"), when known. */
  modelName: string | null;
  runtime: RuntimeKind | null;
  contextWindow: number;
  /**
   * `contextWindow` is BURO's pick for this model: the setting is "Automático" (local), or the model
   * runs in the cloud (always the most the model takes). False when the model has its own override.
   */
  contextAuto: boolean;
  modelMaxContext: number | null;
  systemTokens: number;
  messageTokens: number;
  reservedTokens: number;
  freeTokens: number;
  messagesIncluded: number;
  messagesTotal: number;
  lastMeasuredPromptTokens: number | null;
  estimated: boolean;
  /** Which model of the conversation (`main` today; one per model of a team later). */
  member: string;
  /** Tokens of the summary that stands in for the compacted messages. */
  summaryTokens: number;
  compaction: Compaction | null;
  /** The prompt without compaction (instructions + every message). */
  uncompactedTokens: number;
  /** Automatic compaction starts above this many prompt tokens. */
  autoCompactAt: number;
  /** A compaction was undone: automatic waits for a manual one. */
  autoPaused: boolean;
  /** There are old messages "Compactar agora" can summarize. */
  canCompact: boolean;
}

/** Old messages of a conversation summarized for one model's prompt. The messages stay. */
export interface Compaction {
  id: string;
  conversationId: string;
  member: string;
  model: string | null;
  throughMessageId: string;
  messageCount: number;
  /** Empty for a cutoff. */
  summary: string;
  /** "Começar do zero aqui": the earlier messages left out, with no summary. */
  cutoff: boolean;
  tokensBefore: number;
  tokensAfter: number;
  automatic: boolean;
  noticeMessageId: string | null;
  createdAt: string;
  undoneAt: string | null;
}

/** Context of every model of a conversation (one today). */
export interface ConversationContext {
  members: ContextUsage[];
}

/** "Compactar agora" from the phone: runs in the background on the computer. */
export interface CompactStart {
  started: boolean;
  /** Why it did not start. */
  message: string | null;
}

export interface CompactResult {
  compacted: boolean;
  /** Why nothing was compacted. */
  message: string | null;
  compaction: Compaction | null;
}

export interface OutputView {
  id: string;
  conversationId: string;
  messageId: string | null;
  kind: string;
  path: string;
  createdAt: string;
  fileName: string;
  size: number | null;
  exists: boolean;
}

/** A coding agent BURO can open on a local model ("Usar com Claude Code, Codex e OpenCode"). */
export type CodingTool = 'claudeCode' | 'codex' | 'openCode';

export interface CodingToolView {
  tool: CodingTool;
  label: string;
  installed: boolean;
  /** How to install it when it is missing. */
  installCommand: string;
}

/** A variant of the engine (CUDA 13, CUDA 12, Vulkan, CPU…) that runs on this computer. */
export interface EngineVariant {
  id: string;
  label: string;
  help: string;
  /** Download of this variant, in bytes. */
  size: number;
  current: boolean;
  recommended: boolean;
}

/** Configurações → Avançado → Motor de IA. */
export interface EngineView {
  installed: boolean;
  /** The llama.cpp release in use (b12007, b12668…). */
  tag: string;
  /** The release this BURO version ships with. */
  pinnedTag: string;
  variant: string | null;
  /** The build before the last change, to go back to. */
  previous: string | null;
  variants: EngineVariant[];
}

export interface EngineUpdateView {
  current: string;
  latest: string;
  newer: boolean;
  size: number;
}

export interface EngineProgress {
  done: number;
  total: number;
}

/** A file shown inside BURO ("Ver"). */
export interface OutputPreview {
  fileName: string;
  /** text: paragraphs; sheets: "Planilha: nome" sections with "a | b" rows; slides: "Slide N:" sections. */
  kind: 'text' | 'sheets' | 'slides';
  text: string;
  truncated: boolean;
}

export interface ExecutionPlan {
  intent: string;
  requiredCapabilities: Capability[];
  steps: { capability: Capability; available: boolean }[];
  missing: Capability[];
  primary: Capability;
  /** How the turn was routed (absent in plans stored before it existed). */
  route?: RouteRecord;
}

/** The engine's own measurements of an answer (`EngineTimings` in Rust); times in microseconds. */
export interface EngineTimings {
  /** Prompt tokens read (the ones reused from the cache are not here). */
  promptTokens: number;
  promptUs: number;
  generatedTokens: number;
  generationUs: number;
  /** Prompt tokens reused from the engine's cache. */
  cachedTokens: number;
}

/** What the backend adds to the stored plan of an answer; each is absent when unknown. */
export interface AnswerPlanExtras {
  /** What the engine ran with ("Ligado: flash attention…"). */
  engine?: string;
  /** `length`: the size limit cut the answer. */
  stopReason?: 'length';
  timings?: EngineTimings;
}

/** What decided the route of a turn. */
export type RouteSource =
  'rules' | 'arbiter' | 'skill' | 'mcp' | 'tool-path' | 'delegation' | 'media-card' | 'shortcut';

/** The route of one turn, stored in the answer's plan (`route`). */
export interface RouteRecord {
  /** camelCase intent: `conversation`, `imageGeneration`, `computerTask`… */
  intent: string;
  /** 0..100. */
  confidence: number;
  source: RouteSource;
  /** Which rule answered (`clock`, `arithmetic`, `task`, `memory`, `appQuery`, `vagueCreate`, `appAction`). */
  shortcut?: string;
  skill?: string;
  /** MCP server the request pointed at. */
  mcp?: string;
  /** Tools called (names and whether they worked; never arguments or output). */
  tools: { name: string; ok: boolean }[];
  /** The loaded model's verdict, when it was asked; `used` = it changed the route. */
  arbiter?: { intent: string; confidence: number; used: boolean };
  routingMs: number;
  firstTokenMs?: number;
}

/** The bar shown after switching models mid-conversation ("Manter tudo" changes nothing). */
export type SwitchChoice = 'summarize' | 'fresh';

export type ChatEvent =
  | {
      event: 'started';
      data: {
        userMessage: Message;
        assistantMessageId: string;
        model: string;
        runtime: RuntimeKind;
        plan: ExecutionPlan;
      };
    }
  | { event: 'delta'; data: { text: string } }
  | { event: 'notice'; data: { message: Message } }
  /** A stored message changed mid-turn (an audio attachment's transcript). */
  | { event: 'messageUpdated'; data: { message: Message } }
  | { event: 'finished'; data: { message: Message } }
  | { event: 'failed'; data: { code: string; error: string; message: Message | null } }
  | {
      event: 'progress';
      data: { messageId: string; label: string; current: number | null; total: number | null };
    }
  | { event: 'agent'; data: { messageId: string; event: AgentEvent } }
  /** Opens a side panel so the work shows as it happens. */
  | { event: 'showPanel'; data: { panel: 'browser' | 'activity' } };

// ---------------------------------------------------------------- MCP

export type McpToolRisk = 'read' | 'write' | 'destructive';
export type McpToolPolicy = 'ask' | 'allow' | 'off';
export type McpServerState = 'stopped' | 'installing' | 'starting' | 'running' | 'failed';

export interface McpServerStatus {
  state: McpServerState;
  message: string | null;
  tools: number;
  /** The server answered that the person must sign in. */
  needsLogin: boolean;
}

export interface McpToolView {
  name: string;
  description: string;
  risk: McpToolRisk;
  policy: McpToolPolicy;
}

export interface McpCatalogItem {
  id: string;
  name: string;
  description: string;
  publisher: string;
  homepage: string;
  source: string;
  needsInternet: boolean;
  needsToken: boolean;
  added: boolean;
}

export interface McpServerView {
  id: string;
  name: string;
  description: string;
  fromCatalog: boolean;
  source: string;
  needsInternet: boolean;
  enabled: boolean;
  allowReads: boolean;
  installed: boolean;
  status: McpServerStatus;
  params: { key: string; label: string; value: string }[];
  secrets: { key: string; label: string; helpUrl: string; set: boolean }[];
  /** `null`: a server without login by the browser. */
  login: { signedIn: boolean } | null;
  tools: McpToolView[];
}

export interface McpOverview {
  catalog: McpCatalogItem[];
  catalogError: string | null;
  servers: McpServerView[];
}

/** A server added by hand in Configurações → Ferramentas. */
export interface McpManualServer {
  name: string;
  kind: 'npm' | 'pypi' | 'http' | 'exe';
  package: string;
  version: string;
  bin: string;
  args: string[];
  url: string;
  tokenEnv: string;
}

/** What the phone shows (`listMcpServers`). */
export interface McpServerSummary {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  state: McpServerState;
  message: string | null;
  needsInternet: boolean;
  tools: McpToolView[];
}

export interface ApprovalRequest {
  approvalId: string;
  permission: string;
  risk: 'READ_ONLY' | 'SAFE_ACTION' | 'WRITE' | 'DESTRUCTIVE' | 'PRIVILEGED';
  target: string;
  summary: string;
  canAllowConversation: boolean;
  /** Who provides the tool: "BURO" or e.g. "servidor MCP SQLite". */
  origin: string;
  /** A tool result earlier in this request tried to give the assistant orders. */
  afterInjection: boolean;
  /** What it would change in a file, line by line (unified diff). */
  diff?: string | null;
}

export type AgentEvent =
  | { kind: 'stepStarted'; stepId: string; tool: string; summary: string }
  | {
      kind: 'stepCompleted';
      stepId: string;
      ok: boolean;
      summary: string;
      detail: string;
      images: string[];
      /** Line-by-line changes to a project file (unified diff). */
      diff?: string | null;
      /** The command ran and ended with this code. */
      exitCode?: number | null;
    }
  | ({ kind: 'approvalRequired' } & ApprovalRequest)
  | { kind: 'approvalResolved'; approvalId: string; allowed: boolean }
  | { kind: 'textReset' };

export interface AgentStep {
  stepId: string;
  tool: string;
  summary: string;
  ok?: boolean;
  detail?: string;
  decision?: string;
  /** Asset ids of images the step produced (screenshots). */
  images?: string[];
  /** Line-by-line changes to a project file (unified diff). */
  diff?: string | null;
  /** The command ran and ended with this code. */
  exitCode?: number | null;
  /** When it started on this screen (live view only). */
  startedAt?: number;
  /** How long it took (live view only). */
  ms?: number;
}

export interface ChatEventEnvelope {
  conversationId: string;
  event: ChatEvent;
}

export type FileKind = 'text' | 'code' | 'pdf' | 'image' | 'audio' | 'other';

/** A Hugging Face repository with GGUF files (search result). */
export interface HfRepo {
  id: string;
  downloads: number;
  likes: number;
}

/** A GGUF file of a Hugging Face repository. */
export interface HfFile {
  path: string;
  size: number;
  sha256: string;
  quantization: string;
  /** Vision projector, installed together with a model file. */
  mmproj: boolean;
  fit: 'gpu' | 'ram' | 'too_big';
}

/** A model the person added to the personal catalog. */
export interface CustomModelAdded {
  modelId: string;
  installRef: string;
  name: string;
  architecture: string;
}

export interface StagedAttachment {
  id: string;
  name: string;
  kind: FileKind;
  size: number;
}

export interface SpeechStatus {
  supported: boolean;
  ready: boolean;
  installedRef: string | null;
  recommendedRef: string | null;
  recommendedName: string | null;
  recommendedSize: number | null;
}

export interface CommandError {
  code: string;
  message: string;
}

/** A fact the user asked BURO to remember across conversations. */
export interface Memory {
  id: string;
  content: string;
  sourceConversationId: string | null;
  createdAt: string;
}

export interface AuditEntry {
  id: number;
  at: string;
  actor: string;
  action: string;
  target: string | null;
  decision: string;
  details: string | null;
}

export interface PairedChat {
  chatId: number;
  name: string;
  conversationId: string;
  pairedAt: string;
}

/** Generation settings beyond the temperature (null = engine default). */
export interface Sampling {
  topP: number | null;
  topK: number | null;
  minP: number | null;
  repeatPenalty: number | null;
  maxTokens: number | null;
  seed: number | null;
}

/** How a local model is loaded (null = automatic, BURO's memory plan). */
export interface LoadSettings {
  /** Context window in tokens, clamped to the model's maximum. */
  contextLength: number | null;
  /** A number of layers or 'all'. */
  gpuLayers: number | 'all' | null;
  kvCache: 'f16' | 'q8_0' | null;
  flashAttention: boolean | null;
  /** A built-in llama-server template name; null = the GGUF's own. */
  chatTemplate: string | null;
}

/** "Ajustes" of a local model (Configurações → Modelos). */
export interface ModelPreset {
  temperature: number | null;
  sampling: Sampling;
  instructions: string | null;
  load: LoadSettings;
}

/** What the "Carregamento" form needs for a model. */
export interface ModelLoadInfo {
  maxContext: number | null;
  layers: number | null;
  templates: string[];
  /** The saved load settings likely do not fit the memory free now. */
  warning: string | null;
}

/** "Servidor local": BURO's models for other apps (OpenAI/Ollama API). */
export interface ApiServerStatus {
  enabled: boolean;
  running: boolean;
  port: number;
  /** http://127.0.0.1:<port> while running. */
  url: string | null;
  requireKey: boolean;
  /** Only when a key is required. */
  key: string | null;
  error: string | null;
  /** "Permitir acesso na rede local" (listens on 0.0.0.0; the key is then mandatory). */
  lan: boolean;
  /** http://<LAN address>:<port> while running with `lan`. */
  lanUrls: string[];
  /** "Permitir instalar e apagar modelos" (`/api/pull`, `/api/delete`). */
  manage: boolean;
  /** "Respostas ao mesmo tempo" (1 to 4). */
  parallel: number;
  /** How to run the `buro` command, ready to paste in a terminal; null when it is not installed. */
  cli: string | null;
}

/** Another program asks, through the local API, to delete a model. */
export interface ApiDeleteAsk {
  id: string;
  /** BURO id, e.g. `gemma3-12b/q4_k_m`. */
  model: string;
  /** Bytes on disk. */
  size: number;
}

export interface TelegramStatus {
  configured: boolean;
  enabled: boolean;
  running: boolean;
  botUsername: string | null;
  chats: PairedChat[];
  pairingCode: string | null;
  pairingSecondsLeft: number | null;
  lastError: string | null;
}

/** Who BURO answers on WhatsApp. */
export type WhatsAppScope = 'selfOnly' | 'allowlist' | 'allContacts';

export type WhatsAppPhase = 'off' | 'starting' | 'qr' | 'connected' | 'reconnecting';

export interface WhatsAppContact {
  /** Digits only, with country code. */
  number: string;
  name: string;
}

export interface WhatsAppChat {
  /** `self` or the contact's number. */
  key: string;
  name: string;
  jid: string;
  conversationId: string;
  /** A contact other than the owner: plain chat only. */
  guest: boolean;
}

export interface WhatsAppStatus {
  enabled: boolean;
  phase: WhatsAppPhase;
  hasSession: boolean;
  account: string | null;
  /** QR code rows of '0'/'1'; empty when there is none. */
  qr: string[];
  qrSecondsLeft: number | null;
  scope: WhatsAppScope;
  allowed: WhatsAppContact[];
  chats: WhatsAppChat[];
  lastError: string | null;
}

export type RemoteScope = 'conversations' | 'settings' | 'models' | 'tasks' | 'memory' | 'skills' | 'browser';

export interface RemoteDevice {
  deviceId: string;
  name: string;
  pairedAt: string;
  online: boolean;
  /** Groups of app functions this phone may use. */
  scopes: { scope: RemoteScope; allowed: boolean }[];
}

export interface RemoteStatus {
  enabled: boolean;
  relayUrl: string;
  connected: boolean;
  devices: RemoteDevice[];
  /** QR code shown for 5 minutes; `qr` rows are strings of 0/1 modules. */
  pairing: { link: string; qr: string[]; secondsLeft: number } | null;
  /** A phone waiting for the person to compare the 6-digit code. */
  pending: { deviceName: string; sas: string } | null;
  lastError: string | null;
}

export interface BrowserFrame {
  dataUrl: string;
  width: number;
  height: number;
  url: string;
  title: string;
  /** Shown in a window of its own too ("Abrir em janela"). */
  windowed: boolean;
}

export interface SkillView {
  id: string;
  name: string;
  description: string;
  category: string;
  builtin: 'youtubeSummary' | 'pageSummary' | 'openSite' | null;
  instructions: string;
  triggers: string[];
  needsUrl: boolean;
  needsDocument: boolean;
  requires: ('internetFull' | 'browser')[];
  examples: string[];
  official: boolean;
  enabled: boolean;
  missing: string[];
}

export interface SkillDraft {
  id: string;
  name: string;
  description: string;
  instructions: string;
  triggers: string[];
}

/** Where a SKILL.md was found. Only `imported` ones are BURO's copies. */
export type SkillOrigin = 'imported' | 'claude' | 'agents' | 'project';

/** A skill in the SKILL.md format (Claude Code, Codex): written by others. */
export interface SkillFileView {
  id: string;
  name: string;
  description: string;
  origin: SkillOrigin;
  folder: string;
  enabled: boolean;
  /** Its text changed after the person enabled it: off until seen again. */
  changed: boolean;
}

export interface SkillFilesView {
  skills: SkillFileView[];
  /** Folders with a SKILL.md BURO cannot use. */
  broken: { folder: string; reason: string }[];
}

export interface SkillFileText {
  /** Goes back when enabling: the "yes" covers this text only. */
  hash: string;
  text: string;
  files: string[];
}

export interface ImportedSkill {
  id: string;
  list: SkillFilesView;
}

export interface TaskView {
  id: string;
  title: string;
  body: string;
  kind: 'reminder' | 'prompt';
  schedule: unknown;
  nextRun: string | null;
  enabled: boolean;
  conversationId: string | null;
  createdAt: string;
  lastRun: string | null;
  lastStatus: string | null;
  runCount: number;
  /** e.g. "todo dia às 08:00", "quando chegar um PDF em C:\\Entrada" */
  when: string;
  /** It waits for a file in a folder, not for a time. */
  watching: boolean;
  /** The folder could not be read the last time BURO looked. */
  folderMissing: boolean;
}

// ---------------------------------------------------------------- code projects

/** The folder a conversation works in. */
export interface ProjectView {
  folder: string;
  name: string;
}

/** Files one answer changed, in the project or outside it, and whether they were put back. */
export interface AnswerChanges {
  messageId: string;
  files: string[];
  undone: boolean;
  /** Left as they are by "Desfazer": someone changed them after the answer. */
  kept: string[];
}

/** Output of a command typed in the project terminal. */
export type TerminalEvent =
  | { event: 'line'; data: { text: string; stderr: boolean } }
  | { event: 'exit'; data: { code: number | null; stopped: boolean } };
