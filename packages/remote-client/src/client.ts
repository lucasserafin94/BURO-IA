// Phone side of BURO Remote: relay connection, Noise XX handshake with the
// computer, encrypted envelopes. No AI and no actions happen here: the
// client only sends requests and shows what the computer answers.

import { randomBytes } from '@noble/hashes/utils.js';
import {
  PROTOCOL_VERSION,
  SUPPORTED_VERSIONS,
  HostHandshake,
  approvalSigningPayload,
  decode,
  encode,
  fromBase64,
  parseRelayFrame,
  relayAuthPayload,
  toBase64,
  utf8,
  type DeviceHandshake,
  type Envelope,
  type HostInfo,
  type MessageType,
  type PairingLink,
  type RelayFrame,
} from '@buro/protocol';
import type { DeviceIdentity } from './identity';
import { XXInitiator, sasCode, type NoiseSession } from './noise';

/** What the phone stores about its computer after pairing. */
export interface PairedHost {
  relayUrl: string;
  hostId: string;
  hostKey: string;
  hostName: string;
}

export type ClientState =
  | { kind: 'idle' }
  | { kind: 'connecting' }
  | { kind: 'host_offline' }
  | { kind: 'handshake' }
  /** Pairing: the person confirms this code on the computer. */
  | { kind: 'waiting_confirmation'; sas: string }
  | { kind: 'connected'; host: HostInfo }
  | { kind: 'failed'; code: string; message: string };

type HeadKeys = 'v' | 'messageId' | 'deviceId' | 'hostId' | 'conversationId' | 'turnId' | 'seq' | 'ts';
type Body<E> = E extends unknown ? Omit<E, HeadKeys> : never;
/** A message without the envelope header. */
export type Command = Body<Envelope>;

export interface ClientOptions {
  identity: DeviceIdentity;
  host: PairedHost;
  deviceName: string;
  appVersion: string;
  /** Pairing token from the QR code; omitted for a paired device. */
  pairingToken?: string;
  onState?: (s: ClientState) => void;
  onEnvelope?: (e: Envelope) => void;
  /** Defaults to the global `WebSocket`. */
  WebSocketImpl?: typeof WebSocket;
}

const FATAL = new Set(['host_key_mismatch', 'rejected', 'unauthorized', 'version']);

export function hostFromLink(link: PairingLink): PairedHost {
  return { relayUrl: link.relayUrl, hostId: link.hostId, hostKey: link.hostKey, hostName: link.hostName };
}

export class RemoteClient {
  private ws: WebSocket | null = null;
  private noise: XXInitiator | null = null;
  private session: NoiseSession | null = null;
  private state: ClientState = { kind: 'idle' };
  private closed = false;
  private retry = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private pairingToken: string | undefined;

  constructor(private readonly opts: ClientOptions) {
    this.pairingToken = opts.pairingToken;
  }

  get current(): ClientState {
    return this.state;
  }

  get deviceId(): string {
    return this.opts.identity.id;
  }

  start(): void {
    this.closed = false;
    this.open();
  }

  /** The app came back to the foreground: reconnect now instead of
   * waiting for the backoff (phones drop sockets in the background). */
  wake(): void {
    if (this.closed || this.state.kind === 'failed') return;
    if (this.ws && this.ws.readyState <= 1 && this.state.kind !== 'connecting') return;
    if (this.timer) clearTimeout(this.timer);
    this.retry = 0;
    const old = this.ws;
    this.ws = null;
    old?.close();
    this.open();
  }

  close(): void {
    this.closed = true;
    if (this.timer) clearTimeout(this.timer);
    this.ws?.close();
    this.ws = null;
    this.session = null;
    this.setState({ kind: 'idle' });
  }

  /** Sends a command; returns its message id, or null when not connected. */
  send(command: Command, conversationId?: string): string | null {
    if (!this.session || this.state.kind !== 'connected') return null;
    return this.sendEnvelope(command, conversationId);
  }

  /** Signs and sends the answer to an approval card (true = allow once). */
  answerApproval(
    approvalId: string,
    nonce: string,
    answer: boolean | 'allow' | 'conversation' | 'deny',
    userVerified: boolean,
  ): string | null {
    const decision = answer === true ? 'allow' : answer === false ? 'deny' : answer;
    const signature = this.opts.identity.sign(approvalSigningPayload(approvalId, nonce, decision));
    return this.send({
      type: 'ApprovalResponse',
      payload: { approvalId, nonce, decision, signature, userVerified },
    });
  }

  private setState(s: ClientState): void {
    this.state = s;
    this.opts.onState?.(s);
  }

  private fail(code: string, message: string): void {
    // The first fatal reason wins (e.g. "unauthorized" before the relay's "revoked").
    if (this.closed && this.state.kind === 'failed') return;
    this.setState({ kind: 'failed', code, message });
    if (FATAL.has(code)) {
      this.closed = true;
      this.ws?.close();
    }
  }

  private open(): void {
    if (this.closed) return;
    this.setState({ kind: 'connecting' });
    this.session = null;
    this.noise = null;
    const WS = this.opts.WebSocketImpl ?? WebSocket;
    const url = this.opts.host.relayUrl.replace(/\/+$/, '') + '/v1/ws';
    let ws: WebSocket;
    try {
      ws = new WS(url);
    } catch {
      this.scheduleReconnect();
      return;
    }
    this.ws = ws;
    ws.onmessage = (ev: MessageEvent) => {
      // A closed client's socket may still deliver a frame; answering it
      // would go nowhere (this.ws is gone).
      if (this.ws !== ws || typeof ev.data !== 'string') return;
      try {
        this.onRelayText(ev.data);
      } catch (e) {
        // Shown on the pairing screen instead of "Conectando…" forever.
        const reason = e instanceof Error ? e.message : String(e);
        this.fail('client_error', `Erro no app ao conectar: ${reason}`);
      }
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.session = null;
      if (!this.closed) {
        if (this.state.kind !== 'failed') this.setState({ kind: 'connecting' });
        this.scheduleReconnect();
      }
    };
    ws.onerror = () => {
      /* onclose follows */
    };
  }

