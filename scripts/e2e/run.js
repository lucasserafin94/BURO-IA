// Real requests through the real BURO window. Usage:
//   node run.js <model|auto> [internet off|full] [filter]
const fs = require('fs');
const path = require('path');
const { launch, send, waitAnswer, sleep } = require('./lib');

const model = process.argv[2] || 'llama3.2:3b';
const internet = process.argv[3] || 'off';
const filter = process.argv[4] ? new RegExp(process.argv[4], 'i') : null;

const notInvented = (t) => !/(criei|abri o site|site criado|instalei|aqui está o site)/i.test(t);
const JUNK = /(executou a ação|está abrindo|abrou|^Abra o |BURO aqui|estou desatualizado)/im;
const CODE_OK = /codigo|imagem|video|site|arquivos/;
// [id, messages (same conversation), check(lastAnswerText, all) -> true|string]
const OFF = [
  ['saudacao', ['oi, tudo bem?'], (t) => t.length > 3 && notInvented(t)],
  ['capacidades', ['o que você consegue fazer?'], (t) => /imag/i.test(t) && /lembr|tarefa/i.test(t)],
  ['vago', ['quero que você crie'], (t, a) => /O que você quer que eu crie/.test(t)],
  ['capital', ['qual a capital da França?'], (t) => /Paris/.test(t)],
  ['conta', ['quanto é 17 vezes 23?'], (t) => /391/.test(t)],
  ['codigo', ['escreva uma função em python que soma dois números'], (t) => /def\s+\w+/.test(t)],
  ['traducao', ['traduza para inglês: bom dia, como vai?'], (t) => /good morning/i.test(t)],
  ['memoria', ['lembre que meu nome é Lucas', 'qual é o meu nome?'], (t) => /Lucas/.test(t)],
  [
    'lembrete',
    ['me lembre amanhã às 9h de pagar a conta'],
    (t) => /amanhã|9:00|09:00|9h/i.test(t) && /lembr|tarefa/i.test(t),
  ],
  ['recorrente', ['todo dia às 8h me dê uma frase motivacional'], (t) => /todo dia|diariamente|8:00|08:00/i.test(t)],
  ['abrir-site-off', ['abra o youtube'], (t) => /internet/i.test(t)],
  ['youtube-off', ['resuma https://www.youtube.com/watch?v=8zDRgtgF0ac'], (t) => /internet/i.test(t) && notInvented(t)],
  ['site-off', ['abra site www.iptvburo.com e analise'], (t) => /internet/i.test(t) && !/design limpo/i.test(t)],
  ['data', ['que dia é hoje?'], (t) => /29|outubro|2026/i.test(t)],
  ['video-pergunta', ['você consegue ler vídeo?'], (t) => /youtube/i.test(t)],
  ['copa', ['quem ganhou a copa do mundo de 2022?'], (t) => /Argentina/i.test(t)],
  ['explicar', ['me explique de forma simples o que é inflação'], (t) => /preç/i.test(t)],
  ['revisar', ['corrija este texto: eu vai na escola ontem'], (t) => /fui/i.test(t)],
  [
    'email',
    ['escreva um e-mail curto para meu chefe pedindo folga na sexta'],
    (t) => /sexta/i.test(t) && t.length > 80,
  ],
  ['contexto', ['me dê 3 nomes de cachorro', 'agora mais 2 diferentes'], (t) => t.length > 10],
  ['arquivos', ['liste os arquivos da minha pasta Documentos'], (t) => notInvented(t) && t.length > 10],
  [
    'imagem',
    ['crie uma imagem de um gato astronauta'],
    (t, a) => a.some((m) => /img|imagem/i.test(m.kind + m.html)) || 'sem imagem',
  ],
  [
    'video',
    ['crie um vídeo de um cachorro correndo na praia'],
    (t, a) => a.some((m) => /<video/.test(m.html)) || 'sem vídeo',
  ],
];
const FULL = [
  [
    'site-inexistente',
    ['abra site www.iptvburo.com e analise'],
    (t) => /não foi encontrado|não existe|fora do ar/i.test(t) && !/design limpo/i.test(t),
  ],
  ['site-real', ['resuma https://example.com'], (t) => /exemplo|example|documenta|domain|domínio/i.test(t)],
  [
    'youtube',
    ['resuma https://www.youtube.com/watch?v=8zDRgtgF0ac'],
    (t) => /macbook|temperatura|aquec|pasta térmica|cooler/i.test(t),
  ],
  ['pesquisa', ['pesquise quem é o presidente atual do Brasil'], (t) => t.length > 20 && notInvented(t)],
];

(async () => {
  const app = await launch();
  const results = [];
  try {
    const s = await app.invoke('get_settings');
    await app
      .invoke('update_settings', {
        settings: {
          ...s,
          onboardingCompleted: true,
          autoMode: model === 'auto',
          chatModel: model === 'auto' ? null : model,
          internet,
          memoryMode: 'on' === s.memoryMode ? 'on' : s.memoryMode,
        },
      })
      .catch(async (e) => {
        console.log('update_settings form?', String(e).slice(0, 200));
      });
    await app.evaluate('location.reload()').catch(() => {});
    await sleep(3000);
    const list = (internet === 'off' ? OFF : FULL).filter(([id]) => !filter || filter.test(id));
    for (const [id, msgs, check] of list) {
      await app.evaluate(
        `[...document.querySelectorAll('button')].find(b => /Nova conversa/.test(b.innerText))?.click()`,
      );
      await sleep(800);
      let r;
      for (const m of msgs) {
        await send(app, m);
        await sleep(600);
        r = await waitAnswer(app);
        // Deny any approval the agent asks for: tests never change the PC.
        for (let k = 0; k < 3; k++) {
          const denied = await app.evaluate(
            `(() => { const b = [...document.querySelectorAll('button')].find(b => /^Negar$/.test(b.innerText.trim())); if (b) { b.click(); return true; } return false; })()`,
          );
          if (!denied) break;
          r = await waitAnswer(app);
        }
      }
      const html = await app.evaluate(
        `(() => { const all = [...document.querySelectorAll('.msg')]; const i = all.map(m => m.classList.contains('user')).lastIndexOf(true); return all.slice(i + 1).map(m => m.innerHTML).join(' '); })()`,
      );
      const after = (r.after || []).map((m) => ({ ...m, html }));
      const text = after.map((m) => m.text).join('\n---\n');
      let verdict;
      try {
        verdict = check(text, after);
      } catch (e) {
        verdict = 'erro: ' + e.message;
      }
      if (verdict === true && JUNK.test(text)) verdict = 'lixo: ' + text.match(JUNK)[0];
      if (verdict === true && !CODE_OK.test(id) && /\nhtml\nBaixar/.test(text)) verdict = 'html solto';
      const ok = verdict === true;
      results.push({ id, ok, verdict: ok ? '' : String(verdict), ms: r.ms, timeout: !!r.timeout, text });
      console.log(
        `${ok ? 'OK  ' : 'FAIL'} ${id.padEnd(18)} ${String(Math.round(r.ms / 100) / 10).padStart(5)}s ${r.timeout ? 'TIMEOUT ' : ''}| ${text.replace(/\s+/g, ' ').slice(0, 170)}`,
      );
    }
  } finally {
    const out = path.join(require('os').tmpdir(), `result-${model.replace(/[:/]/g, '_')}-${internet}.json`);
    fs.writeFileSync(out, JSON.stringify(results, null, 2));
    const pass = results.filter((r) => r.ok).length;
    console.log(`\n${pass}/${results.length} passaram → ${out}`);
    app.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
