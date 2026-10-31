# BURO no celular (`apps/mobile`)

Expo + React Native + Expo Router, TypeScript strict. O app **não faz inferência nem executa
nada**: ele pareia com o BURO do computador, envia pedidos e mostra o que o computador responde.
Toda resposta e toda ação acontecem no computador, pelo backend Rust e pelo PermissionsEngine.

- Conexão: `@buro/remote-client` (Noise XX sobre `@noble/*`, cifrado ponta a ponta) via BURO Relay.
- Chaves do aparelho: `expo-secure-store` (Keychain/Keystore, só este aparelho). Na versão web
  (só para testes) ficam no `localStorage`.
- Pareamento: QR code (ou link `buro://pair?…`) + código de 6 dígitos conferido no computador.
- Aprovações: cartão no celular, resposta assinada com a chave Ed25519 do aparelho; ações
  arriscadas (`DESTRUCTIVE`/`PRIVILEGED`) pedem Face ID/biometria.

## Rodar

```bash
npm install                      # na raiz do repositório
npx expo start --web             # dentro de apps/mobile: testa no navegador
npx expo start                   # Expo Go / development build no aparelho
```

A câmera, o Face ID e o Keychain só funcionam no aparelho. Os módulos `expo-camera`,
`expo-local-authentication` e `expo-video` exigem um development build:

```bash
npx eas-cli@latest login                         # sua conta Expo, no seu terminal
npx eas-cli@latest build --profile development --platform ios
```

O `eas build` pede o login Apple no seu terminal. Nenhuma credencial vai para o repositório.
