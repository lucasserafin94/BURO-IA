// First message on a machine without Ollama: "olá" must install BURO's own
// engine (llama.cpp) and the recommended model, then answer with streaming.
// Usage: node first-chat.js [--keep]
//   Runs on a fresh data folder with BURO_CHAT_RUNTIME=llamacpp, so it works
//   even where Ollama is installed. --keep reuses the previous downloads.
const fs = require('fs');
const path = require('path');
const { launch, send, sleep } = require('./lib');

const ROOT = process.env.BURO_E2E_DIR || path.join(require('os').tmpdir(), 'buro-e2e');
const dataDir = path.join(ROOT, 'first-chat');
const INSTALL_TIMEOUT = 90 * 60 * 1000;

(async () => {
  if (!process.argv.includes('--keep')) fs.rmSync(dataDir, { recursive: true, force: true });
  fs.mkdirSync(dataDir, { recursive: true });
  const app = await launch({ dataDir, env: { BURO_CHAT_RUNTIME: 'llamacpp' } });
  try {
    const s = await app.invoke('get_settings');
    await app.invoke('update_settings', {
      settings: { ...s, onboardingCompleted: true, autoMode: true, chatModel: null, internet: 'off' },
    });
    await app.evaluate('location.reload()').catch(() => {});
    await sleep(3000);
    const started = Date.now();
    await send(app, 'olá');

    // 1. The install card appears and the download runs.
    let card = null;
    for (let i = 0; i < 60 && !card; i++) {
      await sleep(1000);
      card = await app.evaluate(`document.querySelector('.install-card')?.innerText ?? null`);
    }
    console.log(`card (${((Date.now() - started) / 1000).toFixed(1)}s): ${String(card).replace(/\s+/g, ' ')}`);

    // 2. Wait for the answer: an assistant message with text, streamed.
    let lastLen = 0;
    let growths = 0;
    let answer = '';
    let lastLog = 0;
    while (Date.now() - started < INSTALL_TIMEOUT) {
      await sleep(250);
      const snap = await app.evaluate(`(() => {
        const a = [...document.querySelectorAll('.msg.assistant')].pop();
        const card = document.querySelector('.install-card .dl-meta, .install-card .install-done-line');
        return JSON.stringify({ text: a ? a.innerText.trim() : '', card: card ? card.innerText : '' });
      })()`);
      const { text, card: progress } = JSON.parse(snap);
      if (Date.now() - lastLog > 30000) {
        lastLog = Date.now();
        console.log(`  ${((Date.now() - started) / 1000).toFixed(0)}s · ${progress.replace(/\s+/g, ' ')}`);
      }
      if (text.length > lastLen) {
        if (lastLen > 0) growths++;
        lastLen = text.length;
      }
      const busy = await app.evaluate(`!!document.querySelector('button[aria-label="Parar"], .stop-button')`);
      if (text && !busy) {
        answer = text;
        break;
      }
    }
    const secs = ((Date.now() - started) / 1000).toFixed(1);
    const runtimes = await app.invoke('get_runtime_status');
    const llama = runtimes.find((r) => r.kind === 'llamaCpp');
    const installed = await app.invoke('list_installed_models');
    console.log(`answer after ${secs}s (${growths} streamed updates): ${answer.replace(/\s+/g, ' ').slice(0, 200)}`);
    console.log(`engine: ${llama?.version} running=${llama?.running}`);
    console.log(`models: ${installed.map((m) => `${m.name} [${m.runtime}]`).join(', ')}`);
    const ok = !!answer && growths > 0 && llama?.installed && installed.some((m) => m.runtime === 'llamaCpp');
    console.log(ok ? '\nOK' : '\nFAIL');
    process.exitCode = ok ? 0 : 1;
  } finally {
    app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