  private scheduleReconnect(): void {
    if (this.closed) return;
    const delay = Math.min(30_000, 1000 * 2 ** Math.min(this.retry, 5));
    this.retry += 1;
    this.timer = setTimeout(() => this.open(), delay);
  }

  private relaySend(frame: RelayFrame): void {
    this.ws?.send(JSON.stringify(frame));
  }

  private onRelayText(text: string): void {
    const f = parseRelayFrame(text);
    if (!f) return;
    switch (f.t) {
      case 'challenge':
        this.relaySend({
          t: 'auth',
          role: 'device',
          publicKey: this.opts.identity.signPublicB64,
          signature: this.opts.identity.sign(relayAuthPayload('device', f.nonce)),
          hostId: this.opts.host.hostId,
        });
        break;
      case 'host_status':
        if (f.online) {
          this.beginHandshake();
        } else {
          this.session = null;
          this.noise = null;
          if (this.state.kind !== 'failed') this.setState({ kind: 'host_offline' });
        }
        break;
      case 'data':
        this.onData(fromBase64(f.data));
        break;
      case 'error':
        this.fail(f.code, f.message);
        break;
      default:
        break;
    }
  }

  private beginHandshake(): void {
    this.retry = 0;
    this.setState({ kind: 'handshake' });
    this.session = null;
    this.noise = new XXInitiator(this.opts.identity.noise, randomBytes(32));
    this.relaySend({ t: 'send', data: toBase64(this.noise.writeMessage1()) });
  }

  private onData(bytes: Uint8Array): void {
    try {
      if (this.session) {
        const whole = this.session.decrypt(bytes);
        if (whole) this.onEnvelopeText(utf8.decode(whole));
        return;
      }
      if (!this.noise) return;
      const payload = this.noise.readMessage2(bytes);
      const rs = this.noise.remoteStatic;
      if (!rs || toBase64(rs) !== this.opts.host.hostKey) {
        this.fail('host_key_mismatch', 'O computador respondeu com uma chave diferente da pareada.');
        return;
      }
      const hh = HostHandshake.safeParse(JSON.parse(utf8.decode(payload)));
      if (!hh.success || hh.data.hostId !== this.opts.host.hostId) {
        this.fail('host_key_mismatch', 'Identificação do computador inválida.');
        return;
      }
      const mine: DeviceHandshake = this.pairingToken
        ? {
            mode: 'pair',
            token: this.pairingToken,
            deviceName: this.opts.deviceName,
            signKey: this.opts.identity.signPublicB64,
          }
        : { mode: 'session', signKey: this.opts.identity.signPublicB64 };
      const { message, session } = this.noise.writeMessage3(utf8.encode(JSON.stringify(mine)));
      this.noise = null;
      this.session = session;
      this.relaySend({ t: 'send', data: toBase64(message) });
    } catch {
      // A broken frame ends this session; the next host_status restarts it.
      this.session = null;
      this.noise = null;
      this.ws?.close();
    }
  }

  private onEnvelopeText(text: string): void {
    let env: Envelope;
    try {
      env = decode(text);
    } catch {
      return;
    }
    if (env.hostId !== this.opts.host.hostId) return;
    switch (env.type) {
      case 'PairingStatus':
        if (env.payload.state === 'waiting' && this.session) {
          this.setState({ kind: 'waiting_confirmation', sas: sasCode(this.session.handshakeHash) });
        } else if (env.payload.state === 'accepted') {
          this.pairingToken = undefined;
          this.sendEnvelope({
            type: 'Hello',
            payload: {
              versions: [...SUPPORTED_VERSIONS],
              deviceName: this.opts.deviceName,
              appVersion: this.opts.appVersion,
            },
          });
        } else if (env.payload.state === 'rejected') {
          this.fail('rejected', env.payload.detail ?? 'O pareamento foi recusado no computador.');
        } else {
          this.fail('unauthorized', env.payload.detail ?? 'Este celular não está mais autorizado.');
        }
        return;
      case 'Welcome':
        this.setState({ kind: 'connected', host: env.payload.host });
        break;
      case 'VersionMismatch':
        this.fail('version', 'Atualize o app: o computador usa outra versão do protocolo.');
        return;
      default:
        break;
    }
    this.opts.onEnvelope?.(env);
  }

  private sendEnvelope(command: Command, conversationId?: string): string | null {
    if (!this.session) return null;
    const messageId = toBase64(randomBytes(12)).replace(/[+/=]/g, 'x');
    const env = {
      v: PROTOCOL_VERSION,
      messageId,
      deviceId: this.opts.identity.id,
      hostId: this.opts.host.hostId,
      ...(conversationId ? { conversationId } : {}),
      ts: new Date().toISOString(),
      ...command,
    } as Envelope;
    for (const frame of this.session.encrypt(utf8.encode(encode(env)))) {
      this.relaySend({ t: 'send', data: toBase64(frame) });
    }
    return messageId;
  }
}

export type { MessageType };
