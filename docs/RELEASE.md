# Publicar uma versão do BURO

## Uma vez só: a chave de atualização

As atualizações automáticas só instalam o que foi assinado com a chave do BURO
(minisign). A chave **pública** está em `apps/desktop/src-tauri/tauri.conf.json`
(`plugins.updater.pubkey`); a **privada** nunca entra no repositório.

1. A chave privada fica em `C:\Users\seraf\.tauri\buro-updater.key` (gerada com
   `npx tauri signer generate --ci -w <arquivo>`, sem senha). Guarde uma cópia num
   lugar seguro (gerenciador de senhas): **se ela se perder, as cópias instaladas
   não aceitam mais atualizações** e a pessoa precisa baixar o instalador de novo.
2. No GitHub: **Settings → Secrets and variables → Actions → New repository secret**.
   - Nome: `TAURI_SIGNING_PRIVATE_KEY`
   - Valor: o conteúdo inteiro do arquivo `buro-updater.key` (abra no Bloco de Notas
     e copie tudo).

Sem esse segredo, a geração da Release falha (o build pede a chave para assinar).

## A cada versão

1. Suba a versão em `Cargo.toml` (`[workspace.package] version`),
   `apps/desktop/src-tauri/tauri.conf.json` e nos `package.json`; escreva o
   `CHANGELOG.md`.
2. `cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
   e `npm run lint && npm run typecheck && npm test && npm run format:check`.
3. Crie e envie a tag: `git tag -a v0.4.0 -m "BURO AI 0.4.0"` e
   `git push origin main v0.4.0`. Uma tag com sufixo (`v0.4.0-beta.1`) sai marcada
   como pré-lançamento.
4. Em **Actions**, espere o "Release" terminar. Em **Releases**, revise o rascunho e
   clique em **Publish**. Só depois de publicada a versão aparece para quem já tem o
   BURO instalado (o app lê `releases/latest/download/latest.json`).

## Como o app atualiza

- Configurações → Atualizações → **Atualizar agora**: procura, baixa, confere a
  assinatura, instala e reinicia, num clique.
- Ao abrir (depois de 20 s), se "Procurar ao abrir" estiver ligado em
  Configurações → Atualizações, o BURO pergunta ao GitHub se há versão nova. É a única
  chamada de rede automática do app; desligada, nada sai.
- Achou: aparece um aviso no topo com o botão de atualizar. Com "Instalar sozinho"
  ligado (desligado por padrão), o BURO já instala e reinicia, a não ser que uma
  resposta esteja sendo escrita (aí só avisa).
- Sem nenhuma versão publicada (só rascunhos), o app diz "Ainda não há uma versão do
  BURO publicada para baixar".
- O pacote baixado é conferido pela assinatura antes de instalar; assinatura errada =
  nada instalado. Com uma resposta em andamento, o BURO pede para esperar.
- No Windows o instalador roda em modo `passive` (barra de progresso, sem perguntas)
  e o BURO reinicia sozinho.
