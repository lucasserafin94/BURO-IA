# Arquitetura (resumo)

BURO AI é um app desktop **Tauri 2** com núcleo em **Rust** e interface em **React + TypeScript**.

- `apps/desktop`: UI (React) e shell Tauri (`src-tauri`) com os comandos IPC.
- `crates/*`: o núcleo independente de UI. Inclui hardware profiler, model registry,
  recommendation engine, abstração de runtimes (Ollama, llama.cpp), gerenciador de
  downloads, capability router, persistência SQLite e motor de permissões.
- `packages/shared-types`: o contrato IPC tipado entre Rust e TypeScript.
- `registry/models.json`: o catálogo CURATED versionado.

O Ollama é **um runtime entre vários**. Nenhuma parte do app fora de `crates/runtime`
depende dele diretamente.

Detalhes completos: [docs/architecture.md](docs/architecture.md) ·
[docs/model-registry.md](docs/model-registry.md) · [docs/security.md](docs/security.md) ·
[docs/STATUS.md](docs/STATUS.md)
