# BURO AI — guia para agentes de desenvolvimento

Leia antes de mudar qualquer coisa: `docs/PRODUCT_SPEC.md`, `ARCHITECTURE.md`,
`docs/architecture.md`, `SECURITY.md`, `docs/security.md`, `docs/STATUS.md` e, para o celular,
`docs/remote/PROPOSAL.md`.

## Regras do produto
- Nenhum botão falso. O que não funciona aparece como "Ainda não implementado" ou não aparece.
- O Desktop é o host e a fonte de verdade. O Mobile e o Relay nunca fazem inferência.
- Tudo passa pelo backend Rust e pelo PermissionsEngine. Nunca expor shell ou filesystem
  direto ao frontend ou ao celular.
- Local-first. A internet é opcional e fica desligada por padrão.

## Regras de código
- Rust: erros tipados (`thiserror`), sem `unwrap`/`expect` fora de testes, `cargo clippy -D warnings`.
- TS: strict, sem `any`; só `apps/desktop/src/lib/ipc.ts` chama `invoke`.
- Mudou um tipo IPC ou do protocolo remoto? Atualize Rust e TS no mesmo commit; os testes
  de fixtures garantem a compatibilidade.
- Não logar segredos, conteúdo de mensagens nem screenshots.
- Atualize `docs/STATUS.md` quando uma funcionalidade mudar de estado.

## Comandos
```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
npm run lint && npm run typecheck && npm test && npm run format:check
```
Em pasta sincronizada (OneDrive), use `CARGO_TARGET_DIR` fora dela.
Nesta máquina Windows, use o `target` do repositório no G: para builds normais.
Se precisar de um build isolado, defina `CARGO_TARGET_DIR` em `G:\dev\cargo-target\buro-<tarefa>`.

## Git
Branches por fase (`remote/protocol`, `remote/relay`, …), commits pequenos e lógicos.
Nunca commitar chaves, tokens ou credenciais (Apple, Expo, relay).
