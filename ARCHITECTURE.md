# Arquitetura (resumo)

BURO AI é um app desktop **Tauri 2** com núcleo em **Rust** e interface em **React + TypeScript**.

- `apps/desktop`: UI (React) e shell Tauri (`src-tauri`) com os comandos IPC.
- `crates/*`: o núcleo independente de UI. Inclui hardware profiler, model registry,
  recommendation engine, motor de IA embutido (llama.cpp), gerenciador de
  downloads, capability router, persistência SQLite e motor de permissões.
- `packages/shared-types`: o contrato IPC tipado entre Rust e TypeScript.
- `registry/models.json`: o catálogo CURATED versionado.

**Sem dependências externas: o motor de IA vem embutido.** O chat roda no motor próprio do
BURO (`crates/llama`, llama.cpp), instalado junto com o primeiro modelo e executado como
processo filho escondido, só em 127.0.0.1, que morre com o app. Nenhum outro programa
(Ollama, servidores) é necessário.

Detalhes completos: [docs/architecture.md](docs/architecture.md) ·
[docs/model-registry.md](docs/model-registry.md) · [docs/security.md](docs/security.md) ·
[docs/STATUS.md](docs/STATUS.md)
