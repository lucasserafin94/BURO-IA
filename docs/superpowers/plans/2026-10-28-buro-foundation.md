# BURO AI Foundation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Criar uma fundação de repositório clara e executável para o BURO AI, pronta para evolução incremental sem acoplamento prematuro a um único runtime.

**Architecture:** Aplicativo desktop em Tauri 2 com frontend React/TypeScript e núcleo Rust. O domínio é dividido em módulos independentes para hardware, modelos, runtimes, roteamento de capacidades, conversas e permissões, deixando integrações pesadas para fases posteriores.

**Tech Stack:** Tauri 2, Rust, React, TypeScript, Vite, SQLite (fase seguinte), GitHub Actions.

**Spec:** `docs/PRODUCT_SPEC.md`

## Global Constraints

- Local-first por padrão.
- Interface simples; complexidade técnica fica oculta por padrão.
- Arquitetura preparada para NVIDIA, AMD, Intel e Apple Silicon.
- O domínio não pode depender diretamente de Ollama.
- Sem botões ou funcionalidades falsas apresentadas como concluídas.
- Nenhuma licença open-source será escolhida automaticamente; repositório permanece privado enquanto o proprietário decidir.

## Review Focus

- Build quebrado por incompatibilidade entre versões de Tauri/Vite/React.
- Configuração de paths/workspaces divergente entre Rust e TypeScript.
- Código de domínio acoplado a runtime específico antes da Fase 1.
- CI assumindo dependências de sistema indisponíveis nos runners.
- Documentação prometendo funcionalidade que ainda não existe.

---

### Task 1: Repository foundation and documentation

**Files:**
- Modify: `README.md`
- Create: `.gitignore`
- Create: `ARCHITECTURE.md`
- Create: `SECURITY.md`
- Create: `CONTRIBUTING.md`
- Create: `CHANGELOG.md`
- Create: `docs/STATUS.md`

**Interfaces:**
- Consumes: `docs/PRODUCT_SPEC.md`
- Produces: documentação que define escopo, limites e estado real do projeto.

- [ ] Criar documentação base sem prometer funcionalidades inexistentes.
- [ ] Registrar status atual como foundation/bootstrap.
- [ ] Manter repositório sem licença até decisão explícita do proprietário.
- [ ] Commit: `docs: establish project foundation`.

### Task 2: Desktop workspace scaffold

**Files:**
- Create: `package.json`
- Create: `pnpm-workspace.yaml`
- Create: `tsconfig.base.json`
- Create: `apps/desktop/package.json`
- Create: `apps/desktop/index.html`
- Create: `apps/desktop/tsconfig.json`
- Create: `apps/desktop/vite.config.ts`
- Create: `apps/desktop/src/main.tsx`
- Create: `apps/desktop/src/App.tsx`
- Create: `apps/desktop/src/styles.css`

**Interfaces:**
- Produces: frontend mínimo com identidade BURO e sem simular funcionalidades ainda não implementadas.

- [ ] Criar scaffold React/TypeScript mínimo.
- [ ] Mostrar apenas estado Foundation e navegação visual mínima.
- [ ] Commit: `chore: scaffold desktop frontend`.

### Task 3: Tauri/Rust shell and domain boundaries

**Files:**
- Create: `Cargo.toml`
- Create: `apps/desktop/src-tauri/Cargo.toml`
- Create: `apps/desktop/src-tauri/build.rs`
- Create: `apps/desktop/src-tauri/tauri.conf.json`
- Create: `apps/desktop/src-tauri/src/main.rs`
- Create: `crates/buro-core/Cargo.toml`
- Create: `crates/buro-core/src/lib.rs`

**Interfaces:**
- Produces: shell Tauri e tipos/traits de domínio para `HardwareProfile`, `ModelDescriptor`, `Capability` e `RuntimeKind`.

- [ ] Criar workspace Rust.
- [ ] Manter core sem dependência de Ollama/Tauri.
- [ ] Expor apenas tipos básicos nesta fase.
- [ ] Commit: `chore: scaffold tauri and rust core`.

### Task 4: CI and repository hygiene

**Files:**
- Create: `.github/workflows/ci.yml`
- Create: `.github/ISSUE_TEMPLATE/bug_report.yml`
- Create: `.github/ISSUE_TEMPLATE/feature_request.yml`

**Interfaces:**
- Consumes: scripts definidos em `package.json` e workspace Rust.
- Produces: validação automática de frontend e Rust conforme o scaffold amadurecer.

- [ ] Configurar checks de TypeScript/frontend e Rust de forma explícita.
- [ ] Não adicionar publicação automática ou secrets.
- [ ] Commit: `ci: add foundation checks`.

### Task 5: Final repository review

**Files:**
- Update: `docs/STATUS.md`

**Interfaces:**
- Consumes: Tasks 1–4.
- Produces: estado auditável para o próximo agente/desenvolvedor.

- [ ] Verificar que documentação e estrutura não divergem da spec.
- [ ] Registrar limitações de validação quando o ambiente atual não permitir executar builds.
- [ ] Marcar próximos passos: hardware profiler, registry e runtime adapter.
- [ ] Commit: `docs: record foundation status`.
