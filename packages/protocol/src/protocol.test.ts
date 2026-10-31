import { describe, expect, it } from 'vitest';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  ProtocolError,
  ReorderBuffer,
  approvalSigningPayload,
  decode,
  encode,
  negotiate,
  parsePairingLink,
  pairingLinkToUri,
  parseRelayFrame,
  relayAuthPayload,
  fromBase64,
  toBase64,
} from './index';

const dir = join(__dirname, '..', 'fixtures');

describe('fixtures produced by the Rust implementation', () => {
  const files = readdirSync(dir).filter((f) => f.endsWith('.json'));

  it('exist', () => {
    expect(files.length).toBeGreaterThanOrEqual(9);
  });

  for (const f of files) {
    it(`decodes ${f} and re-encodes to the same JSON`, () => {
      const text = readFileSync(join(dir, f), 'utf8');
      const env = decode(text);
      expect(JSON.parse(encode(env))).toEqual(JSON.parse(text));
    });
  }

  it('narrows payload types', () => {
    const env = decode(readFileSync(join(dir, 'install_required.json'), 'utf8'));
    if (env.type !== 'InstallRequired') throw new Error('wrong type');
    expect(env.payload.options[0]?.installRef).toBe('sdcpp:z-image-turbo/q4_k');
    expect(env.seq).toBe(50);
  });
});

describe('validation', () => {
  it('rejects unknown types (no shell command exists)', () => {
    const s = JSON.stringify({
      v: 1,
      messageId: 'x',
      deviceId: 'd',
      hostId: 'h',
      ts: '2026-10-29T12:00:00Z',
      type: 'RunShell',
      payload: { cmd: 'rm -rf /' },
    });
    expect(() => decode(s)).toThrow(ProtocolError);
  });

  it('rejects other protocol versions', () => {
    const s = JSON.stringify({ v: 9, messageId: 'x', deviceId: 'd', hostId: 'h', ts: 't', type: 'Ping' });
    try {
      decode(s);
      throw new Error('should fail');
    } catch (e) {
      expect((e as ProtocolError).code).toBe('unsupported_version');
    }
  });

  it('negotiates', () => {
    expect(negotiate([1])).toBe(1);
    expect(negotiate([3])).toBeNull();
  });

  it('matches the Rust approval signing payload', () => {
    expect(new TextDecoder().decode(approvalSigningPayload('ap', 'n', 'allow'))).toBe('buro-approval-v1\nap\nn\nallow');
  });
});

describe('ReorderBuffer', () => {
  it('orders, buffers gaps and drops duplicates', () => {
    const b = new ReorderBuffer<string>(10);
    expect(b.push(10, 'old')).toEqual([]);
    expect(b.push(12, 'b')).toEqual([]);
    expect(b.hasGap).toBe(true);
    expect(b.push(11, 'a')).toEqual([
      [11, 'a'],
      [12, 'b'],
    ]);
    expect(b.push(12, 'dup')).toEqual([]);
    expect(b.lastDelivered).toBe(12);
  });
});

describe('pairing and relay', () => {
  // Same string as the Rust test `pairing::tests::link_roundtrip`.
  const uri =
    'buro://pair?d=eyJ2IjoxLCJyZWxheVVybCI6IndzczovL3JlbGF5LmV4YW1wbGUiLCJob3N0SWQiOiJoX2FiIiwiaG9zdEtleSI6ImEyVjUiLCJ0b2tlbiI6InQwayIsImhvc3ROYW1lIjoiUEMgZG8gTHVjYXMifQ';

  it('reads the pairing link made by Rust', () => {
    const l = parsePairingLink(uri);
    expect(l?.hostName).toBe('PC do Lucas');
    expect(l && pairingLinkToUri(l)).toBe(uri);
    expect(parsePairingLink('buro://pair?d=!!')).toBeNull();
  });

  it('parses relay frames and rejects unknown ones', () => {
    expect(parseRelayFrame('{"t":"send","peer":"d_1","data":"AA=="}')).toEqual({
      t: 'send',
      peer: 'd_1',
      data: 'AA==',
    });
    expect(parseRelayFrame('{"t":"exec","cmd":"ls"}')).toBeNull();
    expect(new TextDecoder().decode(relayAuthPayload('host', 'n'))).toBe('buro-relay-auth-v1\nhost\nn');
  });

  it('base64 roundtrips', () => {
    for (let n = 0; n < 40; n++) {
      const b = Uint8Array.from({ length: n }, (_, i) => (i * 37 + n) & 0xff);
      expect(toBase64(b)).toBe(Buffer.from(b).toString('base64'));
      expect(fromBase64(toBase64(b))).toEqual(b);
    }
  });
});
