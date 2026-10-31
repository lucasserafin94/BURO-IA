# BURO Mobile + Remote — proposta de arquitetura

Status: **aprovada; M1–M7 e M9 implementados, mais as funções do PC no celular com permissões por aparelho** (2026-10-31). O que funciona e o que foi testado está em
`docs/STATUS.md` → "App no celular". Diferenças em relação ao texto abaixo: o host remoto ficou em
`apps/desktop/src-tauri/src/remote/` (precisa do `AppState`), não num crate `remote-host`; o
cliente do celular é o pacote `packages/remote-client`; não há `packages/design-tokens` (o app usa a
mesma paleta em `apps/mobile/src/lib/theme.ts`); o prazo das aprovações é o do agente (10 min).

## 1. Princípio

- **BURO Desktop = Host.** Ele é a única fonte de verdade das conversas e o único lugar onde
  há inferência, runtimes, downloads, ferramentas, permissões e AssetStore.
- **BURO Mobile = Remote Client.** Ele não tem lógica de IA: envia intenções e recebe
  eventos.
- **BURO Relay** só faz roteamento. Ele enxerga envelopes criptografados e um mínimo de
  metadata, e não guarda conversas.

## 2. O que já existe e é reaproveitado (sem reescrever)

| Hoje no Desktop | Uso no remoto |
|---|---|
| `commands::chat::orchestrate(app, state, conv, user_message, model, emit)` | É exatamente o ponto de entrada de um turno remoto. O `emit` hoje vai para um `Channel` ou para o evento global; o remoto adiciona um terceiro destino |
| `ChatEvent` (`Started/Delta/Notice/Progress/Finished/Failed`) | É mapeado para os eventos do protocolo remoto |
| `PendingExecution` + `resume::worker` | "Instalar no computador e continuar" funciona igual pelo celular |
| `DownloadManager` + evento `buro://download` | Progresso real (12% → 100%) repassado ao celular |
| `Store` (SQLite) | Ganha uma tabela de eventos com sequência, para retomada |
| `PermissionsEngine` | Continua a autoridade. O celular só responde pedidos |
| `audit_log` | Registra pairing, conexões, turnos remotos e aprovações |

**Mudança mínima no Desktop:** um único *event bus* interno. Tudo que hoje é `emit(ChatEvent)`
passa também por `EventBus::publish(conversation_id, event)`, que:

1. grava o evento em `conversation_events` com `sequence_number` monotônico por conversa;
2. entrega à UI local (como hoje);
3. entrega ao `RemoteHost` (novo), quando houver dispositivos conectados.

Assim a UI do Desktop e o celular veem **os mesmos eventos, na mesma ordem**, e a retomada após
desconexão é só "me mande tudo depois do `seq` N".

## 3. Componentes novos

```
crates/remote-protocol   tipos versionados (envelope, eventos, comandos), serde, testes de compatibilidade
crates/remote-crypto     identidade do dispositivo, handshake e sessão cifrada (primitivas auditadas)
crates/remote-host       RemoteHost dentro do Desktop: conexão outbound ao relay, sessões, rate limit,
                         despacho de comandos → orchestrate/aprovações/assets; nunca executa shell
apps/relay               BURO Relay (Rust, axum + tokio-tungstenite): roteamento WSS host↔dispositivo,
                         fila curta de envelopes, sem acesso ao conteúdo
apps/mobile              Expo + React Native + TS strict + Expo Router
packages/protocol        espelho TS do remote-protocol (gerado/validado contra fixtures JSON do Rust)
packages/shared-types    já existe (IPC do desktop); tipos de domínio compartilhados
packages/design-tokens   cores, tipografia, raios, espaçamentos → CSS vars (desktop) e objeto TS (mobile)
```

O Relay é um binário separado, sem dependência de nenhum crate de inferência.

## 4. Protocolo (v1)

Envelope (texto JSON dentro de um frame cifrado):

```jsonc
{
  "v": 1,                    // protocol_version
  "messageId": "uuid",       // idempotência: reenvio com mesmo id é ignorado
  "deviceId": "dev_…", "hostId": "host_…",
  "conversationId": "…", "turnId": "…",   // quando aplicável
  "seq": 1842,               // sequence_number do evento (host → mobile)
  "type": "TurnRequest",
  "ts": "2026-10-29T12:00:00Z",
  "payload": { … }
}
```

