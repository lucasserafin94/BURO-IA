// BURO Remote Protocol v1 — TypeScript side.
// Mirrors `crates/remote-protocol` (Rust is the reference). Every message is
// validated at runtime with zod before use: the mobile app never trusts a
// frame just because it decrypted correctly.

import { z } from 'zod';

export const PROTOCOL_VERSION = 1;
export const SUPPORTED_VERSIONS: readonly number[] = [1];
export const MAX_ENVELOPE_BYTES = 512 * 1024;

const ts = z.string().min(1);
const id = z.string().min(1).max(200);

export const Role = z.enum(['user', 'assistant', 'notice']);
export const MessageStatus = z.enum(['complete', 'streaming', 'error', 'cancelled']);
export const AttachmentKind = z.enum(['text', 'code', 'pdf', 'image', 'audio', 'video', 'other']);
export const RiskLevel = z.enum(['READ_ONLY', 'SAFE_ACTION', 'WRITE', 'DESTRUCTIVE', 'PRIVILEGED']);
export const ApprovalDecision = z.enum(['allow', 'conversation', 'deny']);
export const PairingState = z.enum(['waiting', 'accepted', 'rejected', 'unauthorized']);
export const RemoteScope = z.enum(['conversations', 'settings', 'models', 'tasks', 'memory', 'skills', 'browser']);
/** Mirrors Rust `RemoteMethod`: the closed list of app functions a phone may call. */
export const RemoteMethod = z.enum([
  'getPermissions',
  'setPushToken',
  'getAppInfo',
  'getHardwareProfile',
  'getRuntimeStatus',
  'transcribeUpload',
  'getSpeechStatus',
  'getTtsStatus',
  'speakMessage',
  'getContextUsage',
  'listOutputs',
  'prepareSpeech',
  'listMcpServers',
  'listCloudModels',
  'getCloudUsage',
  'getModelControls',
  'setModelControls',
  'getSettings',
  'updateSettings',
  'listAuditLog',
  'updateRegistry',
  'searchKeyStatus',
  'setSearchKey',
  'listInstalledModels',
  'getRecommendations',
  'startModelDownload',
  'cancelDownload',
  'listDownloads',
  'deleteModel',
  'getLoadedModels',
  'unloadModel',
  'getMemoryStatus',
  'setModelGpuSplit',
  'resolveMemorySplit',
  'declineMemorySplit',
  'hfSearch',
  'hfRepoFiles',
  'addHfModel',
  'removeCustomModel',
  'renameConversation',
  'deleteConversation',
  'exportConversation',
  'compactContext',
  'undoCompaction',
  'openOutput',
  'revealOutput',
  'listTasks',
  'createTask',
  'setTaskEnabled',
  'deleteTask',
  'runTaskNow',
  'listSkills',
  'setSkillEnabled',
  'saveCustomSkill',
  'deleteCustomSkill',
  'browserFrame',
  'browserGo',
  'browserClick',
  'browserInput',
  'browserNav',
  'browserClose',
  'listMemories',
  'addMemory',
  'deleteMemory',
]);
export const ToolKind = z.enum(['browser', 'computer', 'terminal', 'filesystem', 'http', 'search', 'mcp', 'other']);

export const ChatMessage = z.object({
  id,
  role: Role,
  content: z.string(),
  status: MessageStatus,
  createdAt: ts,
  meta: z.unknown().optional(),
  details: z.unknown().optional(),
});

export const ConversationSummary = z.object({
  id,
  title: z.string(),
  updatedAt: ts,
  lastSeq: z.number().int().nonnegative(),
});

export const AttachmentRef = z.object({
  uploadId: id,
  name: z.string(),
  kind: AttachmentKind,
  size: z.number().int().nonnegative(),
});

export const HostInfo = z.object({
  hostName: z.string(),
  appVersion: z.string(),
  capabilities: z.array(z.string()),
  activeTurns: z.number().int().nonnegative(),
});

export const InstallOption = z.object({
  installRef: z.string(),
  modelName: z.string(),
  rating: z.string(),
  downloadSize: z.number().int().nonnegative(),
  recommended: z.boolean(),
});

const opt = <T extends z.ZodTypeAny>(t: T) => t.optional();

