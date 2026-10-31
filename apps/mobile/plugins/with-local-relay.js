// Android release builds block plain ws:// by default, so pairing with a
// relay on the home network (ws://192.168.x.x, or 127.0.0.1 over USB) hung on
// "Conectando ao computador…" forever. Everything the app sends is already
// end-to-end encrypted (Noise, with the computer's key pinned at pairing), so
// ws:// only exposes metadata; the desktop accepts ws:// only for local
// networks and wss:// everywhere else.
const { withAndroidManifest } = require('expo/config-plugins');

module.exports = function withLocalRelay(config) {
  return withAndroidManifest(config, (c) => {
    const app = c.modResults.manifest.application?.[0];
    if (app) app.$['android:usesCleartextTraffic'] = 'true';
    return c;
  });
};