**Mobile → Host (comandos):** `Hello`, `Resume{conversationId, afterSeq}`, `ListConversations`,
`GetMessages`, `TurnRequest{clientTurnId, text, attachments[], model?}`, `CancelTurn`,
`ApprovalResponse{approvalId, decision, nonce, signature}`, `InstallAndContinue{pendingId, installRef}`,
`GetAsset{assetId, range}`, `Ack{lastSeq}`.

**Host → Mobile (eventos):** `HostPresence`, `ConversationUpdated`, `TurnStarted`,
`MessageDelta`, `ProgressUpdated`, `ToolStarted/ToolProgress/ToolCompleted`, `BrowserScreenshot`,
`ComputerScreenshot`, `TerminalOutput`, `FileChanged`, `DownloadStarted/Progress/Completed`,
`InstallRequired`, `ApprovalRequired`, `AssetCreated`, `TurnCompleted`, `TurnFailed`.

O conjunto de eventos de agente é proposto agora, mas só é emitido quando os agentes existirem
(Fase 3 do Desktop). Até lá, o celular recebe os eventos que já existem: chat, imagem, voz,
arquivos, internet e downloads.

- **Idempotência:** `TurnRequest.clientTurnId` vira o `turn_id`. Se chegar repetido, o host
  devolve o turno existente em vez de rodar de novo, então não há prompt duplicado depois de
  reconectar.
- **Ordem e retomada:** o host numera os eventos por conversa. Ao reconectar, o celular manda
  `Resume{afterSeq}` e recebe a diferença a partir da tabela de eventos. Eventos fora de ordem
  são reordenados por `seq`, e duplicados são descartados.
- **Versão:** `Hello{versions:[1]}` → `Welcome{version, hostCapabilities}`. Uma versão
  incompatível recebe um erro claro ("atualize o app").

## 5. Segurança

**Identidade.**
- Desktop e celular têm cada um um par de chaves Ed25519 de longo prazo.
- No celular, a chave privada fica no iOS Keychain (`expo-secure-store`, com acesso
  `WHEN_UNLOCKED_THIS_DEVICE_ONLY`).
- No Desktop, fica no Windows Credential Manager, no macOS Keychain ou no Secret Service do
  Linux, via crate `keyring`.

**Pairing por QR.**
- O QR contém `{relayUrl, hostId, hostPublicKey, pairingToken (aleatório, 5 min, uso único)}`.
- O celular conecta ao relay, apresenta o token e a chave pública dele.
- O Desktop mostra "Lucas iPhone deseja conectar", com um código de 6 dígitos derivado das duas
  chaves (proteção contra MITM).
- Ao confirmar, o host grava o dispositivo em `paired_devices`.

**Sessão cifrada ponta a ponta.**
- É o **Noise Protocol Framework**, padrão `Noise_XX_25519_ChaChaPoly_SHA256`, o mesmo framework
  do WireGuard e do WhatsApp.
- No Desktop: crate `snow`.
- No celular: implementação do mesmo padrão sobre `@noble/curves`, `@noble/ciphers` e
  `@noble/hashes`, bibliotecas auditadas.
- Testes de interoperabilidade cruzada com vetores gerados pelo `snow` garantem que os dois
  lados batem.
- Não é algoritmo próprio: é um protocolo padronizado montado com primitivas auditadas.
- O relay só vê `{hostId, deviceId, tamanho, ciphertext}`.

**Aprovações.**
- Cada `ApprovalRequired` traz `approvalId`, `turnId`, ação, alvo, risco, `nonce` e
  `expiresAt` (2 min).
- A resposta é assinada pela chave do dispositivo sobre `(approvalId, nonce, decision)`.
- Para `DESTRUCTIVE` e `PRIVILEGED`, o celular exige Face ID (`expo-local-authentication`)
  antes de assinar.
- O host valida assinatura, sessão, expiração e uso único (anti-replay), e a decisão final é
  sempre do `PermissionsEngine`.

**Defesas gerais.**
- Rate limit por dispositivo no host e no relay.
- Sessões expiram e há revogação imediata (o host descarta o dispositivo e o relay derruba a
  conexão).
