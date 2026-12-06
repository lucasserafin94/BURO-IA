// App state: the one connection to the computer and what it sent.
// The phone keeps no AI and runs no actions; it shows the computer's state.

import { create } from 'zustand';
import { Platform } from 'react-native';
import * as Device from 'expo-device';
import { DeviceIdentity, RemoteClient, hostFromLink, type ClientState, type PairedHost } from '@buro/remote-client';
import {
  fromBase64,
  parsePairingLink,
  toBase64,
  type AttachmentRef,
  type ConversationSummary,
  type Envelope,
  type RemoteMethod,
} from '@buro/protocol';
import { applyEvent, emptyConversation, type ConversationState } from './chat';
import { getItem, removeItem, setItem } from './storage';

const KEY_IDENTITY = 'buro.identity';
const KEY_HOST = 'buro.host';
const APP_VERSION = '0.1.0';
const ASSET_CHUNK = 256 * 1024;
/** At most ~12 redraws a second while text streams in. */
const FLUSH_MS = 80;

export interface AssetData {
  status: 'loading' | 'ready' | 'error';
  received: number;
  total: number;
  /** data: URI (images) or file URI (videos). */
  uri?: string;
  error?: string;
}

interface Store {
  ready: boolean;
  host: PairedHost | null;
  connection: ClientState;
  conversations: ConversationSummary[];
  chats: Record<string, ConversationState>;
  /** Conversation created by the computer for a turn sent from "new chat". */
  lastAccepted: { clientTurnId: string; conversationId: string } | null;
  assets: Record<string, AssetData>;
  notice: string | null;
  /** Model picked on this phone (null = automatic), sent with each request. */
  modelChoice: string | null;
  setModelChoice: (m: string | null) => void;
  /** Hides a conversation's error banner. */
  clearError: (conversationId: string) => void;

  init: () => Promise<void>;
  pair: (link: string) => Promise<string | null>;
  wake: () => void;
  unpair: () => Promise<void>;
  refreshConversations: () => void;
  /** Searches all conversations on the computer (titles and text). */
  searchConversations: (query: string) => Promise<ConversationSummary[]>;
  openConversation: (id: string) => void;
  sendText: (conversationId: string | null, text: string, attachments?: AttachmentRef[]) => string | null;
  /** Calls one app function on the computer (see `RemoteMethod`). */
  call: <T = unknown>(method: RemoteMethod, args?: Record<string, unknown>, userVerified?: boolean) => Promise<T>;
  /** Sends a file to the computer; resolves when the last chunk is out. */
  upload: (bytes: Uint8Array, name: string, kind: AttachmentRef['kind']) => Promise<AttachmentRef>;
  cancel: (turnId: string) => void;
  answerApproval: (
    conversationId: string,
    approvalId: string,
    answer: 'allow' | 'conversation' | 'deny',
    userVerified: boolean,
  ) => boolean;
  loadAsset: (assetId: string, kind: string, name: string) => void;
}

let client: RemoteClient | null = null;
let identity: DeviceIdentity | null = null;
const assetParts = new Map<string, Uint8Array[]>();
const CALL_TIMEOUT = 60_000;
const pendingCalls = new Map<
  string,
  { resolve: (v: unknown) => void; reject: (e: CallError) => void; timer: ReturnType<typeof setTimeout> }
>();

/** An app function the computer refused or that failed there. */
export class CallError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** Answers to ListConversations arrive in order: plain lists or searches. */
const listWaiters: (((items: ConversationSummary[]) => void) | null)[] = [];

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function deviceName(): string {
  const n = Device.deviceName ?? Device.modelName;
  return n ? String(n) : Platform.OS === 'web' ? 'Navegador' : 'Celular';
}

async function loadIdentity(): Promise<DeviceIdentity> {
  const saved = await getItem(KEY_IDENTITY);
  if (saved) return DeviceIdentity.fromBase64(saved);
  const id = DeviceIdentity.generate();
  await setItem(KEY_IDENTITY, id.toBase64());
  return id;
}

/** One load at a time: start-up and a pairing link opening the app both ask
 * for it, and two new identities would leave the computer knowing the wrong one. */
let identityLoad: Promise<DeviceIdentity> | null = null;
function ensureIdentity(): Promise<DeviceIdentity> {
  identityLoad ??= loadIdentity().catch((e: unknown) => {
    identityLoad = null;
    throw e;
  });
  return identityLoad;
}

/** A pairing link was opened: start-up must not reconnect to the computer
 * saved before (that closed the pairing connection mid-handshake). */
