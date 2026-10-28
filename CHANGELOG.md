# Changelog

Formato baseado em [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/).

## [Unreleased]

## [0.1.0] — 2026-10-28

Primeira versão (Fases 0 e 1).

### Adicionado
- App desktop Tauri 2 + React com sidebar de conversas, chat com streaming e composer.
- Onboarding: detecção de hardware → motor de IA (Ollama) → modelo recomendado com download.
- HardwareProfiler multiplataforma (CPU, RAM, GPUs, VRAM real, discos, backends).
- Catálogo CURATED de 20 modelos, funcionando offline, com atualização remota opcional via HTTPS.
- Motor de recomendação por encaixe real de memória (GPU, híbrido, CPU, memória unificada, MoE).
- Abstração `RuntimeAdapter` com adapters Ollama (completo) e llama.cpp (chat).
- Gerenciador de downloads com progresso, velocidade, ETA, retry, cancelamento e checagem de disco.
- Capability router com plano de execução e avisos honestos para capacidades não implementadas.
- Persistência SQLite com migrations: conversas, mensagens, execuções, configurações, audit log.
- Busca, renomeação, exclusão e exportação (Markdown, JSON, HTML) de conversas.
- Modo automático e seleção manual de modelo (global e por conversa).
- Motor de permissões (base para agentes).
- Tema claro/escuro, identidade visual própria.
- CI (format, lint, testes, build em 3 SOs) e workflow de release (rascunho).
