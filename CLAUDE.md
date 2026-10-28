# BURO AI — Claude Code Instructions

## Read first

Before changing code, read in this order:

1. `docs/PRODUCT_SPEC.md`
2. `ARCHITECTURE.md`
3. `SECURITY.md`
4. `docs/STATUS.md`
5. the active implementation plan under `docs/superpowers/plans/`

The product spec is the authority for product behavior. `docs/STATUS.md` is the authority for what is actually implemented today.

## Product principle

The user sees a simple chat. The software handles hardware detection, model selection, runtimes, downloads, capability routing, lifecycle management, tools and permissions behind the scenes.

Do not turn BURO AI into a technical dashboard for normal users.

## Hard rules

- Do not implement fake buttons or simulated capabilities and present them as working.
- Do not couple domain logic directly to Ollama, CUDA, ComfyUI or any single provider.
- Keep the core prepared for NVIDIA, AMD, Intel and Apple Silicon.
- Prefer capability-based decisions over model-name checks.
- Local-first is the default.
- Cloud usage must be explicit.
- Agentic actions must pass through permissions/policy boundaries.
- Never store API keys or credentials in plaintext.
- Do not add an open-source license without explicit owner approval.
- Keep TypeScript strict.
- Keep Rust free of unsafe code unless the architecture is explicitly revised and reviewed.
- Update `docs/STATUS.md` whenever implementation status changes.

## Current stack

- Tauri 2
- Rust 2024 edition, MSRV 1.90+
- React
- TypeScript strict
- Vite
- pnpm workspace

SQLite and runtime integrations are planned but not yet part of the foundation unless `docs/STATUS.md` says otherwise.

## Repository boundaries

- `apps/desktop/`: UI and Tauri desktop shell.
- `crates/buro-core/`: runtime-independent domain types/rules.
- Additional crates should be created only when implementation requires a real boundary.
- `docs/`: product, architecture, plans and status.

The Tauri layer may depend on `buro-core`; `buro-core` must not depend on Tauri.

## Verification

Before declaring work complete, run the relevant full checks.

Frontend:

```bash
pnpm install
pnpm typecheck
pnpm build
```

Rust core:

```bash
cargo fmt --all -- --check
cargo check -p buro-core
cargo clippy -p buro-core --all-targets -- -D warnings
```

Desktop shell when platform dependencies are available:

```bash
cargo check -p buro-desktop
```

Do not claim a build or test passes without reading successful command output.

## Development method

For behavior changes and features:

1. define the interface and acceptance behavior;
2. write tests first where applicable;
3. verify the test fails for the intended reason;
4. implement the smallest correct behavior;
5. run the full relevant suite;
6. update docs/status;
7. use small, logical commits.

Configuration/scaffold changes must still be validated by build/check commands.

## Next implementation sequence

Unless the owner changes priorities, continue in this order:

1. HardwareProfiler with platform adapters and tests.
2. Versioned Model Registry schema.
3. Recommendation Engine with deterministic scoring/tests.
4. RuntimeAdapter contract.
5. OllamaAdapter discovery/model listing.
6. First-run onboarding and hardware/model recommendation UI.
7. Model download state/progress.
8. Local chat streaming.
9. SQLite conversation persistence.
10. Multimodal and agentic phases only after the local chat core is stable.

## Design restraint

Avoid premature crates, generic frameworks and abstractions that have no current consumer. Preserve the boundaries in `ARCHITECTURE.md`, but implement them incrementally.

When a library/API may have changed recently, verify current official documentation before coding.
