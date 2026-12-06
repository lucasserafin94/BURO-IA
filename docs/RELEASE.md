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

## Diagnóstico: instalador do Windows sem publicar nada

Na tentativa da 0.4.0, o workflow de Release chegou à etapa do Tauri, mas
falhou ao interpretar a chave privada do updater. O log daquela execução
mostrava as duas variáveis de assinatura vazias. Isso não comprova o estado
dos segredos hoje e não é a mesma falha do Clippy no Linux.

Para separar um erro de empacotamento de um erro de assinatura, rode
`npm ci` na raiz do repositório, se necessário. Depois abra um PowerShell
em `apps/desktop` e faça um build **local de teste**:

```powershell
$cfg = Join-Path ([IO.Path]::GetTempPath()) ("buro-build-" + [guid]::NewGuid() + ".json")
try {
    [IO.File]::WriteAllText($cfg, '{"bundle":{"createUpdaterArtifacts":false}}')
    npx tauri build --config $cfg
    if ($LASTEXITCODE -ne 0) { throw "Falha no build local do Tauri." }
} finally {
    Remove-Item -LiteralPath $cfg -ErrorAction SilentlyContinue
}
```

O arquivo temporário só desliga a geração dos artefatos assinados do
atualizador para esse comando. Não altere a configuração padrão, não publique
o instalador de teste e não o use como atualização automática.

Se o empacotamento local passar, antes da próxima release confirme no
GitHub que o workflow recebe `TAURI_SIGNING_PRIVATE_KEY` com o conteúdo integral
da chave privada **original**, correspondente à chave pública do app.
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` só é necessário se essa chave tiver senha.
Não cole a chave em chat, arquivo versionado ou log e não gere um novo par
como atalho: as instalações existentes confiam na chave pública atual.
Consulte o [guia de assinatura do Tauri](https://v2.tauri.app/plugin/updater/#signing-updates).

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

- Ao abrir (depois de 20 s), se "Procurar atualizações" estiver ligado em
  Configurações → Geral, o BURO pergunta ao GitHub se há versão nova. É a única
  chamada de rede automática do app; desligada, nada sai.
- Achou: aparece um aviso no topo e o botão em Configurações → Geral. Nada é baixado
  nem instalado sem o clique.
- O pacote baixado é conferido pela assinatura antes de instalar; assinatura errada =
  nada instalado. Com uma resposta em andamento, o BURO pede para esperar.
- No Windows o instalador roda em modo `passive` (barra de progresso, sem perguntas)
  e o BURO reinicia sozinho.
