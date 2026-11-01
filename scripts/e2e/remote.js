// BURO Remote end to end: real relay, real BURO window, a "phone" running
// the same @buro/remote-client as the mobile app.
//   1. pairs with the QR link + 6-digit code confirmed on the computer;
//   2. sends "olá" and checks the answer streams from the local model;
//   3. asks the agent for a PC action and checks the approval card reaches
//      the phone (denied, signed: the test never changes the PC);
//   4. reconnects as a paired phone and resumes by seq;
//   5. revokes the phone on the computer.
// Usage: node scripts/e2e/remote.js
// Needs: the debug or release build (BURO_E2E_EXE), the relay build
// (BURO_RELAY_EXE). Installs Qwen3 4B in its own data folder on first run.
const fs = require('fs');
const path = require('path');
const { spawn, execSync } = require('child_process');
const { launch, sleep } = require('./lib');

const ROOT = process.env.BURO_E2E_DIR || path.join(require('os').tmpdir(), 'buro-e2e');
const dataDir = path.join(ROOT, 'remote');
const TARGET = path.join(process.env.LOCALAPPDATA, 'buro-target-llama', 'debug');
const RELAY = process.env.BURO_RELAY_EXE || path.join(TARGET, 'buro-relay.exe');
const RELAY_PORT = 8799;
const MODEL_REF = 'llamacpp:qwen3-4b/q4_k_m';
/** Steps to skip, e.g. BURO_E2E_SKIP=agent,reminder,image (heavy GPU steps). */
const SKIP = new Set((process.env.BURO_E2E_SKIP ?? '').split(',').filter(Boolean));

const step = (s) => console.log(`\n== ${s}`);
/** Set once the first phone exists, to explain failures. */
let diag = () => '';
const check = (ok, what) => {
  console.log(`${ok ? 'OK  ' : 'FAIL'} ${what}`);
  if (!ok) {
    process.exitCode = 1;
    console.log(`     ${diag()}`);
  }
  return ok;
};

async function bundlePhone() {
  const out = path.join(ROOT, 'phone.mjs');
  execSync(
    `npx esbuild ${JSON.stringify(path.join(__dirname, 'phone.ts'))} --bundle --platform=node --format=esm --outfile=${JSON.stringify(out)} --log-level=warning`,
    { cwd: path.join(__dirname, '..', '..'), stdio: 'inherit' },
  );
  return import('file://' + out.replace(/\\/g, '/'));
}

async function ensureModel(app) {
  const installed = await app.invoke('list_installed_models');
  if (installed.some((m) => /qwen3-4b|Qwen3-4B/i.test(m.name ?? JSON.stringify(m)))) return;
  console.log('installing Qwen3 4B (one time)…');
  await app.invoke('start_model_download', { modelRef: MODEL_REF, modelId: 'qwen3-4b' });
  const started = Date.now();
  for (;;) {
    await sleep(3000);
    const d = (await app.invoke('list_downloads')).find((x) => x.modelRef === MODEL_REF);
    if (!d) continue;
    if (d.status === 'completed') break;
    if (d.status === 'failed' || d.status === 'cancelled') throw new Error(`download ${d.status}: ${d.error}`);
    if (Date.now() - started > 60 * 60 * 1000) throw new Error('download timeout');
    process.stdout.write(`\r  ${d.phase} ${Math.round((100 * d.completedBytes) / (d.totalBytes || 1))}%   `);
  }
  console.log('\n  installed');
}

