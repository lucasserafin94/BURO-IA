# BURO AI — Status

Última atualização: 2026-10-28

## Estado geral

**Foundation / bootstrap em andamento.**

O repositório contém especificação e documentação arquitetural. O scaffold técnico está sendo adicionado no branch `bootstrap/buro-foundation`.

## Implementado

- [x] Product specification
- [x] Architecture overview
- [x] Security policy
- [x] Contribution guide
- [x] Changelog
- [x] Foundation implementation plan

## Em andamento

- [ ] React/TypeScript/Vite desktop scaffold
- [ ] Tauri 2 shell
- [ ] Rust workspace/core types
- [ ] CI foundation

## Ainda não implementado

- HardwareProfiler real
- detecção NVIDIA/AMD/Intel/Apple
- Model Registry funcional
- Recommendation Engine
- OllamaAdapter
- llama.cpp adapter
- download de modelos pela UI
- chat com inferência
- streaming
- SQLite/conversations
- capability routing
- multimodal
- agentes/MCP
- permissions engine
- Telegram/WhatsApp
- updater/releases

## Próximos marcos

1. Tornar o scaffold compilável e validar CI.
2. Implementar HardwareProfiler com testes.
3. Definir schema versionado do Model Registry.
4. Implementar RuntimeAdapter e OllamaAdapter.
5. Construir onboarding e primeiro fluxo de download/chat.

## Observação de validação

Este branch está sendo preparado por integração direta com GitHub. Builds locais e testes executáveis devem ser confirmados pelo CI ou por um ambiente com toolchain Tauri/Rust/Node antes da primeira merge para `main`.
