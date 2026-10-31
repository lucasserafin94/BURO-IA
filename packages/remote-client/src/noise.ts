// Noise_XX_25519_ChaChaPoly_SHA256 (Noise Protocol Framework, rev. 34)
// over audited primitives (@noble/*). Mirrors the host's `snow`; the
// fixture test pins both to the same bytes.

import { chacha20poly1305 } from '@noble/ciphers/chacha.js';
import { x25519 } from '@noble/curves/ed25519.js';
import { hmac } from '@noble/hashes/hmac.js';
import { sha256 } from '@noble/hashes/sha2.js';

export const PROTOCOL_NAME = 'Noise_XX_25519_ChaChaPoly_SHA256';
export const PROLOGUE = new TextEncoder().encode('buro-remote-v1');
export const MAX_MESSAGE = 65535;
export const CHUNK_BYTES = 60_000;
export const MAX_PLAINTEXT = 1024 * 1024;

const EMPTY = new Uint8Array(0);

function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

function hkdf(ck: Uint8Array, ikm: Uint8Array): [Uint8Array, Uint8Array] {
  const temp = hmac(sha256, ck, ikm);
  const o1 = hmac(sha256, temp, Uint8Array.of(1));
  const o2 = hmac(sha256, temp, concat(o1, Uint8Array.of(2)));
  return [o1, o2];
}

class CipherState {
  private n = 0n;
  constructor(private k: Uint8Array | null = null) {}

  hasKey(): boolean {
    return this.k !== null;
  }

  private nonce(): Uint8Array {
    const b = new Uint8Array(12);
    new DataView(b.buffer).setBigUint64(4, this.n, true);
    return b;
  }

  encrypt(ad: Uint8Array, plaintext: Uint8Array): Uint8Array {
    if (!this.k) return plaintext;
    const c = chacha20poly1305(this.k, this.nonce(), ad).encrypt(plaintext);
    this.n += 1n;
    return c;
  }

  decrypt(ad: Uint8Array, ciphertext: Uint8Array): Uint8Array {
    if (!this.k) return ciphertext;
    const p = chacha20poly1305(this.k, this.nonce(), ad).decrypt(ciphertext);
    this.n += 1n;
    return p;
  }
}

export interface KeyPair {
  secret: Uint8Array;
  public: Uint8Array;
}

export function keyPairFromSecret(secret: Uint8Array): KeyPair {
  return { secret, public: x25519.getPublicKey(secret) };
}

/** Initiator side of XX (the phone). The host is always the responder. */
export class XXInitiator {
  private h: Uint8Array;
  private ck: Uint8Array;
  private cs = new CipherState();
  private e: KeyPair;
  private re: Uint8Array | null = null;
  private rs: Uint8Array | null = null;
  private step = 0;

  constructor(
    private readonly s: KeyPair,
    ephemeralSecret: Uint8Array,
  ) {
    this.h = new TextEncoder().encode(PROTOCOL_NAME); // exactly 32 bytes
    this.ck = this.h;
    this.mixHash(PROLOGUE);
    this.e = keyPairFromSecret(ephemeralSecret);
  }

  private mixHash(data: Uint8Array): void {
    this.h = sha256(concat(this.h, data));
  }

  private mixKey(ikm: Uint8Array): void {
    const [ck, k] = hkdf(this.ck, ikm);
    this.ck = ck;
    this.cs = new CipherState(k);
  }

  private encryptAndHash(p: Uint8Array): Uint8Array {
    const c = this.cs.encrypt(this.h, p);
    this.mixHash(c);
    return c;
  }

  private decryptAndHash(c: Uint8Array): Uint8Array {
    const p = this.cs.decrypt(this.h, c);
    this.mixHash(c);
    return p;
  }

  /** -> e */
  writeMessage1(payload: Uint8Array = EMPTY): Uint8Array {
    if (this.step !== 0) throw new Error('noise: wrong handshake step');
    this.step = 1;
    this.mixHash(this.e.public);
    return concat(this.e.public, this.encryptAndHash(payload));
  }

  /** <- e, ee, s, es. Returns the decrypted payload. */
  readMessage2(msg: Uint8Array): Uint8Array {
    if (this.step !== 1) throw new Error('noise: wrong handshake step');
    if (msg.length < 32 + 48 || msg.length > MAX_MESSAGE) throw new Error('noise: bad message 2');
    this.step = 2;
    this.re = msg.slice(0, 32);
    this.mixHash(this.re);
    this.mixKey(x25519.getSharedSecret(this.e.secret, this.re));
    this.rs = this.decryptAndHash(msg.slice(32, 80));
    this.mixKey(x25519.getSharedSecret(this.e.secret, this.rs));
    return this.decryptAndHash(msg.slice(80));
  }

  /** The responder's static key (known after message 2). */
  get remoteStatic(): Uint8Array | null {
    return this.rs;
  }

  /** -> s, se. Finishes the handshake. */
  writeMessage3(payload: Uint8Array): { message: Uint8Array; session: NoiseSession } {
    if (this.step !== 2 || !this.re || !this.rs) throw new Error('noise: wrong handshake step');
    this.step = 3;
    const c = this.encryptAndHash(this.s.public);
    this.mixKey(x25519.getSharedSecret(this.s.secret, this.re));
    const message = concat(c, this.encryptAndHash(payload));
    const [k1, k2] = hkdf(this.ck, EMPTY);
    return { message, session: new NoiseSession(new CipherState(k1), new CipherState(k2), this.h, this.rs) };
  }
}

/** Transport after the handshake, with the same chunk framing as the host. */
export class NoiseSession {
  private partial: Uint8Array[] = [];
  private partialLen = 0;

  constructor(
    private readonly send: CipherState,
    private readonly recv: CipherState,
    readonly handshakeHash: Uint8Array,
    readonly remoteStatic: Uint8Array,
  ) {}

  encrypt(plaintext: Uint8Array): Uint8Array[] {
    if (plaintext.length > MAX_PLAINTEXT) throw new Error('noise: message too large');
    const out: Uint8Array[] = [];
    const count = Math.max(1, Math.ceil(plaintext.length / CHUNK_BYTES));
    for (let i = 0; i < count; i++) {
      const chunk = plaintext.subarray(i * CHUNK_BYTES, (i + 1) * CHUNK_BYTES);
      out.push(this.send.encrypt(EMPTY, concat(Uint8Array.of(i === count - 1 ? 0 : 1), chunk)));
    }
    return out;
  }

  /** Returns the whole message when its last chunk arrives. */
  decrypt(frame: Uint8Array): Uint8Array | null {
    if (frame.length > MAX_MESSAGE) throw new Error('noise: frame too large');
    const p = this.recv.decrypt(EMPTY, frame);
    const flag = p[0];
    const body = p.subarray(1);
    if (flag === undefined || (flag !== 0 && flag !== 1)) throw new Error('noise: malformed frame');
    if (this.partialLen + body.length > MAX_PLAINTEXT) {
      this.partial = [];
      this.partialLen = 0;
      throw new Error('noise: message too large');
    }
    this.partial.push(body.slice());
    this.partialLen += body.length;
    if (flag === 1) return null;
    const whole = concat(...this.partial);
    this.partial = [];
    this.partialLen = 0;
    return whole;
  }
}

/** 6-digit pairing code, same as Rust `sas_code`. */
export function sasCode(handshakeHash: Uint8Array): string {
  const d = sha256(concat(new TextEncoder().encode('buro-sas-v1'), handshakeHash));
  const n = new DataView(d.buffer, d.byteOffset).getUint32(0, false) % 1_000_000;
  return n.toString().padStart(6, '0');
}