/** Message bodies keyed by `type`. */
const bodies = {
  // device → host
  Hello: z.object({ versions: z.array(z.number().int()), deviceName: z.string(), appVersion: z.string() }),
  Resume: z.object({ conversationId: id, afterSeq: z.number().int().nonnegative() }),
  ListConversations: z.object({ query: opt(z.string()) }),
  GetMessages: z.object({ conversationId: id }),
  TurnRequest: z.object({
    clientTurnId: id,
    conversationId: opt(id),
    text: z.string(),
    attachments: z.array(AttachmentRef).default([]),
    model: opt(z.string()),
  }),
  CancelTurn: z.object({ turnId: id }),
  ApprovalResponse: z.object({
    approvalId: id,
    nonce: z.string(),
    decision: ApprovalDecision,
    signature: z.string(),
    userVerified: z.boolean(),
  }),
  InstallAndContinue: z.object({ pendingId: id, installRef: z.string(), alwaysAuto: z.boolean().default(false) }),
  UploadChunk: z.object({
    uploadId: id,
    name: z.string(),
    kind: AttachmentKind,
    totalSize: z.number().int().nonnegative(),
    offset: z.number().int().nonnegative(),
    data: z.string(),
    last: z.boolean(),
  }),
  GetAsset: z.object({ assetId: id, offset: z.number().int().nonnegative(), length: z.number().int().positive() }),
  Ack: z.object({ conversationId: id, seq: z.number().int().nonnegative() }),
  Call: z.object({
    callId: id,
    method: RemoteMethod,
    args: z.unknown().default(null),
    userVerified: z.boolean().default(false),
  }),
  // host → device
  Welcome: z.object({ version: z.number().int(), host: HostInfo }),
  VersionMismatch: z.object({ supported: z.array(z.number().int()) }),
  HostPresence: z.object({ online: z.boolean(), host: HostInfo }),
  ConversationList: z.object({ items: z.array(ConversationSummary) }),
  Messages: z.object({ conversationId: id, items: z.array(ChatMessage), lastSeq: z.number().int().nonnegative() }),
  ConversationUpdated: z.object({ conversation: ConversationSummary }),
  TurnAccepted: z.object({ clientTurnId: id, turnId: id, conversationId: id, duplicate: z.boolean() }),
  TurnStarted: z.object({ userMessage: ChatMessage, assistantMessageId: id, worker: z.string() }),
  MessageDelta: z.object({ messageId: id, text: z.string() }),
  ProgressUpdated: z.object({
    messageId: id,
    label: z.string(),
    current: opt(z.number().int()),
    total: opt(z.number().int()),
  }),
  ToolStarted: z.object({ stepId: id, tool: ToolKind, summary: z.string() }),
  ToolProgress: z.object({ stepId: id, summary: z.string() }),
  ToolCompleted: z.object({ stepId: id, ok: z.boolean(), summary: z.string() }),
  BrowserScreenshot: z.object({ stepId: id, assetId: id, thumbnail: z.string(), url: opt(z.string()) }),
  ComputerScreenshot: z.object({ stepId: id, assetId: id, thumbnail: z.string() }),
  TerminalOutput: z.object({ stepId: id, text: z.string() }),
  FileChanged: z.object({ stepId: id, path: z.string(), diff: opt(z.string()) }),
  DownloadStarted: z.object({ downloadId: id, name: z.string(), totalBytes: z.number().int().nonnegative() }),
  DownloadProgress: z.object({
    downloadId: id,
    completedBytes: z.number().int().nonnegative(),
    totalBytes: z.number().int().nonnegative(),
  }),
  DownloadCompleted: z.object({ downloadId: id, ok: z.boolean() }),
  InstallRequired: z.object({
    pendingId: id,
    capability: z.string(),
    message: ChatMessage,
    options: z.array(InstallOption),
  }),
  ApprovalRequired: z.object({
    approvalId: id,
    nonce: z.string(),
    action: z.string(),
    target: z.string(),
    risk: RiskLevel,
    summary: z.string().default(''),
    canAllowConversation: z.boolean().default(false),
    /** Who provides the tool: "BURO" or e.g. "servidor MCP SQLite". */
    origin: z.string().default(''),
    /** A tool result earlier in this request tried to give the assistant orders. */
    afterInjection: z.boolean().default(false),
    expiresAt: ts,
  }),
  AssetCreated: z.object({
    assetId: id,
    messageId: id,
    kind: AttachmentKind,
    name: z.string(),
    size: z.number().int().nonnegative(),
    thumbnail: opt(z.string()),
  }),
  AssetChunk: z.object({
    assetId: id,
    offset: z.number().int().nonnegative(),
    totalSize: z.number().int().nonnegative(),
    data: z.string(),
    last: z.boolean(),
  }),
  TurnCompleted: z.object({ message: ChatMessage }),
  TurnFailed: z.object({ code: z.string(), error: z.string(), message: opt(ChatMessage) }),
  Error: z.object({ code: z.string(), message: z.string(), assetId: opt(id) }),
  PairingStatus: z.object({ state: PairingState, detail: opt(z.string()) }),
  ApprovalResolved: z.object({ approvalId: id, allowed: z.boolean() }),
  MessageReset: z.object({ messageId: id }),
  CallResult: z.object({
    callId: id,
    ok: z.boolean(),
    result: z.unknown().optional(),
    code: opt(z.string()),
    error: opt(z.string()),
  }),
} as const;

/** Types without a payload (`{"type":"Ping"}`). */
const unit = ['Ping', 'Pong'] as const;

