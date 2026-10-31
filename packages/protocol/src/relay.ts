// Frames between a peer and the BURO Relay. Mirrors `remote_protocol::relay`.

import { z } from 'zod';

export const MAX_RELAY_FRAME_BYTES = 96 * 1024;

export const PeerRole = z.enum(['host', 'device']);
export type PeerRole = z.infer<typeof PeerRole>;

export const RelayFrame = z.discriminatedUnion('t', [
  z.object({ t: z.literal('challenge'), nonce: z.string() }),
  z.object({
    t: z.literal('auth'),
    role: PeerRole,
    publicKey: z.string(),
    signature: z.string(),
    hostId: z.string().optional(),
  }),
  z.object({ t: z.literal('ready'), id: z.string() }),
  z.object({ t: z.literal('host_status'), online: z.boolean() }),
  z.object({ t: z.literal('peer_open'), peer: z.string() }),
  z.object({ t: z.literal('peer_close'), peer: z.string() }),
  z.object({ t: z.literal('send'), peer: z.string().optional(), data: z.string() }),
  z.object({ t: z.literal('data'), peer: z.string().optional(), data: z.string() }),
  z.object({ t: z.literal('kick'), peer: z.string() }),
  z.object({ t: z.literal('error'), code: z.string(), message: z.string() }),
]);
export type RelayFrame = z.infer<typeof RelayFrame>;

export function parseRelayFrame(text: string): RelayFrame | null {
  if (text.length > MAX_RELAY_FRAME_BYTES) return null;
  try {
    const r = RelayFrame.safeParse(JSON.parse(text));
    return r.success ? r.data : null;
  } catch {
    return null;
  }
}

/** Same bytes as Rust `relay_auth_payload`. */
export function relayAuthPayload(role: PeerRole, nonce: string): Uint8Array {
  return new TextEncoder().encode(`buro-relay-auth-v1\n${role}\n${nonce}`);
}
