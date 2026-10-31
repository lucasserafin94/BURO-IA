// Must be imported first. @noble/* needs crypto.getRandomValues, which
// Hermes doesn't provide; expo-crypto fills it from the OS CSPRNG.
import * as Crypto from 'expo-crypto';

const g = globalThis as { crypto?: { getRandomValues?: unknown } };
if (!g.crypto || typeof g.crypto.getRandomValues !== 'function') {
  Object.defineProperty(globalThis, 'crypto', {
    value: { ...(g.crypto ?? {}), getRandomValues: Crypto.getRandomValues },
    configurable: true,
  });
}
