// Pairing link (QR code) and Noise handshake payloads.
// Mirrors `remote_protocol::pairing`.

import { z } from 'zod';
import { fromBase64, toBase64Url, utf8 } from './base64';

export const PAIRING_LINK_PREFIX = 'buro://pair?d=';

export const PairingLink = z.object({
  v: z.number().int(),
  relayUrl: z.string().regex(/^wss?:\/\//),
  hostId: z.string().min(1),
  hostKey: z.string().min(1),
  token: z.string().min(1),
  hostName: z.string(),
});
export type PairingLink = z.infer<typeof PairingLink>;

export function parsePairingLink(uri: string): PairingLink | null {
  const t = uri.trim();
  if (!t.startsWith(PAIRING_LINK_PREFIX)) return null;
  try {
    const r = PairingLink.safeParse(JSON.parse(utf8.decode(fromBase64(t.slice(PAIRING_LINK_PREFIX.length)))));
    return r.success ? r.data : null;
  } catch {
    return null;
  }
}

export function pairingLinkToUri(link: PairingLink): string {
  return PAIRING_LINK_PREFIX + toBase64Url(utf8.encode(JSON.stringify(link)));
}

export const HostHandshake = z.object({ hostId: z.string(), hostName: z.string() });
export type HostHandshake = z.infer<typeof HostHandshake>;

export const DeviceHandshake = z.discriminatedUnion('mode', [
  z.object({ mode: z.literal('pair'), token: z.string(), deviceName: z.string(), signKey: z.string() }),
  z.object({ mode: z.literal('session'), signKey: z.string() }),
]);
export type DeviceHandshake = z.infer<typeof DeviceHandshake>;