const head = {
  v: z.number().int(),
  messageId: id,
  deviceId: id,
  hostId: id,
  conversationId: opt(id),
  turnId: opt(id),
  seq: opt(z.number().int().nonnegative()),
  ts,
};

type Bodies = typeof bodies;
export type MessageType = keyof Bodies | (typeof unit)[number];

const variants = [
  ...Object.entries(bodies).map(([type, payload]) => z.object({ ...head, type: z.literal(type), payload })),
  ...unit.map((type) => z.object({ ...head, type: z.literal(type) })),
] as unknown as [z.ZodObject<{ type: z.ZodLiteral<string> }>, ...z.ZodObject<{ type: z.ZodLiteral<string> }>[]];

export const Envelope = z.discriminatedUnion('type', variants);

type Head = {
  v: number;
  messageId: string;
  deviceId: string;
  hostId: string;
  conversationId?: string;
  turnId?: string;
  seq?: number;
  ts: string;
};

export type Envelope =
  | { [K in keyof Bodies]: Head & { type: K; payload: z.infer<Bodies[K]> } }[keyof Bodies]
  | (Head & { type: (typeof unit)[number] });

export type EnvelopeOf<K extends MessageType> = Extract<Envelope, { type: K }>;
export type PayloadOf<K extends keyof Bodies> = z.infer<Bodies[K]>;
export type ChatMessage = z.infer<typeof ChatMessage>;
export type AttachmentRef = z.infer<typeof AttachmentRef>;
export type AttachmentKind = z.infer<typeof AttachmentKind>;
export type ConversationSummary = z.infer<typeof ConversationSummary>;
export type HostInfo = z.infer<typeof HostInfo>;
export type InstallOption = z.infer<typeof InstallOption>;
export type RiskLevel = z.infer<typeof RiskLevel>;
export type PairingState = z.infer<typeof PairingState>;
export type RemoteScope = z.infer<typeof RemoteScope>;
export type RemoteMethod = z.infer<typeof RemoteMethod>;

export * from './relay';
export * from './pairing';
export * from './base64';

export class ProtocolError extends Error {
  constructor(
    readonly code: 'malformed' | 'too_large' | 'unsupported_version',
    message: string,
  ) {
    super(message);
  }
}

/** Parses and validates one decrypted frame. */
export function decode(text: string): Envelope {
  if (text.length > MAX_ENVELOPE_BYTES) throw new ProtocolError('too_large', `frame of ${text.length} bytes`);
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new ProtocolError('malformed', 'invalid JSON');
  }
  if (typeof raw === 'object' && raw !== null && 'v' in raw) {
    const v = (raw as { v: unknown }).v;
    if (typeof v === 'number' && !SUPPORTED_VERSIONS.includes(v)) {
      throw new ProtocolError('unsupported_version', `protocol version ${v}`);
    }
  }
  const parsed = Envelope.safeParse(raw);
  if (!parsed.success) throw new ProtocolError('malformed', parsed.error.issues[0]?.message ?? 'invalid message');
  return parsed.data as Envelope;
}

export function encode(env: Envelope): string {
  const s = JSON.stringify(env);
  if (s.length > MAX_ENVELOPE_BYTES) throw new ProtocolError('too_large', `frame of ${s.length} bytes`);
  return s;
}

export function negotiate(clientVersions: readonly number[]): number | null {
  return SUPPORTED_VERSIONS.find((v) => clientVersions.includes(v)) ?? null;
}

/** Same canonical bytes the host verifies (see Rust `approval_signing_payload`). */
export function approvalSigningPayload(
  approvalId: string,
  nonce: string,
  decision: 'allow' | 'conversation' | 'deny',
): Uint8Array {
  return new TextEncoder().encode(`buro-approval-v1\n${approvalId}\n${nonce}\n${decision}`);
}

export function requiresBiometrics(risk: RiskLevel): boolean {
  return risk === 'DESTRUCTIVE' || risk === 'PRIVILEGED';
}

/**
 * Delivers sequenced events in order, exactly once. Mirrors the Rust
 * `ReorderBuffer`; a persisting gap means the client should `Resume`.
 */
export class ReorderBuffer<T> {
  private pending = new Map<number, T>();
  constructor(
    private last = 0,
    private readonly maxPending = 256,
  ) {}

  get lastDelivered(): number {
    return this.last;
  }

  get hasGap(): boolean {
    return this.pending.size > 0;
  }

  push(seq: number, item: T): [number, T][] {
    if (seq <= this.last || this.pending.has(seq)) return [];
    if (this.pending.size >= this.maxPending) {
      const far = Math.max(...this.pending.keys());
      if (seq > far) return [];
      this.pending.delete(far);
    }
    this.pending.set(seq, item);
    const out: [number, T][] = [];
    for (;;) {
      const next = this.last + 1;
      if (!this.pending.has(next)) break;
      out.push([next, this.pending.get(next) as T]);
      this.pending.delete(next);
      this.last = next;
    }
    return out;
  }
}
