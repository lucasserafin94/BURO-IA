// Context compaction in the real window. Usage:
//   node compact.js <llama3.2-3b|qwen3-8b> [contextWindow]
// A long conversation plants facts and decisions at the start, fills an 8k
// window until BURO compacts by itself, then asks about the start: the
// answers must still have them. Then "compacte a conversa" in the chat,
// "Compactar agora" in the panel, and "Desfazer".
const fs = require('fs');
const path = require('path');
const { launch, send, waitAnswer, sleep } = require('./lib');

const want = process.argv[2] || 'llama3.2-3b';
const window = Number(process.argv[3] || 8192);

const FACTS = [
  'Vou planejar com você a mudança do escritório da Lumen Arquitetura. Anote: o novo endereço é Rua das Acácias, 742, em Curitiba, e a mudança será no dia 14 de março.',
  'O orçamento total aprovado para a mudança é R$ 38.400,00 e a responsável pelo projeto é a Beatriz Okamoto.',
  'Decidimos contratar a transportadora Rápido Sul, e não a TransLar, porque a Rápido Sul tem seguro incluso no preço.',
  // Not "open this file": that is a task for the agent, not a fact.
  'Só para você saber, sem abrir nada: a planilha de inventário dos móveis se chama inventario-lumen.xlsx e quem cuida dela é o Rodrigo.',
  'Ainda falta escolher o fornecedor de internet do novo escritório. Me lembre disso mais tarde, não decidimos ainda.',
];

// Long messages with no numbers or names, so they only take room.
const TOPICS = [
  'a história do café e como ele chegou às cozinhas de tantos países',
  'como cuidar de plantas dentro de casa quando há pouca luz',
  'por que dormir bem ajuda a memória e o humor no dia seguinte',
  'como organizar uma estante de livros de um jeito bonito e prático',
  'o que torna uma caminhada no fim da tarde tão relaxante',
  'como preparar um pão caseiro simples sem máquina',
  'por que as pessoas gostam tanto de ouvir chuva para descansar',
  'como escolher um bom par de tênis para caminhar todos os dias',
  'o que observar ao montar uma pequena horta na varanda',
  'como deixar uma reunião de equipe mais curta e objetiva',
  'por que vale a pena aprender a cozinhar pratos do dia a dia',
  'como manter a calma em uma fila longa ou no trânsito parado',
  'o que faz um texto ser fácil de ler para qualquer pessoa',
  'como planejar um fim de semana tranquilo em casa',
];
const filler = (topic) =>
  `Só para registro, um texto que escrevi sobre ${topic}. Não precisa comentar. ` +
  Array.from(
    { length: 18 },
    (_, k) =>
      [
        `Muita gente pensa nisso sem perceber, e vale olhar com calma para cada detalhe do assunto.`,
        `Quando paramos para observar, descobrimos que pequenas escolhas mudam bastante o resultado final.`,
        `Também ajuda conversar com quem já passou por isso, porque a experiência dos outros encurta o caminho.`,
        `No começo parece trabalhoso, mas com o tempo vira um hábito leve e até prazeroso de manter.`,
        `O mais importante é não ter pressa e aceitar que cada pessoa encontra o próprio ritmo.`,
        `Algumas ideias funcionam melhor em casa, outras no trabalho, e não existe uma regra única.`,
        `Vale anotar o que deu certo e o que não deu, para repetir os acertos e evitar os erros.`,
        `Com paciência, o assunto deixa de ser um problema e passa a ser uma parte boa da rotina.`,
        `No fim, o que conta é o bem-estar de quem está envolvido e a vontade de continuar aprendendo.`,
      ][k % 9],
  ).join(' ') +
  ' Responda apenas: anotado.';

const QUESTIONS = [
  ['endereco', 'Qual é o novo endereço do escritório e em que dia é a mudança?', [/Ac[áa]cias/i, /742/, /14/]],
  ['orcamento', 'Qual é o orçamento aprovado e quem é a responsável pelo projeto?', [/38[.,]?400/, /Beatriz/i]],
  ['transportadora', 'Qual transportadora escolhemos e por quê?', [/R[áa]pido Sul/i, /seguro/i]],
  ['planilha', 'Como se chama a planilha de inventário e quem cuida dela?', [/inventario-lumen\.xlsx/i, /Rodrigo/i]],
  ['pendente', 'Ficou alguma decisão em aberto que eu pedi para você me lembrar?', [/internet/i]],
];