- Audit log de tudo.
- Nenhuma porta aberta no Desktop: a conexão é sempre outbound.
- Não existe comando "shell" no protocolo: tudo é `TurnRequest` passando por
  router, agente e permissões.

**Screenshots** são enviadas só para o dispositivo da sessão e nunca vão para o log. O relay
não as guarda: o envelope é cifrado e entregue na hora.

## 6. Assets (imagens, vídeo, arquivos)

- **Agora:** `GetAsset` em blocos de 256 KB cifrados pelo mesmo canal. O celular recebe
  `AssetCreated` com uma miniatura (≤ 64 KB) primeiro e baixa o original quando abre ou toca
  em "Baixar".
- **Depois:** WebRTC DataChannel direto entre Desktop e celular, com TURN de fallback, para
  arquivos grandes e para o modo "Live View". O relay vira só a sinalização. O protocolo já
  reserva `RtcOffer/RtcAnswer/RtcCandidate`.

## 7. iOS em background

- Em foreground, o app usa WSS em tempo real.
- Em background, o iOS suspende o app, mas a tarefa continua no Desktop.
- Na fase de push, o Relay envia um APNs mínimo ("tarefa concluída", "aprovação necessária"),
  sem conteúdo sensível, porque o relay não tem a chave da sessão.
- Ao reabrir, o app faz `Resume{afterSeq}`.

## 8. Fases (branches e PRs pequenas)

| # | Branch | Entrega | Testável sem iPhone? |
|---|---|---|---|
| M1 | `remote/protocol` | `remote-protocol` (Rust) + `packages/protocol` (TS) + fixtures de compatibilidade + `packages/design-tokens` | ✅ |
| M2 | `remote/event-bus` | EventBus no Desktop + tabela `conversation_events` (seq) — sem mudar o comportamento visível | ✅ |
| M3 | `remote/relay` | `apps/relay` mínimo + testes de roteamento/reconexão/rate limit | ✅ |
| M4 | `remote/crypto-pairing` | `remote-crypto` (Noise XX), identidade no keychain, tela Dispositivos com QR, aprovação e revogação | ✅ (cliente de teste em Rust) |
| M5 | `mobile/shell` | `apps/mobile` Expo + tema BURO + drawer de conversas + tela de pairing + EAS config | ✅ simulador web/Expo Go; iOS via EAS |
| M6 | `remote/chat` | Lista e mensagens sincronizadas, TurnRequest, streaming, retomada por seq | ✅ |
| M7 | `remote/assets` | Imagens/arquivos/áudio do iPhone → host e assets do host → iPhone | ✅ |
| M8 | `remote/install-flow` | Cartão "Instalar no computador e continuar" + progresso real no celular | ✅ |
| M9 | `remote/approvals` | Aprovações assinadas + Face ID | parcial (Face ID só no aparelho) |
| M10 | `remote/push` | APNs via relay | ❌ precisa de conta Apple |
| — | depois | Eventos de agente, screenshots e Live View/WebRTC | quando os agentes (Fase 3) existirem |

Cada fase traz testes, `docs/STATUS.md` atualizado e o CI estendido (typecheck do app mobile
e build do relay).

## 9. O que depende de você (e quando)

| Quando | O quê |
|---|---|
| M3/M6 | **Onde hospedar o Relay.** Para testar, ele roda local (mesma rede). Para usar no 5G, precisa de um servidor público com TLS: um VPS seu, Fly.io, Railway ou similar. O relay é um binário/Docker pequeno |
| M5 | **Conta Expo** (grátis): você roda `npx eas login` no seu terminal |
| M5/M6 (iPhone físico) | **Apple Developer Program** (US$ 99/ano) para development build, TestFlight e push. O `eas build` pede o login Apple no seu terminal, nunca no código |
| Sempre | **Push para o GitHub** ainda falha ("Repository not found"). Branches e PRs só existem no GitHub depois que o acesso funcionar |

## 10. Riscos honestos

- O protocolo de agente só tem eventos reais quando os agentes do Desktop (Fase 3) forem
  implementados. Antes disso, nada é simulado.
- Noise em JS é implementação nossa sobre primitivas auditadas. Ela exige testes de
  interoperabilidade rigorosos e, antes de produção, uma revisão de segurança externa.
- O microfone e as notificações do iOS só podem ser validados no aparelho.