(async () => {
  fs.mkdirSync(dataDir, { recursive: true });
  const { phone } = await bundlePhone();

  step('relay');
  const relay = spawn(RELAY, [], {
    env: { ...process.env, BURO_RELAY_ADDR: `127.0.0.1:${RELAY_PORT}` },
    stdio: 'ignore',
  });
  await sleep(800);
  const health = await (await fetch(`http://127.0.0.1:${RELAY_PORT}/health`)).text();
  check(health.startsWith('ok'), `relay up (${health})`);

  const app = await launch({ dataDir, env: { BURO_E2E_EXE: process.env.BURO_E2E_EXE } });
  let p1;
  try {
    const s = await app.invoke('get_settings');
    await app.invoke('update_settings', {
      settings: { ...s, onboardingCompleted: true, autoMode: true, internet: 'off' },
    });
    await ensureModel(app);

    step('pairing');
    let st = await app.invoke('remote_configure', { enabled: true, relayUrl: `ws://127.0.0.1:${RELAY_PORT}` });
    for (let i = 0; i < 20 && !st.connected; i++) {
      await sleep(500);
      st = await app.invoke('remote_status');
    }
    check(st.connected, 'computer connected to the relay (outbound)');
    st = await app.invoke('remote_start_pairing');
    check(st.pairing && st.pairing.qr.length > 20, `QR shown (${st.pairing?.qr.length} modules)`);
    const link = st.pairing.link;

    p1 = phone(link, { pair: true, name: 'iPhone de teste' });
    diag = () => {
      const last = p1.events.slice(-3).map((e) => `${e.env.type}@${new Date(e.at).toISOString().slice(11, 19)}`);
      const states = p1.states
        .slice(-4)
        .map((x) => x.kind)
        .join('>');
      return `phone: ${p1.client.current.kind}, states ${states}, ${p1.events.length} events, last ${last.join(' ')}`;
    };
    p1.client.start();
    const waiting = await p1.waitState('waiting_confirmation');
    for (let i = 0; i < 10 && !st.pending; i++) {
      await sleep(300);
      st = await app.invoke('remote_status');
    }
    check(st.pending?.sas === waiting.sas, `same 6-digit code on both screens (${waiting.sas})`);
    // A second phone can't reuse the one-time token.
    const intruder = phone(link, { pair: true, name: 'intruso' });
    intruder.client.start();
    const denied = await intruder.waitState('failed').catch(() => null);
    check(denied?.code === 'unauthorized', 'reused QR token is refused');
    intruder.client.close();

    await app.invoke('remote_confirm_pairing', { accept: true });
    const connected = await p1.waitState('connected');
    check(!!connected.host?.hostName, `phone connected to "${connected.host?.hostName}"`);
    st = await app.invoke('remote_status');
    check(
      st.devices.some((d) => d.deviceId === p1.identity.id && d.online),
      'computer lists the phone as online',
    );

    step('chat "olá" from the phone');
    const t0 = Date.now();
    p1.client.send({
      type: 'TurnRequest',
      payload: { clientTurnId: `ct-${t0}`, text: 'olá', attachments: [] },
    });
    const accepted = await p1.waitEvent((e) => e.type === 'TurnAccepted');
    const cid = accepted.payload.conversationId;
    const fin = await p1.waitEvent(
      (e) => (e.type === 'TurnCompleted' && e.payload.message.role === 'assistant') || e.type === 'TurnFailed',
      10 * 60 * 1000,
    );
    const deltas = p1.events.filter((e) => e.env.type === 'MessageDelta' && e.env.conversationId === cid);
    const firstDelta = deltas[0]?.at;
    const spread = deltas.length ? deltas[deltas.length - 1].at - firstDelta : 0;
    check(
      fin.type === 'TurnCompleted',
      `answer: "${(fin.payload.message?.content ?? fin.payload.error).slice(0, 120)}"`,
    );
    check(
      deltas.length > 3 && spread > 100,
      `streamed in ${deltas.length} pieces over ${spread} ms (first after ${firstDelta - t0} ms)`,
    );
    const seqs = p1.events.filter((e) => e.env.conversationId === cid && e.env.seq).map((e) => e.env.seq);
    check(
      seqs.every((s, i) => i === 0 || s > seqs[i - 1]),
      `events numbered in order (seq ${seqs[0]}…${seqs[seqs.length - 1]})`,
    );
    // Duplicate request after a "reconnect" must not run twice.
    p1.client.send({ type: 'TurnRequest', payload: { clientTurnId: `ct-${t0}`, text: 'olá', attachments: [] } });
    const dup = await p1.waitEvent((e) => e.type === 'TurnAccepted');
    check(dup.payload.duplicate === true, 'repeated clientTurnId is not executed again');
    const desktopSees = await app.evaluate(`JSON.stringify(document.body.innerText.length)`);
    check(Number(desktopSees) > 0, 'desktop window still responsive');

    if (!SKIP.has('agent')) {
      step('agent action asks for approval on the phone');
      p1.client.send({
        type: 'TurnRequest',
        payload: {
          clientTurnId: `ct-${Date.now()}`,
          text: 'rode o comando ipconfig',
          attachments: [],
        },
      });
      const ag = await p1.waitEvent((e) => e.type === 'TurnAccepted');
      const approval = await p1
        .waitEvent(
          (e) =>
            e.type === 'ApprovalRequired' || (e.type === 'TurnCompleted' && e.payload.message.role === 'assistant'),
          10 * 60 * 1000,
        )
        .catch(() => null);
      const tools = p1.events.filter((e) => e.env.type === 'ToolStarted').map((e) => e.env.payload.summary);
      if (
        check(
          approval?.type === 'ApprovalRequired',
          `approval card on the phone: ${approval?.payload.summary ?? approval?.payload.message?.content?.slice(0, 120)}`,
        )
      ) {
        console.log(
          `     risk ${approval.payload.risk}, target ${approval.payload.target}, tools: ${tools.join(' | ')}`,
        );
        // A forged signature is rejected; the real one is accepted.
        p1.client.send({
          type: 'ApprovalResponse',
          payload: {
            approvalId: approval.payload.approvalId,
            nonce: approval.payload.nonce,
            decision: 'allow',
            signature: 'AAAA',
            userVerified: true,
          },
        });
        const bad = await p1.waitEvent((e) => e.type === 'Error');
        check(bad.payload.code === 'approval_invalid', 'unsigned approval rejected');
        if (approval.payload.risk === 'DESTRUCTIVE' || approval.payload.risk === 'PRIVILEGED') {
          p1.client.answerApproval(approval.payload.approvalId, approval.payload.nonce, true, false);
          const noFaceId = await p1.waitEvent((e) => e.type === 'Error');
          check(noFaceId.payload.code === 'verification_required', 'risky "allow" without Face ID is refused');
        }
        p1.client.answerApproval(approval.payload.approvalId, approval.payload.nonce, false, false);
        const resolved = await p1.waitEvent((e) => e.type === 'ApprovalResolved');
        check(resolved.payload.allowed === false, 'signed "deny" reached the agent');
        const done = await p1.waitEvent(
          (e) => (e.type === 'TurnCompleted' && e.payload.message.role === 'assistant') || e.type === 'TurnFailed',
          5 * 60 * 1000,
        );
        console.log(`     final: ${(done.payload.message?.content ?? done.payload.error ?? '').slice(0, 160)}`);
      }
      const desktop = path.join(process.env.USERPROFILE, 'Desktop', 'BURO-teste-remoto');
      check(!fs.existsSync(desktop), 'nothing was created on the PC');
      void ag;
    }
    if (!SKIP.has('reminder')) {
      step('reminder fired by the scheduler reaches the phone');
      p1.client.send({
        type: 'TurnRequest',
        payload: {
          clientTurnId: `ct-${Date.now()}`,
          conversationId: cid,
          text: 'daqui a 1 minuto me lembre de beber água',
          attachments: [],
        },
      });
      const created = await p1.waitEvent((e) => e.type === 'TurnCompleted' && e.conversationId === cid, 60000);
      console.log(`     ${created.payload.message.content.slice(0, 120)}`);
      const fired = await p1
        .waitEvent((e) => e.type === 'TurnCompleted' && /Lembrete/.test(e.payload.message.content), 150000)
        .catch(() => null);
      check(!!fired, `reminder arrived: ${fired?.payload.message.content.slice(0, 80)}`);
    }
    if (!SKIP.has('image') && fs.existsSync(path.join(dataDir, 'image', 'models', 'z-image-turbo'))) {
      step('generated image travels to the phone');
      p1.client.send({
        type: 'TurnRequest',
        payload: {
          clientTurnId: `ct-${Date.now()}`,
          conversationId: cid,
          text: 'crie uma imagem de um gato astronauta',
          attachments: [],
        },
      });
      const asset = await p1
        .waitEvent((e) => e.type === 'AssetCreated' || e.type === 'TurnFailed', 10 * 60 * 1000)
        .catch(() => null);
      if (check(asset?.type === 'AssetCreated', `AssetCreated ${asset?.payload.name} (${asset?.payload.size} bytes)`)) {
        const parts = [];
        let offset = 0;
        for (;;) {
          p1.client.send({ type: 'GetAsset', payload: { assetId: asset.payload.assetId, offset, length: 256 * 1024 } });
          const c = await p1.waitEvent((e) => e.type === 'AssetChunk' || e.type === 'Error');
          if (c.type !== 'AssetChunk') throw new Error(c.payload.message);
          const b = Buffer.from(c.payload.data, 'base64');
          parts.push(b);
          offset += b.length;
          if (c.payload.last) break;
        }
        const img = Buffer.concat(parts);
        const png = img.subarray(1, 4).toString() === 'PNG';
        check(
          img.length === asset.payload.size && png,
          `image downloaded in ${parts.length} chunks, ${img.length} bytes, PNG`,
        );
        fs.writeFileSync(path.join(ROOT, 'remote-image.png'), img);
      }
    } else {
      console.log('(image skipped: BURO_E2E_SKIP or no image model in the test data folder)');
    }

    step("the computer's functions from the phone, under permissions");
    let callN = 0;
    const call = async (method, args = {}, userVerified = false) => {
      const callId = `call-${++callN}`;
      p1.client.send({ type: 'Call', payload: { callId, method, args, userVerified } });
      const r = await p1.waitEvent((e) => e.type === 'CallResult' && e.payload.callId === callId, 120000);
      return r.payload;
    };
    const perms = await call('getPermissions');
    check(
      perms.ok && perms.result.scopes.every((s) => s.allowed),
      `permissions: ${perms.result.scopes.length} groups allowed`,
    );
    const tasks = await call('listTasks');
    check(
      tasks.ok && tasks.result.some((t) => /beber água/.test(t.title + t.body)),
      `listTasks sees the reminder (${tasks.result.length})`,
    );
    const wide = await call('updateSettings', { internet: 'full' });
    check(wide.code === 'verification_required', 'turning the internet on without biometrics is refused');
    const on = await call('updateSettings', { internet: 'full' }, true);
    check(on.ok && on.result.internet === 'full', 'with biometrics the internet turns on (Total)');
    const off = await call('updateSettings', { internet: 'off' });
    check(off.ok && off.result.internet === 'off', 'turning it off needs no biometrics');
    const theme = await call('updateSettings', { theme: 'dark' });
    check(!theme.ok && theme.code === 'invalid', 'settings outside the allowed list are refused');
    const agentAll = await call('updateSettings', { agentPermissions: 'allowAll' });
    check(agentAll.code === 'verification_required', 'letting the agent act without asking needs biometrics');
    const agentAsk = await call('updateSettings', { agentPermissions: 'ask' });
    check(agentAsk.ok && agentAsk.result.agentPermissions === 'ask', 'back to "ask" needs no biometrics');
    await app.invoke('remote_set_device_scope', { deviceId: p1.identity.id, scope: 'memory', allowed: false });
    const blocked = await call('listMemories');
    check(blocked.code === 'permission_denied', 'memory blocked on the computer → permission_denied');
    await app.invoke('remote_set_device_scope', { deviceId: p1.identity.id, scope: 'memory', allowed: true });
    const mem = await call('addMemory', { content: 'O teste remoto gosta de café' });
    check(mem.ok, 'memory allowed again → addMemory works');
    const models = await call('listInstalledModels');
    check(
      models.ok && models.result.length > 0,
      `listInstalledModels: ${models.result.map((m) => m.displayName).join(', ')}`,
    );

    step('every panel and setting of the computer, from the phone');
    const answerId = fin.payload.message?.id;
    if (answerId) {
      const spoken = await call('speakMessage', { conversationId: cid, messageId: answerId });
      check(
        spoken.ok && typeof spoken.result === 'string',
        `'Ouvir' with the computer's natural voice: ${spoken.ok ? 'WAV ready' : spoken.error}`,
      );
    }
    const ctx = await call('getContextUsage', { conversationId: cid });
    check(
      ctx.ok && ctx.result.contextWindow > 0,
      `context: ${ctx.result?.messageTokens} tokens of ${ctx.result?.contextWindow}`,
    );
    const outs = await call('listOutputs', {});
    check(outs.ok && Array.isArray(outs.result), `outputs: ${outs.result?.length} files`);
    const exp = await call('exportConversation', { id: cid, format: 'markdown' });
    check(exp.ok && exp.result.text.includes('olá'), `export as Markdown (${exp.result?.text.length} chars)`);
    const hw = await call('getHardwareProfile');
    check(
      hw.ok && hw.result.profile.gpus.length > 0,
      `hardware: ${hw.result?.profile.gpus.map((g) => g.model).join(', ')}`,
    );
    const rt = await call('getRuntimeStatus');
    check(rt.ok && rt.result.some((r) => r.kind === 'llamaCpp' && r.installed), 'engines: llama.cpp installed');
    const memSt = await call('getMemoryStatus');
    check(
      memSt.ok && memSt.result.vramTotal > 0,
      `GPU/RAM status: ${Math.round(memSt.result?.vramTotal / 1024 ** 3)} GB VRAM`,
    );
    const audit = await call('listAuditLog', { limit: 20 });
    check(audit.ok && audit.result.some((a) => a.actor === 'remote'), "audit log lists the phone's actions");
    const frame = await call('browserFrame');
    check(frame.ok, `browser panel answers (${frame.result ? 'open' : 'closed'})`);
    const skillName = `Teste remoto ${Date.now()}`;
    const saved = await call('saveCustomSkill', {
      skill: {
        id: '',
        name: skillName,
        description: 'criada pelo teste',
        instructions: 'Responda curto.',
        triggers: ['teste remoto'],
      },
    });
    const mine = saved.ok ? saved.result.find((s) => s.name === skillName) : null;
    check(!!mine, 'custom skill created from the phone');
    if (mine) {
      const del = await call('deleteCustomSkill', { id: mine.id });
      check(del.ok && !del.result.some((s) => s.id === mine.id), 'custom skill deleted from the phone');
    }
    const ren = await call('renameConversation', { id: cid, title: 'Conversa do teste remoto' });
    check(ren.ok, 'conversation renamed from the phone');
    const delConv = await call('deleteConversation', { id: cid });
    check(delConv.code === 'verification_required', 'deleting a conversation needs biometrics');
    await app.invoke('remote_set_device_scope', { deviceId: p1.identity.id, scope: 'browser', allowed: false });
    const noBrowser = await call('browserFrame');
    check(noBrowser.code === 'permission_denied', 'browser blocked on the computer → permission_denied');
    await app.invoke('remote_set_device_scope', { deviceId: p1.identity.id, scope: 'browser', allowed: true });

    step('"Quer que eu mude agora?" card from the phone');
    p1.client.send({
      type: 'TurnRequest',
      payload: {
        clientTurnId: `ct-${Date.now()}`,
        conversationId: cid,
        text: 'ative a internet pra mim',
        attachments: [],
      },
    });
    const card = await p1.waitEvent(
      (e) => e.type === 'TurnCompleted' && e.conversationId === cid && e.payload.message.meta?.type === 'appAction',
      60000,
    );
    const patch = card.payload.message.meta.patch;
    check(!!patch?.internet, `card offers ${JSON.stringify(patch)} ("${card.payload.message.meta.label}")`);
    const noBio = await call('updateSettings', patch);
    check(noBio.code === 'verification_required', 'applying it without biometrics is refused');
    const withBio = await call('updateSettings', patch, true);
    check(withBio.ok && withBio.result.internet === patch.internet, 'with biometrics the card applies');
    await call('updateSettings', { internet: 'off' });

    if (!SKIP.has('voice-answer')) {
      step('answer in a natural voice reaches the phone');
      p1.client.send({
        type: 'TurnRequest',
        payload: {
          clientTurnId: `ct-${Date.now()}`,
          conversationId: cid,
          text: 'me mande um áudio dizendo bom dia',
          attachments: [],
        },
      });
      const first = await p1
        .waitEvent(
          (e) =>
            e.type === 'TurnCompleted' &&
            e.conversationId === cid &&
            ['audio', 'installRequired'].includes(e.payload.message.meta?.type),
          5 * 60 * 1000,
        )
        .catch(() => null);
      let audioEv = first?.payload.message.meta?.type === 'audio' ? first : null;
      if (first?.payload.message.meta?.type === 'installRequired') {
        // First time: install the voice the way the phone's card does, then the request resumes by itself.
        const recs = await call('getRecommendations', { capability: first.payload.message.meta.capability });
        const ref = recs.result?.top?.recommendation.installRef;
        console.log(`     installing ${recs.result?.top?.recommendation.modelName} (${ref})`);
        if (ref) await call('startModelDownload', { modelRef: ref, modelId: recs.result.top.descriptor.id });
        audioEv = await p1
          .waitEvent(
            (e) => e.type === 'TurnCompleted' && e.conversationId === cid && e.payload.message.meta?.type === 'audio',
            15 * 60 * 1000,
          )
          .catch(() => null);
      }
      if (
        check(!!audioEv, `audio answer arrived (${audioEv?.payload.message.content ?? first?.payload.message.content})`)
      ) {
        const assetId = audioEv.payload.message.meta.assetId;
        const parts = [];
        let offset = 0;
        for (;;) {
          p1.client.send({ type: 'GetAsset', payload: { assetId, offset, length: 256 * 1024 } });
          const c = await p1.waitEvent((e) => e.type === 'AssetChunk' || e.type === 'Error');
          if (c.type !== 'AssetChunk') throw new Error(c.payload.message);
          const b = Buffer.from(c.payload.data, 'base64');
          parts.push(b);
          offset += b.length;
          if (c.payload.last) break;
        }
        const wav = Buffer.concat(parts);
        check(
          wav.subarray(0, 4).toString() === 'RIFF' && wav.length > 10000,
          `WAV downloaded to the phone (${wav.length} bytes)`,
        );
        fs.writeFileSync(path.join(ROOT, 'remote-voice.wav'), wav);
      }
    }

    step('files and voice from the phone');
    let upN = 0;
    const upload = (bytes, name, kind) => {
      const uploadId = `up-${++upN}-${Date.now()}`;
      for (let offset = 0; offset < bytes.length || offset === 0; offset += 256 * 1024) {
        const chunk = bytes.subarray(offset, offset + 256 * 1024);
        const last = offset + 256 * 1024 >= bytes.length;
        p1.client.send({
          type: 'UploadChunk',
          payload: { uploadId, name, kind, totalSize: bytes.length, offset, data: chunk.toString('base64'), last },
        });
        if (last) break;
      }
      return { uploadId, name, kind, size: bytes.length };
    };
    const note = Buffer.from('Lista de compras: abacate, pão de queijo e café.\n');
    const ref = upload(note, 'compras.txt', 'text');
    p1.client.send({
      type: 'TurnRequest',
      payload: {
        clientTurnId: `ct-${Date.now()}`,
        conversationId: cid,
        text: 'Quais itens estão no arquivo que eu anexei?',
        attachments: [ref],
      },
    });
    const fileAns = await p1.waitEvent(
      (e) =>
        // Only this conversation: a request resumed elsewhere must not count.
        (e.conversationId === cid && e.type === 'TurnCompleted' && e.payload.message.role === 'assistant') ||
        (e.conversationId === cid && e.type === 'TurnFailed') ||
        e.type === 'Error',
      5 * 60 * 1000,
    );
    const fileText = (
      fileAns.payload.message?.content ??
      fileAns.payload.error ??
      fileAns.payload.message ??
      ''
    ).replace(/<think>[\s\S]*?<\/think>/g, '');
    check(/abacate/i.test(fileText), `answer reads the attached file: "${fileText.trim().slice(0, 100)}"`);
    const voicePath = path.join(require('os').tmpdir(), 'buro-voice-test.wav');
    if (fs.existsSync(voicePath)) {
      const v = upload(fs.readFileSync(voicePath), 'voz.wav', 'audio');
      const tr = await call('transcribeUpload', { uploadId: v.uploadId });
      check(
        tr.ok && tr.result.text.trim().length > 3,
        `voice message transcribed on the computer: "${tr.ok ? tr.result.text.trim().slice(0, 80) : tr.error}"`,
      );
    }

    step('reconnect as a paired phone and resume');
    p1.client.close();
    const lastSeq = Math.max(...seqs);
    const p2 = phone(link, { pair: false, identity: p1.identity });
    p2.client.start();
    await p2.waitState('connected');
    check(true, 'paired phone reconnects without the QR');
    p2.client.send({ type: 'Resume', payload: { conversationId: cid, afterSeq: lastSeq - 2 } });
    const resumed = await p2.waitEvent((e) => e.seq === lastSeq);
    check(resumed.seq === lastSeq, `Resume{afterSeq:${lastSeq - 2}} replays up to seq ${lastSeq}`);
    p2.client.send({ type: 'GetMessages', payload: { conversationId: cid } });
    const msgs = await p2.waitEvent((e) => e.type === 'Messages');
    check(
      msgs.payload.items.some((m) => m.role === 'assistant'),
      `GetMessages: ${msgs.payload.items.length} messages`,
    );

    step('revoke');
    await app.invoke('remote_revoke_device', { deviceId: p2.identity.id });
    const gone = await p2.waitState('failed').catch(() => p2.client.current);
    check(gone.kind === 'failed' && gone.code === 'unauthorized', `revoked phone is cut off (${gone.kind})`);
    p2.client.close();
  } catch (e) {
    check(false, String(e?.stack ?? e));
  } finally {
    p1?.client.close();
    app.close();
    relay.kill();
  }
  await sleep(500);
  process.exit(process.exitCode ?? 0);
})();