let pairingStarted = false;

function newId(): string {
  const b = new Uint8Array(12);
  globalThis.crypto.getRandomValues(b);
  return toBase64(b).replace(/[+/=]/g, 'x');
}

export const useRemote = create<Store>((set, get) => {
  const chat = (id: string): ConversationState => get().chats[id] ?? emptyConversation();

  /** Stops waiting for a file, so its "Tentar de novo" shows up. */
  const failAsset = (assetId: string, error: string) => {
    assetParts.delete(assetId);
    set((s) => {
      const cur = s.assets[assetId];
      if (!cur || cur.status !== 'loading') return {};
      return { assets: { ...s.assets, [assetId]: { ...cur, status: 'error', error } } };
    });
  };

  const onEnvelope = (env: Envelope) => {
    switch (env.type) {
      case 'Welcome':
        // A new session: answers to the old one's lists will never come.
        listWaiters.length = 0;
        // Nor the rest of a file that was coming when the connection dropped.
        for (const [id, a] of Object.entries(get().assets)) {
          if (a.status === 'loading') failAsset(id, 'A conexão caiu. Tente de novo.');
        }
        get().refreshConversations();
        // Catch up on the conversations already open on this phone.
        for (const [id, c] of Object.entries(get().chats)) {
          client?.send({ type: 'Resume', payload: { conversationId: id, afterSeq: c.lastSeq } });
        }
        return;
      case 'ConversationList': {
        const waiter = listWaiters.shift();
        if (waiter) waiter(env.payload.items);
        else set({ conversations: env.payload.items });
        return;
      }
      case 'TurnAccepted': {
        const cid = env.payload.conversationId;
        if (!get().chats[cid]) get().openConversation(cid);
        set((s) => ({
          lastAccepted: { clientTurnId: env.payload.clientTurnId, conversationId: cid },
          chats: {
            ...s.chats,
            [cid]: { ...(s.chats[cid] ?? emptyConversation()), busy: true, turnId: env.payload.turnId },
          },
        }));
        return;
      }
      case 'AssetChunk': {
        const p = env.payload;
        const parts = assetParts.get(p.assetId) ?? [];
        parts.push(fromBase64(p.data));
        assetParts.set(p.assetId, parts);
        const received = p.offset + (parts[parts.length - 1]?.length ?? 0);
        set((s) => ({
          assets: { ...s.assets, [p.assetId]: { ...s.assets[p.assetId]!, received, total: p.totalSize } },
        }));
        if (!p.last) {
          client?.send({ type: 'GetAsset', payload: { assetId: p.assetId, offset: received, length: ASSET_CHUNK } });
        } else {
          void finishAsset(p.assetId);
        }
        return;
      }
      case 'Error':
        if (env.payload.assetId) failAsset(env.payload.assetId, env.payload.message);
        set({ notice: env.payload.message });
        return;
      case 'CallResult': {
        const p = pendingCalls.get(env.payload.callId);
        if (!p) return;
        pendingCalls.delete(env.payload.callId);
        clearTimeout(p.timer);
        if (env.payload.ok) p.resolve(env.payload.result);
        else p.reject(new CallError(env.payload.code ?? 'error', env.payload.error ?? 'Não deu certo.'));
        return;
      }
      default:
        break;
    }
    const cid = env.conversationId;
    if (!cid) return;
    // A conversation started on the computer: show it in the list.
    if (env.type === 'TurnStarted' && !get().conversations.some((c) => c.id === cid)) {
      get().refreshConversations();
    }
    if (env.type === 'Messages' || env.seq !== undefined) {
      // Batched: a computer streaming token by token would otherwise make
      // the phone redraw for every word and fall far behind.
      queued.push(env);
      const urgent =
        env.type === 'TurnCompleted' ||
        env.type === 'TurnFailed' ||
        env.type === 'ApprovalRequired' ||
        env.type === 'Messages';
      if (urgent) flushQueued();
      else if (!flushTimer) flushTimer = setTimeout(flushQueued, FLUSH_MS);
    }
  };

  const queued: Envelope[] = [];
  let flushTimer: ReturnType<typeof setTimeout> | null = null;
  /** Applies every queued event in order, then redraws once. */
  const flushQueued = () => {
    if (flushTimer) clearTimeout(flushTimer);
    flushTimer = null;
    if (!queued.length) return;
    const batch = queued.splice(0);
    const chats = { ...get().chats };
    const gaps = new Set<string>();
    let finished = false;
    for (const env of batch) {
      const cid = env.conversationId;
      if (!cid) continue;
      const { state, gap } = applyEvent(chats[cid] ?? emptyConversation(), env);
      chats[cid] = state;
      if (gap) gaps.add(cid);
      if (env.type === 'TurnCompleted' || env.type === 'TurnFailed') finished = true;
    }
    set({ chats });
    for (const cid of gaps) {
      client?.send({ type: 'Resume', payload: { conversationId: cid, afterSeq: chats[cid]?.lastSeq ?? 0 } });
    }
    if (finished) get().refreshConversations();
  };

  const assetMeta = new Map<string, { kind: string; name: string }>();

  const finishAsset = async (assetId: string) => {
    const parts = assetParts.get(assetId) ?? [];
    assetParts.delete(assetId);
    const total = parts.reduce((n, p) => n + p.length, 0);
    const bytes = new Uint8Array(total);
    let o = 0;
    for (const p of parts) {
      bytes.set(p, o);
      o += p.length;
    }
    const meta = assetMeta.get(assetId);
    try {
      let uri: string;
      if (meta && meta.kind !== 'image') {
        // Videos play from a file; other files (texts, transcripts) are shared from one.
        const mime =
          meta.kind === 'video'
            ? meta.name.toLowerCase().endsWith('.webm')
              ? 'video/webm'
              : 'video/mp4'
            : meta.kind === 'audio'
              ? 'audio/wav'
              : 'application/octet-stream';
        uri = await saveFile(bytes, meta.name, mime);
      } else {
        const ext = (meta?.name.split('.').pop() ?? 'png').toLowerCase();
        const mime = ext === 'jpg' || ext === 'jpeg' ? 'image/jpeg' : ext === 'webp' ? 'image/webp' : 'image/png';
        uri = `data:${mime};base64,${toBase64(bytes)}`;
      }
      set((s) => ({ assets: { ...s.assets, [assetId]: { status: 'ready', received: total, total, uri } } }));
    } catch (e) {
      set((s) => ({
        assets: { ...s.assets, [assetId]: { status: 'error', received: total, total, error: String(e) } },
      }));
    }
  };

  const connect = (host: PairedHost, pairingToken?: string) => {
    client?.close();
    if (!identity) return;
    client = new RemoteClient({
      identity,
      host,
      deviceName: deviceName(),
      appVersion: APP_VERSION,
      ...(pairingToken ? { pairingToken } : {}),
      onState: (connection) => {
        set({ connection });
        // A new pairing replaces the computer saved before, if any.
        if (connection.kind === 'connected' && pairingToken && get().host !== host) {
          void setItem(KEY_HOST, JSON.stringify(host));
          // Another computer's conversations don't belong to this one.
          if (get().host?.hostId !== host.hostId) set({ conversations: [], chats: {}, assets: {} });
          set({ host });
        }
      },
      onEnvelope,
    });
    client.start();
  };

  return {
    ready: false,
    host: null,
    connection: { kind: 'idle' },
    conversations: [],
    chats: {},
    lastAccepted: null,
    assets: {},
    notice: null,
    modelChoice: null,
    setModelChoice: (modelChoice) => set({ modelChoice }),
    clearError: (cid) =>
      set((s) => (s.chats[cid] ? { chats: { ...s.chats, [cid]: { ...s.chats[cid]!, error: undefined } } } : {})),

    init: async () => {
      identity = await ensureIdentity();
      const saved = await getItem(KEY_HOST);
      const host = saved ? (JSON.parse(saved) as PairedHost) : null;
      if (pairingStarted) {
        set({ ready: true });
        return;
      }
      set({ ready: true, host });
      if (host) connect(host);
    },

    wake: () => client?.wake(),

    pair: async (link) => {
      const parsed = parsePairingLink(link);
      if (!parsed) return 'Este não é um código de pareamento do BURO.';
      pairingStarted = true;
      identity = await ensureIdentity();
      connect(hostFromLink(parsed), parsed.token);
      return null;
    },

    unpair: async () => {
      client?.close();
      client = null;
      await removeItem(KEY_HOST);
      // A new identity: the computer no longer knows this phone.
      await removeItem(KEY_IDENTITY);
      identityLoad = null;
      identity = await ensureIdentity();
      set({ host: null, connection: { kind: 'idle' }, conversations: [], chats: {}, assets: {} });
    },

    refreshConversations: () => {
      if (client?.send({ type: 'ListConversations', payload: {} })) listWaiters.push(null);
    },

    searchConversations: (query) =>
      new Promise((resolve, reject) => {
        if (!client?.send({ type: 'ListConversations', payload: { query } })) {
          reject(new CallError('offline', 'Sem conexão com o computador.'));
          return;
        }
        listWaiters.push(resolve);
      }),

    openConversation: (id) => {
      if (!get().chats[id]) set((s) => ({ chats: { ...s.chats, [id]: emptyConversation() } }));
      client?.send({ type: 'GetMessages', payload: { conversationId: id } });
    },

    call: <T>(method: RemoteMethod, args: Record<string, unknown> = {}, userVerified = false) =>
      new Promise<T>((resolve, reject) => {
        const callId = newId();
        const sent = client?.send({ type: 'Call', payload: { callId, method, args, userVerified } });
        if (!sent) {
          reject(new CallError('offline', 'Sem conexão com o computador.'));
          return;
        }
        const timer = setTimeout(() => {
          pendingCalls.delete(callId);
          reject(new CallError('timeout', 'O computador não respondeu.'));
        }, CALL_TIMEOUT);
        pendingCalls.set(callId, { resolve: (v) => resolve(v as T), reject, timer });
      }),

    upload: async (bytes, name, kind) => {
      const uploadId = newId();
      for (let offset = 0; offset < bytes.length || offset === 0; offset += ASSET_CHUNK) {
        const chunk = bytes.subarray(offset, offset + ASSET_CHUNK);
        const last = offset + ASSET_CHUNK >= bytes.length;
        const sent = client?.send({
          type: 'UploadChunk',
          payload: { uploadId, name, kind, totalSize: bytes.length, offset, data: toBase64(chunk), last },
        });
        if (!sent) throw new CallError('offline', 'Sem conexão com o computador.');
        // Stays under the relay's rate limit for big files.
        if (!last) await sleep(120);
        if (last) break;
      }
      return { uploadId, name, kind, size: bytes.length };
    },

    sendText: (conversationId, text, attachments = []) => {
      const clientTurnId = newId();
      const sent = client?.send({
        type: 'TurnRequest',
        payload: {
          clientTurnId,
          text,
          attachments,
          ...(conversationId ? { conversationId } : {}),
          ...(get().modelChoice ? { model: get().modelChoice! } : {}),
        },
      });
      if (!sent) return null;
      if (conversationId) {
        set((s) => {
          const c = s.chats[conversationId] ?? emptyConversation();
          return {
            chats: {
              ...s.chats,
              [conversationId]: {
                ...c,
                busy: true,
                error: undefined,
                outgoing: [...c.outgoing, { clientTurnId, text, at: new Date().toISOString() }],
              },
            },
          };
        });
      }
      return clientTurnId;
    },

    cancel: (turnId) => {
      client?.send({ type: 'CancelTurn', payload: { turnId } });
    },

    answerApproval: (conversationId, approvalId, answer, userVerified) => {
      const c = get().chats[conversationId];
      const a = c?.approvals.find((x) => x.approvalId === approvalId);
      if (!c || !a || !client) return false;
      const sent = client.answerApproval(approvalId, a.nonce, answer, userVerified);
      if (!sent) return false;
      set((s) => ({
        chats: {
          ...s.chats,
          [conversationId]: {
            ...c,
            approvals: c.approvals.map((x) => (x.approvalId === approvalId ? { ...x, status: 'sending' } : x)),
          },
        },
      }));
      return true;
    },

    loadAsset: (assetId, kind, name) => {
      const cur = get().assets[assetId];
      if (cur && cur.status !== 'error') return;
      assetMeta.set(assetId, { kind, name });
      assetParts.set(assetId, []);
      set((s) => ({ assets: { ...s.assets, [assetId]: { status: 'loading', received: 0, total: 0 } } }));
      if (!client?.send({ type: 'GetAsset', payload: { assetId, offset: 0, length: ASSET_CHUNK } })) {
        failAsset(assetId, 'Sem conexão com o computador.');
      }
    },
  };
});

async function saveFile(bytes: Uint8Array, name: string, mime: string): Promise<string> {
  if (Platform.OS === 'web') {
    const blob = new Blob([bytes as BlobPart], { type: mime });
    return URL.createObjectURL(blob);
  }
  const { File, Paths } = await import('expo-file-system');
  const safe = name.replace(/[^\w.-]/g, '_') || 'video.mp4';
  const file = new File(Paths.cache, `${Date.now()}-${safe}`);
  file.create();
  file.write(bytes);
  return file.uri;
}

export function isPairingLink(text: string): boolean {
  return parsePairingLink(text) !== null;
}
