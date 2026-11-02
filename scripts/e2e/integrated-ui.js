// Integrated UI smoke test, no inference, keys, downloads or provider calls.
// Use a new BURO_E2E_DIR and an unused BURO_E2E_PORT for every run.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { launch, sleep } = require('./lib');

async function until(check, label) {
  for (let i = 0; i < 60; i++) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(`Timeout: ${label}`);
}

(async () => {
  const root = process.env.BURO_E2E_DIR;
  assert(root, 'BURO_E2E_DIR must identify a new, isolated test directory');
  assert(!fs.existsSync(path.join(root, 'data')), 'Use fresh data, never a user profile');
  fs.mkdirSync(root, { recursive: true });
  const app = await launch();
  try {
    const settings = await app.invoke('get_settings');
    assert.equal(settings.cloud.enabled, false);
    assert.equal(settings.cloud.imageModel, null);
    await app.invoke('update_settings', { settings: { ...settings, onboardingCompleted: true } });
    await app.evaluate('location.reload()');
    await until(() => app.evaluate('!!document.querySelector(\'button[title="Configurações"]\')'), 'settings button');
    await app.evaluate('document.querySelector(\'button[title="Configurações"]\').click()');
    await until(
      () => app.evaluate('[...document.querySelectorAll("button")].some(b => b.textContent.trim() === "Nuvem")'),
      'cloud settings',
    );
    await app.evaluate('[...document.querySelectorAll("button")].find(b => b.textContent.trim() === "Nuvem").click()');
    await until(
      () => app.evaluate('!!document.querySelector(\'input[aria-label="Modelo de imagens OpenAI"]\')'),
      'image preference',
    );
    await app.evaluate(`(() => {
      const input = document.querySelector('input[aria-label="Modelo de imagens OpenAI"]');
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, 'test-only-image-model');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(100);
    await app.evaluate(
      '[...document.querySelectorAll("button")].find(b => b.textContent.trim() === "Salvar preferência de imagem").click()',
    );
    await until(
      async () => (await app.invoke('get_settings')).cloud.imageModel === 'test-only-image-model',
      'preference persisted',
    );
    assert.equal((await app.invoke('get_settings')).cloud.enabled, false);
    await app.evaluate('location.reload()');
    await until(() => app.evaluate('!!document.querySelector(\'button[title="Configurações"]\')'), 'reload');
    assert.equal((await app.invoke('get_settings')).cloud.imageModel, 'test-only-image-model');
    console.log(
      'PASS: fresh defaults, cloud image settings rendered, preference saved and survived reload, cloud remained disabled.',
    );
  } finally {
    app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
