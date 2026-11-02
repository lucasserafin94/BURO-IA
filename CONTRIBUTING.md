# Contribuindo com o BURO AI

> Repositório privado. A licença ainda não foi definida pelo proprietário; não adicione
> arquivos de licença nem cabeçalhos de licença.

## Pré-requisitos

| Ferramenta | Versão |
|---|---|
| Rust | stable, MSRV 1.85 (`rust-version` no `Cargo.toml`), com `rustfmt` e `clippy` |
| Node.js | 20+ (testado com 24 LTS) |
| Windows | Visual Studio Build Tools 2022 (workload C++) + WebView2 |
| Linux | `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf libssl-dev` |
| macOS | Xcode Command Line Tools |
| Ollama | Opcional para desenvolvimento; necessário para conversar |

## Comandos

```bash
npm install                 # dependências JS (workspaces)
npm run dev                 # app em modo desenvolvimento (Vite + Tauri)
npm run build               # instaladores de release

cargo fmt --all             # formatação Rust
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace      # unit + integração (Ollama simulado)

npm run lint                # ESLint (zero warnings)
npm run typecheck           # TypeScript strict
npm test                    # Vitest
npm run format:check        # Prettier
```

Teste contra um Ollama real (precisa de um modelo instalado):

```bash
BURO_OLLAMA_IT=1 BURO_OLLAMA_MODEL=qwen3:1.7b cargo test -p buro-runtime -- --ignored
```

> **OneDrive / Dropbox:** se o repositório estiver numa pasta sincronizada, defina
> `CARGO_TARGET_DIR` para fora dela (ex.: `%LOCALAPPDATA%\buro-target`). Assim você evita
> sincronizar gigabytes de artefatos e erros de arquivo bloqueado.

## Regras

- **Nenhum botão falso.** Uma funcionalidade que não funciona aparece como "Ainda não
  implementado", ou simplesmente não aparece.
- Erros tipados (`thiserror`). Nada de `unwrap`/`expect` fora de testes (o clippy avisa).
- TypeScript strict, sem `any`. `src/lib/ipc.ts` é o único lugar que chama `invoke`.
- Ao mudar um tipo exposto via IPC, atualize `packages/shared-types` no mesmo commit.
- O frontend nunca executa nada: toda ação passa por um comando Rust validado.
- Não logue conteúdo de mensagens nem segredos.
- Mudou o estado de uma funcionalidade? Atualize `docs/STATUS.md`.
- Commits pequenos e lógicos, com mensagem no imperativo.

## Estrutura

Ver [docs/architecture.md](docs/architecture.md).
