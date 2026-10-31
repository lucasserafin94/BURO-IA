import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { hexToBytes, bytesToHex } from '@noble/hashes/utils.js';
import { DeviceIdentity, verifySignature } from './identity';
import { XXInitiator, sasCode } from './noise';

const fx = JSON.parse(readFileSync(join(__dirname, '..', 'fixtures', 'crypto.json'), 'utf8')) as Record<string, string>;
const get = (k: string): string => {
  const v = fx[k];
  if (v === undefined) throw new Error(`fixture field ${k}`);
  return v;
};

describe('interop with the Rust host (snow)', () => {
  const device = DeviceIdentity.fromSecret(hexToBytes(get('deviceSecret')));

  it('derives the same keys and id', () => {
    expect(bytesToHex(device.noise.public)).toBe(get('deviceNoisePublic'));
    expect(bytesToHex(device.signPublic)).toBe(get('deviceSignPublic'));
    expect(device.id).toBe(get('deviceId'));
  });

  it('signs like ed25519-dalek', () => {
    const msg = new TextEncoder().encode('buro');
    expect(device.sign(msg)).toBe(get('signature'));
    expect(verifySignature(device.signPublicB64, msg, get('signature'))).toBe(true);
    expect(verifySignature(device.signPublicB64, new TextEncoder().encode('outro'), get('signature'))).toBe(false);
  });

  it('runs the XX handshake byte for byte and decrypts host traffic', () => {
    const i = new XXInitiator(device.noise, hexToBytes(get('deviceEphemeral')));
    expect(bytesToHex(i.writeMessage1())).toBe(get('msg1'));
    const p2 = i.readMessage2(hexToBytes(get('msg2')));
    expect(new TextDecoder().decode(p2)).toBe(get('payload2'));
    expect(bytesToHex(i.remoteStatic!)).toBe(get('hostNoisePublic'));
    const { message, session } = i.writeMessage3(new TextEncoder().encode(get('payload3')));
    expect(bytesToHex(message)).toBe(get('msg3'));
    expect(bytesToHex(session.handshakeHash)).toBe(get('handshakeHash'));
    expect(sasCode(session.handshakeHash)).toBe(get('sas'));
    const [c1] = session.encrypt(new TextEncoder().encode('from device'));
    expect(bytesToHex(c1!)).toBe(get('deviceToHost1'));
    expect(new TextDecoder().decode(session.decrypt(hexToBytes(get('hostToDevice1')))!)).toBe('from host');
    const [c3] = session.encrypt(new TextEncoder().encode('again'));
    expect(bytesToHex(c3!)).toBe(get('deviceToHost2'));
  });

  it('rejects a tampered host frame', () => {
    const i = new XXInitiator(device.noise, hexToBytes(get('deviceEphemeral')));
    i.writeMessage1();
    const m2 = hexToBytes(get('msg2'));
    m2[40] = (m2[40] ?? 0) ^ 1;
    expect(() => i.readMessage2(m2)).toThrow();
  });
});
