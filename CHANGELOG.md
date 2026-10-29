# Changelog

Formato baseado em [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/).

## [Unreleased]

### Adicionado
- Painel lateral: ambiente, uso da janela de contexto, memória da GPU e saídas.
- Geração de imagem local (stable-diffusion.cpp) com Z-Image Turbo e FLUX.1 schnell.
- "Instalar e continuar": pedidos que precisam de um modelo novo ficam pendentes e rodam sozinhos após a instalação; opção de instalar automaticamente.
- Troca automática de VRAM entre o modelo de chat e o de imagem.
- Voz: instalação do whisper.cpp no primeiro clique no microfone e transcrição local.
- Anexos: texto, código, PDF, imagens (visão) e áudio, com arrastar e soltar.
- Acesso à internet (desligado / limitado / total) com pesquisa na Wikipedia e SearXNG e fontes numeradas.
- Botão "Baixar" em blocos de código.
- Catálogo com Qwen 3.8, Qwen 3.6, Gemma 4, Granite 4.2 e modelos Whisper.

### Alterado
- Downloads de arquivos com verificação sha256 e retomada.
- Janela de contexto explícita (padrão 8k).

### Segurança
- Diálogos de abrir/salvar abertos pelo backend; o frontend não envia mais caminhos de arquivo e perdeu as permissões `dialog:allow-open`/`dialog:allow-save`. Arrastar e soltar usa o evento nativo da janela.
- "Baixar" de código usa uma allowlist de extensões de texto (antes era uma lista de bloqueio).
- Anexos: limite de 50 MB aplicado durante a cópia (corrige TOCTOU).
- Catálogo remoto: exige assinatura minisign da chave embutida, URL fixa (o campo de URL nas configurações foi removido) e allowlist de `extraArgs`. Sem chave configurada, a atualização remota fica desligada e o cache não assinado é ignorado.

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
