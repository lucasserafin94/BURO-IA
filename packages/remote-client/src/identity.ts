// Long-term device keys: Ed25519 (relay identity, approval signatures) and
// X25519 (Noise static key). Same 64-byte layout as Rust `Identity`.

import { ed25519 } from '@noble/curves/ed25519.js';
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex, randomBytes } from '@noble/hashes/utils.js';
import { toBase64, fromBase64 } from '@buro/protocol';
import { keyPairFromSecret, type KeyPair } from './noise';

export function peerId(prefix: 'd_' | 'h_', signPublic: Uint8Array): string {
  return prefix + bytesToHex(sha256(signPublic).subarray(0, 16));
}

export class DeviceIdentity {
  readonly signPublic: Uint8Array;
  readonly noise: KeyPair;

  private constructor(private readonly secret: Uint8Array) {
    if (secret.length !== 64) throw new Error('identity: invalid secret');
    this.signPublic = ed25519.getPublicKey(secret.subarray(0, 32));
    this.noise = keyPairFromSecret(secret.slice(32));
  }

  static generate(): DeviceIdentity {
    return new DeviceIdentity(randomBytes(64));
  }

  static fromSecret(secret: Uint8Array): DeviceIdentity {
    return new DeviceIdentity(secret.slice());
  }

  static fromBase64(s: string): DeviceIdentity {
    return DeviceIdentity.fromSecret(fromBase64(s));
  }

  /** For the OS keychain only. */
  toBase64(): string {
    return toBase64(this.secret);
  }

  get id(): string {
    return peerId('d_', this.signPublic);
  }

  get signPublicB64(): string {
    return toBase64(this.signPublic);
  }

  sign(message: Uint8Array): string {
    return toBase64(ed25519.sign(message, this.secret.subarray(0, 32)));
  }
}

export function verifySignature(publicB64: string, message: Uint8Array, signatureB64: string): boolean {
  try {
    return ed25519.verify(fromBase64(signatureB64), message, fromBase64(publicB64));
  } catch {
    return false;
  }
}