const messages = (app) =>
  app
    .evaluate(
      `JSON.stringify([...document.querySelectorAll('.msg')].map(m => ({ kind: [...m.classList].filter(c => c !== 'msg').join(' '), text: m.innerText.trim() })))`,
    )
    .then(JSON.parse);

const context = async (app, conversationId) => {
  const c = await app.invoke('get_conversation_context', { conversationId, model: null });
  const u = c.members[0];
  return {
    window: u.contextWindow,
    used: u.systemTokens + u.summaryTokens + u.messageTokens,
    summaryTokens: u.summaryTokens,
    uncompacted: u.uncompactedTokens,
    compacted: u.compaction ? u.compaction.messageCount : 0,
    automatic: u.compaction ? u.compaction.automatic : null,
    autoPaused: u.autoPaused,
    // The answers could come from the recent messages: the summary itself
    // must keep every planted fact.
    missingInSummary: u.compaction ? SUMMARY_FACTS.filter((re) => !re.test(u.compaction.summary)).map(String) : null,
  };
};
const SUMMARY_FACTS = [
  /Ac[áa]cias/i,
  /742/,
  /14 de mar/i,
  /38[.,]?400/,
  /Beatriz/,
  /R[áa]pido Sul/i,
  /seguro/i,
  /inventario-lumen\.xlsx/i,
  /Rodrigo/,
  /internet/i,
];

