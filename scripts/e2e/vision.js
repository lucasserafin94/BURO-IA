// Attached image → the vision model answers, with no install loop.
const path = require('path');
const { launch, sleep } = require('./lib');
const IMG = path.join(process.env.APPDATA, 'ai.buro.desktop', 'image', 'e2e-test.png');

(async () => {
  const app = await launch();
  try {
    const s = await app.invoke('get_settings');
    await app.invoke('update_settings', {
      settings: {
        ...s,
        onboardingCompleted: true,
        autoMode: false,
        chatModel: process.argv[2] || 'llama3.2:3b',
        internet: 'off',
        autoInstall: true,
      },
    });
    const conv = await app.invoke('create_conversation');
    const staged = await app.invoke('attach_files', { paths: [IMG] });
    // A Tauri channel is serialized as "__CHANNEL__:<callback id>".
    await app.evaluate(`(() => {
      const id = window.__TAURI_INTERNALS__.transformCallback(() => {});
      return window.__TAURI_INTERNALS__.invoke('send_message', {
        conversationId: ${JSON.stringify(conv.id)}, text: 'o que tem nesta imagem?', model: null,
        attachments: ${JSON.stringify(staged.map((a) => a.id))}, onEvent: '__CHANNEL__:' + id,
      });
    })()`);
    const t = Date.now();
    let msgs = [];
    for (let i = 0; i < 120; i++) {
      await sleep(1000);
      msgs = await app.invoke('get_messages', { id: conv.id });
      const last = msgs[msgs.length - 1];
      if (msgs.length >= 2 && last.role !== 'user' && last.status !== 'generating' && last.status !== 'streaming') {
        await sleep(6000); // a loop would add more notices here
        msgs = await app.invoke('get_messages', { id: conv.id });
        break;
      }
    }
    const notices = msgs.filter((m) => m.role === 'notice');
    console.log(`${Math.round((Date.now() - t) / 1000)}s, ${msgs.length} mensagens, ${notices.length} avisos`);
    for (const m of msgs.slice(1)) console.log(`[${m.role}/${m.status}] ${m.content.slice(0, 400)}`);
    const loop = notices.filter((m) => /Instalando/.test(m.content)).length > 0;
    console.log(loop ? 'FALHA: ofereceu instalar de novo' : 'OK: sem loop de instalação');
  } finally {
    app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
