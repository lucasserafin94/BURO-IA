// First message on a fresh install: "olá" must install BURO's own engine
// (llama.cpp) and the recommended model, then answer with streaming.
// Usage: node first-chat.js [--keep]
//   Runs on a fresh data folder. --keep reuses the previous downloads.
// Afterwards BURO is killed by force and the script checks that its
// llama-server died with it (Windows job object).
const fs = require('fs');
const path = require('path');
const { execSync } = require('child_process');
const { launch, send, sleep } = require('./lib');

const ROOT = process.env.BURO_E2E_DIR || path.join(require('os').tmpdir(), 'buro-e2e');
const dataDir = path.join(ROOT, 'first-chat');
const INSTALL_TIMEOUT = 90 * 60 * 1000;
/** The answer is final once its text stops changing for this long. */
const SETTLE = 4000;

const serverPids = () => {
  try {
    return execSync('tasklist /FI "IMAGENAME eq llama-server.exe" /FO CSV /NH', { encoding: 'utf8' })
      .split('\n')
      .map((l) => l.split('","')[1])
      .filter(Boolean);
  } catch {
    return [];
  }
};

(async () => {
  if (!process.argv.includes('--keep')) fs.rmSync(dataDir, { recursive: true, force: true });
  fs.mkdirSync(dataDir, { recursive: true });
  const before = serverPids();
  const app = await launch({ dataDir });
  let ok = false;
  try {
    const s = await app.invoke('get_settings');
    await app.invoke('update_settings', {
      settings: { ...s, onboardingCompleted: true, autoMode: true, chatModel: null, internet: 'off' },
    });
    await app.evaluate('location.reload()').catch(() => {});
    await sleep(3000);
    // Records every length the last answer goes through, every 20 ms, so a
    // streamed answer is told apart from one that appears all at once.
    await app.evaluate(`(() => {
      window.__lengths = [];
      setInterval(() => {
        const a = [...document.querySelectorAll('.msg.assistant')].pop();
        const n = a ? a.innerText.trim().length : 0;
        if (n && window.__lengths[window.__lengths.length - 1] !== n) window.__lengths.push(n);
      }, 20);
    })()`);
    const started = Date.now();
    await send(app, 'olá');

    let card = null;
    for (let i = 0; i < 10 && !card; i++) {
      await sleep(1000);
      card = await app.evaluate(`document.querySelector('.install-card')?.innerText ?? null`);
    }
    console.log(`card (${((Date.now() - started) / 1000).toFixed(1)}s): ${String(card).replace(/\s+/g, ' ')}`);

    let answer = '';
    let changedAt = Date.now();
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
      if (text !== answer) {
        answer = text;
        changedAt = Date.now();
      } else if (answer && Date.now() - changedAt > SETTLE) {
        break;
      }
    }
    const secs = ((Date.now() - started - SETTLE) / 1000).toFixed(1);
    const lengths = await app.evaluate('window.__lengths');
    const runtimes = await app.invoke('get_runtime_status');
    const engine = runtimes.find((r) => r.kind === 'llamaCpp');
    const installed = await app.invoke('list_installed_models');
    console.log(
      `answer after ${secs}s (${lengths.length} streamed lengths): ${answer.replace(/\s+/g, ' ').slice(0, 200)}`,
    );
    console.log(`engine: ${engine?.version} running=${engine?.running}`);
    console.log(`models: ${installed.map((m) => `${m.name} [${m.runtime}]`).join(', ')}`);
    ok = !!answer && lengths.length > 1 && engine?.installed && installed.some((m) => m.runtime === 'llamaCpp');
  } finally {
    // Kill BURO by force: its llama-server must not survive it.
    const ours = serverPids().filter((p) => !before.includes(p));
    try {
      execSync(`taskkill /F /PID ${app.child.pid}`, { stdio: 'ignore' });
    } catch {}
    await sleep(2000);
    const left = serverPids().filter((p) => ours.includes(p));
    console.log(
      `llama-server after killing BURO: ${ours.length ? (left.length ? 'STILL RUNNING' : 'gone') : 'none was running'}`,
    );
    ok = ok && ours.length > 0 && left.length === 0;
    console.log(ok ? '\nOK' : '\nFAIL');
    process.exitCode = ok ? 0 : 1;
    app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
