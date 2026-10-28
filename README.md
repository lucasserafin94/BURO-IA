# BURO AI

**Uma IA em um só lugar.**

BURO AI é um projeto de aplicativo desktop local-first que pretende oferecer uma interface de chat simples sobre uma infraestrutura multimodelo: detecção de hardware, recomendação de modelos, instalação guiada, roteamento de capacidades, agentes e ferramentas.

> Estado atual: **Foundation / bootstrap**. A arquitetura e o scaffold inicial estão sendo preparados; as funcionalidades de IA descritas abaixo ainda não devem ser consideradas implementadas até aparecerem como concluídas em `docs/STATUS.md`.

## Objetivo

O usuário deve conseguir conversar normalmente e deixar o BURO decidir qual capacidade utilizar. Exemplos futuros:

- texto e reasoning com LLM local;
- voz por STT/TTS;
- visão e geração/edição de imagens;
- pesquisa web;
- agentes de browser/computer use;
- ferramentas via MCP;
- conectores como Telegram/WhatsApp;
- instalação automática de capacidades compatíveis com o hardware.

A complexidade pertence ao software, não ao usuário.

## Princípios

- local-first;
- automático por padrão;
- compatível com NVIDIA, AMD, Intel e Apple Silicon;
- runtimes desacoplados do domínio;
- segurança explícita para ações agentic;
- interface simples com identidade própria;
- sem dependência obrigatória de cloud.

## Stack planejado

- **Desktop:** Tauri 2
- **Frontend:** React + TypeScript + Vite
- **Core:** Rust
- **Persistência:** SQLite
- **Runtimes iniciais:** Ollama e llama.cpp
- **Multimodal:** ComfyUI, whisper.cpp e adapters específicos
- **Agentes:** tools/MCP + permissions engine

## Documentação

- [`docs/PRODUCT_SPEC.md`](docs/PRODUCT_SPEC.md) — visão e requisitos do produto
- [`ARCHITECTURE.md`](ARCHITECTURE.md) — arquitetura técnica
- [`SECURITY.md`](SECURITY.md) — modelo de segurança
- [`docs/STATUS.md`](docs/STATUS.md) — estado real da implementação
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — regras de contribuição

## Desenvolvimento

O projeto está sendo estruturado para usar workspaces separados para frontend, shell Tauri e módulos Rust de domínio. Os comandos exatos de desenvolvimento serão estabilizados conforme o scaffold inicial for validado.

## Licença

Nenhuma licença foi escolhida ainda. O repositório é privado e todos os direitos permanecem reservados ao proprietário até uma decisão explícita de licenciamento.
