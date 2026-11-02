// Drives the real BURO window over the WebView2 DevTools port (Windows).
// The app runs on its own data folder (BURO_DATA_DIR), so the user's
// conversations are never touched.
const { spawn } = require('child_process');
const path = require('path');

// Test data lives outside the repo (and outside OneDrive): BURO_E2E_DIR or the temp folder.
const ROOT = process.env.BURO_E2E_DIR || path.join(require('os').tmpdir(), 'buro-e2e');
const EXE =
  process.env.BURO_E2E_EXE || path.join(process.env.LOCALAPPDATA, 'buro-target', 'release', 'buro-desktop.exe');
// Not WebView2's usual 9333: another test window on the same port would be
// driven by this script (and its approval cards clicked).
const PORT = Number(process.env.BURO_E2E_PORT || 9533);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function launch({ dataDir = path.join(ROOT, 'data'), env = {} } = {}) {
  // Two test windows on one DevTools port drive each other: one script's
  // Enter landed on the other's "Autorizar" button. Refuse to start then.
  const busy = await fetch(`http://127.0.0.1:${PORT}/json`).then(
    () => true,
    () => false,
  );
  if (busy) throw new Error(`Já há um BURO de teste aberto na porta ${PORT}; feche-o antes.`);
  const child = spawn(EXE, [], {
    env: {
      ...process.env,
      RUST_LOG: process.env.RUST_LOG || 'info',
      BURO_DATA_DIR: dataDir,
      ...env,
      // One WebView2 profile per data folder: two runs never share a browser process.
      WEBVIEW2_USER_DATA_FOLDER: `${dataDir}-wv`,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}`,
    },
    // The app's own log, next to its data folder, to explain a slow or failed case.
    stdio: ['ignore', ...Array(2).fill(require('fs').openSync(`${dataDir}-app.log`, 'a'))],
    detached: false,
  });
  let target;
  for (let i = 0; i < 60 && !target; i++) {
    await sleep(500);
    try {
      const list = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
      target = list.find((t) => t.type === 'page');
    } catch {}
  }
  if (!target) throw new Error('no devtools target');
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r, j) => {
    ws.onopen = r;
    ws.onerror = j;
  });
  let id = 0;
  const waiting = new Map();
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id && waiting.has(d.id)) {
      waiting.get(d.id)(d);
      waiting.delete(d.id);
    }
  };
  const call = (method, params = {}) =>
    new Promise((r) => {
      const i = ++id;
      waiting.set(i, r);
      ws.send(JSON.stringify({ id: i, method, params }));
    });
  const evaluate = async (expression) => {
    const r = await call('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails).slice(0, 500));
    return r.result?.result?.value;
  };
  const invoke = (cmd, args = {}) =>
    evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`);
  // Wait for React to mount.
  for (let i = 0; i < 40; i++) {
    if (await evaluate('!!window.__TAURI_INTERNALS__ && !!document.querySelector("#root > *")').catch(() => false))
      break;
    await sleep(500);
  }
  // Make sure the page is this test's own window (its data folder).
  const info = await evaluate("window.__TAURI_INTERNALS__.invoke('get_app_info')").catch(() => null);
  if (!info || path.resolve(info.dataDir).toLowerCase() !== path.resolve(dataDir).toLowerCase()) {
    child.kill();
    throw new Error(`A janela na porta ${PORT} não é a deste teste (${info && info.dataDir}).`);
  }
  return {
    child,
    call,
    evaluate,
    invoke,
    close: () => {
      try {
        ws.close();
      } catch {}
      child.kill();
    },
  };
}

/// Types a message in the composer like a user and presses Enter.
async function send(app, text) {
  await app.evaluate(`(() => {
    const ta = document.querySelector('.composer textarea');
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
    set.call(ta, ${JSON.stringify(text)});
    ta.dispatchEvent(new Event('input', { bubbles: true }));
    ta.focus();
  })()`);
  await sleep(150);
  await app.call('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
  await app.call('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
}

/// Messages after the last user message, once the chat stops changing.
/// With `untilCard`, also returns as soon as an approval card waits for an answer.
async function waitAnswer(app, { timeout = 240000, settle = 4000, untilCard = false } = {}) {
  const started = Date.now();
  let last = '';
  let stableSince = Date.now();
  while (Date.now() - started < timeout) {
    await sleep(700);
    const snap = await app.evaluate(`(() => {
      const all = [...document.querySelectorAll('.msg')];
      let i = all.map(m => m.classList.contains('user')).lastIndexOf(true);
      const after = all.slice(i + 1).map(m => ({ kind: [...m.classList].filter(c => c !== 'msg').join(' '), text: m.innerText.trim() }));
      const card = !!document.querySelector('.approval-card button:not([disabled])');
      const busy = [...document.querySelectorAll('.thinking-toggle')].some(b => /Pensando/.test(b.innerText)) || !!document.querySelector('.streaming, [data-generating="true"], .stop-button, button[aria-label="Parar"]');
      return JSON.stringify({ after, busy, card });
    })()`);
    // A card waiting for an answer ends the wait at once (the step's timer
    // keeps the screen changing every second while it waits).
    if (untilCard && JSON.parse(snap).card) return { ...JSON.parse(snap), ms: Date.now() - started };
    if (snap !== last) {
      last = snap;
      stableSince = Date.now();
      continue;
    }
    const s = JSON.parse(snap);
    if (!s.busy && s.after.length && Date.now() - stableSince > settle)
      return { ...s, ms: Date.now() - started - settle };
  }
  const s = JSON.parse(last || '{"after":[]}');
  return { ...s, timeout: true, ms: Date.now() - started };
}

module.exports = { launch, send, waitAnswer, sleep };
