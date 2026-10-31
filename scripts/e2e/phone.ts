// A "phone" for the remote e2e test: the same @buro/remote-client the
// mobile app uses, driven from Node. Bundled by remote.js with esbuild.

import { DeviceIdentity, RemoteClient, hostFromLink, type ClientState } from '@buro/remote-client';
import { parsePairingLink, type Envelope } from '@buro/protocol';

export interface Phone {
  client: RemoteClient;
  identity: DeviceIdentity;
  events: Array<{ at: number; env: Envelope }>;
  states: ClientState[];
  waitState: (kind: ClientState['kind'], ms?: number) => Promise<ClientState>;
  waitEvent: (pred: (e: Envelope) => boolean, ms?: number) => Promise<Envelope>;
}

export function phone(linkOrHost: string, opts: { identity?: DeviceIdentity; pair: boolean; name?: string }): Phone {
  const link = parsePairingLink(linkOrHost);
  if (!link) throw new Error('bad pairing link');
  const identity = opts.identity ?? DeviceIdentity.generate();
  const events: Phone['events'] = [];
  const states: ClientState[] = [];
  const waiters: Array<() => void> = [];
  const wake = () => waiters.splice(0).forEach((w) => w());
  const client = new RemoteClient({
    identity,
    host: hostFromLink(link),
    deviceName: opts.name ?? 'Celular de teste',
    appVersion: '0.1.0-e2e',
    ...(opts.pair ? { pairingToken: link.token } : {}),
    onState: (s) => {
      states.push(s);
      wake();
    },
    onEnvelope: (env) => {
      events.push({ at: Date.now(), env });
      wake();
    },
  });
  const until = <T>(check: () => T | undefined, ms: number, what: string) =>
    new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`timeout: ${what}`)), ms);
      const tick = () => {
        const v = check();
        if (v !== undefined) {
          clearTimeout(timer);
          resolve(v);
        } else waiters.push(tick);
      };
      tick();
    });
  let seenEvents = 0;
  return {
    client,
    identity,
    events,
    states,
    waitState: (kind, ms = 30000) =>
      until(() => (client.current.kind === kind ? client.current : undefined), ms, `state ${kind}`),
    waitEvent: (pred, ms = 60000) =>
      until(
        () => {
          for (; seenEvents < events.length; seenEvents++) {
            const e = events[seenEvents]!.env;
            if (pred(e)) {
              seenEvents++;
              return e;
            }
          }
          return undefined;
        },
        ms,
        'event',
      ),
  };
}

export { DeviceIdentity };
