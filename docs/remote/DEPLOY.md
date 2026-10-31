# BURO no celular: colocar para funcionar de verdade

O computador fica ligado com o BURO aberto. O celular fala com ele pelo **BURO Relay**, um programa
pequeno que só repassa mensagens cifradas. O computador e o celular abrem conexões **de saída**
até o relay; o BURO não abre porta nenhuma.

Para usar em casa basta o relay no próprio PC (passo 1). Para usar **fora de casa** (trabalho, 4G),
o relay precisa estar num servidor público com `wss://` (passo 2).

## 1. Teste em casa (mesma rede Wi-Fi, sem conta nenhuma)

1. No PC, numa pasta com o repositório:
   ```powershell
   cargo build --release -p buro-relay
   $env:BURO_RELAY_ADDR = "0.0.0.0:8787"; .\target\release\buro-relay.exe
   ```
   O Windows pergunta se libera o `buro-relay` na rede: libere **só em redes privadas**. É o relay que
   recebe conexões, não o BURO.
2. Descubra o IP do PC na rede (`ipconfig`, por exemplo `192.168.188.20`).
3. No BURO: **Configurações → Conexões → App BURO no celular**, endereço `ws://192.168.188.20:8787`,
   **Ativar**, depois **Parear um celular**.
4. No celular, instale o app (passo 3), toque em **Ler QR code** e confira se o código de 6 dígitos é o
   mesmo nas duas telas antes de permitir no PC.

## 2. Fora de casa: relay público com TLS

Escolha **uma** opção. Em todas, o endereço que vai no BURO começa com `wss://`.

### Opção A — Fly.io (mais simples, sem servidor próprio)

1. Crie uma conta em fly.io e instale o `flyctl`.
2. Na raiz do repositório:
   ```powershell
   fly auth login
   fly launch --config apps/relay/deploy/fly.toml --dockerfile apps/relay/Dockerfile --copy-config --no-deploy
   fly deploy --config apps/relay/deploy/fly.toml --dockerfile apps/relay/Dockerfile
   ```
   No `fly launch`, escolha um nome único (o arquivo traz `buro-relay-CHANGE-ME`) e a região (`gru` = São Paulo).
3. Confira: abra `https://SEU-APP.fly.dev/health`; deve aparecer `ok hosts=0 devices=0`.
4. No BURO: endereço `wss://SEU-APP.fly.dev`, **Ativar**, **Parear um celular**.

### Opção B — VPS + domínio + Caddy

1. Aponte um domínio (ex.: `relay.seu-dominio.com`) para o IP do servidor (registro A/AAAA).
2. No servidor Linux: compile (`cargo build --release -p buro-relay`) ou use o `Dockerfile`; copie o
   binário para `/usr/local/bin/buro-relay` e instale `apps/relay/deploy/buro-relay.service` em
   `/etc/systemd/system/` (`systemctl enable --now buro-relay`).
3. Instale o Caddy, troque o domínio em `apps/relay/deploy/Caddyfile` e rode-o: ele obtém o certificado TLS sozinho.
4. No BURO: `wss://relay.seu-dominio.com`.

O relay não guarda nada e não consegue ler as mensagens (Noise, ponta a ponta). Ele vê só ids, tamanhos e
horários. Mesmo assim, use sempre `wss://` fora de casa.

## 3. Instalar o app

### Android

- **APK pronto (teste):** instale o arquivo `BURO-celular.apk` gerado nesta rodada (assinado com a chave de
  depuração, sem notificações push). No Android, permita "instalar apps desconhecidos" para o app que abrir o
  arquivo.
- **Build oficial (com notificações):** passo 4.

### iPhone

Precisa da conta Apple Developer (US$ 99/ano):

```powershell
cd apps/mobile
npx eas-cli@latest login            # sua conta Expo
npx eas-cli@latest init             # cria o projeto EAS e grava o projectId no app.json (faça commit)
npx eas-cli@latest device:create    # registra o seu iPhone (abre um link no celular)
npx eas-cli@latest build --profile preview --platform ios
```

O `eas build` pede o login Apple no seu terminal; nenhuma credencial vai para o repositório. No fim ele dá um
link/QR para instalar no iPhone.

## 4. Notificações com o app fechado

O BURO avisa "Resposta pronta", "Autorização pedida" e "Lembrete", sem o conteúdo da conversa, quando o
celular está desconectado. Isso usa o serviço de push da Expo e, por isso, precisa de:

1. `npx eas-cli@latest init` (projectId no `app.json`).
2. **Android:** crie um projeto no Firebase, adicione um app Android com o pacote `ai.buro.mobile`, baixe o
   `google-services.json` para `apps/mobile/`, adicione `"googleServicesFile": "./google-services.json"` em
   `expo.android` no `app.json`, e envie a chave da conta de serviço (FCM v1) com
   `npx eas-cli@latest credentials`. **Não faça commit** do `google-services.json` nem da chave.
3. **iPhone:** o `eas build` configura a chave APNs sozinho.
4. Gere o app de novo: `npx eas-cli@latest build --profile preview --platform android` (ou `ios`).
5. No celular: **Ajustes → Notificações → Avisar com o app fechado**.

## 5. Conferir

- No PC, a tela **App BURO no celular** mostra o celular como **online**.
- Em **O que este celular pode fazer**, escolha o que o celular pode mudar (configurações, modelos, tarefas,
  memória, skills, conversas). Conversar e pedir ações ao agente é sempre permitido, e cada ação pede
  autorização; as arriscadas pedem biometria no celular.
- Teste fora de casa: desligue o Wi-Fi do celular e mande "olá".