(async () => {
  const dataDir = process.env.BURO_E2E_DATA || 'C:\\t\\e2e\\compact';
  const app = await launch({ dataDir });
  const out = { model: want, window, steps: [] };
  const log = (step) => {
    out.steps.push(step);
    console.log(JSON.stringify(step).slice(0, 400));
  };
  try {
    const installed = await app.invoke('list_installed_models');
    const m = installed.find((x) => (x.name || x.model?.name || '').includes(want));
    if (!m) throw new Error(`modelo ${want} não instalado: ${installed.map((x) => x.name).join(', ')}`);
    const name = m.name || m.model.name;
    // A fresh data folder shows the onboarding, which saves its own copy of
    // the settings: apply ours after the reload too, and check them.
    const apply = async () => {
      const s = await app.invoke('get_settings');
      await app.invoke('update_settings', {
        settings: {
          ...s,
          onboardingCompleted: true,
          autoMode: false,
          chatModel: name,
          internet: 'off',
          agentPermissions: 'ask',
          contextWindow: window,
        },
      });
    };
    await apply();
    await app.evaluate('location.reload()').catch(() => {});
    await sleep(3000);
    await apply();
    await app.evaluate('location.reload()').catch(() => {});
    await sleep(3000);
    const now = await app.invoke('get_settings');
    log({
      step: 'ajustes',
      autoMode: now.autoMode,
      chatModel: now.chatModel,
      internet: now.internet,
      contextWindow: now.contextWindow,
    });
    if (now.autoMode || now.internet !== 'off' || now.chatModel !== name) throw new Error('ajustes não aplicados');
    await app.evaluate(
      `[...document.querySelectorAll('button')].find(b => /Nova conversa/.test(b.innerText))?.click()`,
    );
    await sleep(800);

    const t0 = Date.now();
    for (const f of FACTS) {
      await send(app, f);
      await sleep(600);
      const r = await waitAnswer(app);
      log({
        step: 'fato',
        ms: r.ms,
        answer: r.after
          .map((a) => a.text)
          .join(' | ')
          .slice(0, 160),
      });
    }
    // The newest conversation is this one (its own data folder).
    const cid = (await app.invoke('list_conversations', { query: null }))[0].id;
    log({ step: 'contexto-inicial', ...(await context(app, cid)) });

    // Fill the window until BURO compacts by itself.
    let auto = null;
    for (let i = 0; i < 40 && !auto; i++) {
      await send(app, filler(TOPICS[i % TOPICS.length]));
      await sleep(600);
      const r = await waitAnswer(app, { timeout: 600000 });
      const ctx = await context(app, cid);
      const line = r.after.find((a) => /Contexto compactado/.test(a.text));
      log({ step: `enchimento-${i + 1}`, ms: r.ms, ...ctx, line: line?.text.slice(0, 120) ?? null });
      if (line || ctx.compacted) auto = { turn: i + 1, line: line?.text ?? null, ...ctx };
    }
    log({ step: 'compactacao-automatica', ok: !!auto, ...auto });

    const summary = (await app.invoke('get_conversation_context', { conversationId: cid, model: null })).members[0]
      .compaction?.summary;
    out.summaryAuto = summary ?? null;

    const mid = await app.invoke('get_settings');
    if (mid.autoMode || mid.internet !== 'off') throw new Error('os ajustes mudaram no meio do teste');
    // Ask about the start of the conversation.
    let passed = 0;
    for (const [id, q, checks] of QUESTIONS) {
      await send(app, q);
      await sleep(600);
      const r = await waitAnswer(app);
      const text = r.after.map((a) => a.text).join('\n');
      const missing = checks.filter((re) => !re.test(text)).map(String);
      if (!missing.length) passed++;
      log({ step: `pergunta-${id}`, ok: !missing.length, missing, ms: r.ms, answer: text.slice(0, 300) });
    }
    out.recall = `${passed}/${QUESTIONS.length}`;

    // "Compacte a conversa" in the chat.
    await send(app, 'compacte a conversa');
    await sleep(600);
    const rc = await waitAnswer(app, { timeout: 600000 });
    log({
      step: 'chat-compacte',
      ok: rc.after.some((a) => /Contexto compactado/.test(a.text)),
      answer: rc.after
        .map((a) => a.text)
        .join(' | ')
        .slice(0, 200),
      ...(await context(app, cid)),
    });

    // "Desfazer" on the newest line, then the panel's "Compactar agora".
    const before = await context(app, cid);
    const undone = await app.evaluate(`(() => {
      const b = [...document.querySelectorAll('.compaction-line button')].filter(b => /^Desfazer$/.test(b.innerText.trim())).pop();
      if (!b) return false; b.click(); return true; })()`);
    await sleep(2500);
    const afterUndo = await context(app, cid);
    log({ step: 'desfazer', ok: undone && afterUndo.compacted < before.compacted, before, afterUndo });

    const clicked = await app.evaluate(`(() => {
      const b = [...document.querySelectorAll('button')].find(b => /Compactar agora/.test(b.innerText));
      if (!b || b.disabled) return false; b.click(); return true; })()`);
    let manual = null;
    for (let i = 0; i < 300 && clicked; i++) {
      await sleep(2000);
      const busy = await app.evaluate(
        `[...document.querySelectorAll('button')].some(b => /Compactando…/.test(b.innerText))`,
      );
      if (!busy) {
        manual = await context(app, cid);
        break;
      }
    }
    log({ step: 'botao-compactar-agora', ok: !!manual && manual.compacted > afterUndo.compacted, clicked, ...manual });

    // The same questions after the manual compaction (it folds the first one in).
    let again = 0;
    for (const [id, q, checks] of QUESTIONS) {
      await send(app, q);
      await sleep(600);
      const r = await waitAnswer(app);
      const text = r.after.map((a) => a.text).join('\n');
      const ok = checks.every((re) => re.test(text));
      if (ok) again++;
      log({ step: `depois-do-botao-${id}`, ok, answer: text.slice(0, 300) });
    }
    out.recallAfterButton = `${again}/${QUESTIONS.length}`;

    out.totalMs = Date.now() - t0;
    const last = await app.invoke('get_conversation_context', { conversationId: cid, model: null });
    out.summaryFinal = last.members[0].compaction?.summary ?? null;
    out.messages = await messages(app);
  } catch (e) {
    out.error = String(e && e.stack ? e.stack : e);
    console.error(out.error);
  } finally {
    const file = path.join(require('os').tmpdir(), `result-compact-${want}.json`);
    fs.writeFileSync(file, JSON.stringify(out, null, 2));
    console.log('resultado:', file, 'lembrou:', out.recall, 'depois do botão:', out.recallAfterButton);
    app.close();
  }
})();
