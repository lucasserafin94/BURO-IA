# STATUS

Última atualização: 2026-11-04 · versão 0.2.0 (em desenvolvimento) · Fases 0, 1 e boa parte da 2.

Legenda: ✅ implementado e testado · 🟡 parcial · ⏳ pendente · ⚠️ problema conhecido

## Fase 0 — Foundation

| Item | Estado | Notas |
|---|---|---|
| Monorepo (Cargo workspace + npm workspaces) | ✅ | 12 crates + app |
| Tauri 2 + React 19 + TS strict + Vite 7 | ✅ | |
| SQLite com migrations | ✅ | 3 migrations (meta de mensagens, pedidos pendentes, índice de documentos) |
| Logging estruturado (`tracing`, JSON) | ✅ | |
| IPC tipado | ✅ | `shared-types` espelhado à mão |
| CI e release workflows | 🟡 | Workflows no GitHub. No Ubuntu o pacote do Tauri 2 é `libayatana-appindicator3-dev`. O release workflow continua gerando rascunho ao publicar uma tag `v*` |
| Instaladores Windows (NSIS/MSI pt-BR) | ✅ | Sem assinatura de código |

## Fase 1 — Core local AI

| Item | Estado | Notas |
|---|---|---|
| HardwareProfiler | ✅ | Validado em máquina real (RTX 5090 Laptop 24 GB, CUDA CC 12.0, Vulkan) |
| Catálogo CURATED | ✅ | Chat, visão, código, imagem, voz e embeddings (Nomic Embed Text e BGE-M3) |
| Recomendação por hardware | ✅ | Ciente de Vulkan para motores de imagem; MoE por parâmetros ativos |
| OllamaAdapter (chat, pull, delete, ps, load/unload, imagens) | ✅ | |
| LlamaCppAdapter | 🟡 | Só chat via `llama-server` em execução |
| Downloads (progresso, ETA, retry, cancelamento, disco) | ✅ | Para Ollama e para arquivos (sha256 + retomada via `Range`) |
| Chat com streaming, raciocínio recolhível, parar | ✅ | |
| Conversas, busca, exportação, histórico | ✅ | |
| Painel lateral (Ambiente, Contexto, Memória, Saídas) | ✅ | Contexto é estimado (≈3,5 caracteres/token) e mostra o medido pelo motor |
| Janela de contexto explícita (`num_ctx`) | ✅ | Padrão 8k, limitada ao máximo do modelo |

## Fase 2 — Multimodal

| Item | Estado | Notas |
|---|---|---|
| Geração de imagem (stable-diffusion.cpp) | ✅ | Binário fixado (Vulkan/Metal/CPU) instalado sob demanda; Z-Image Turbo e FLUX.1 schnell |
| "Instalar e continuar" + PendingExecution | ✅ | Pedido fica pendente e roda sozinho após a instalação (também após reiniciar o app) |
| Instalação automática (sem perguntar) | ✅ | Configuração "Instalar automaticamente o que faltar" |
| Seletor de modelo no cartão de instalação | ✅ | Recomendado + alternativas compatíveis |
| Troca de VRAM (descarrega LLM antes da imagem) | ✅ | Cenário D; o processo de imagem termina e libera a VRAM |
| Prompt de imagem melhorado pelo LLM | ✅ | Com fallback para o texto original |
| Imagem no chat com Baixar / Abrir / Pasta | ✅ | Guardada no AssetStore, listada em Saídas |
| Voz (whisper.cpp) com instalação no primeiro clique | ✅ | Validado em máquina real: 1,9 s para 5 s de áudio (Whisper Small, CPU) |
| Anexos (texto, código, PDF, imagem, áudio) | ✅ | Arrastar e soltar; PDF via `pdf-extract` |
| Conversar com documentos (RAG local) | ✅ | PDF, TXT, MD e DOCX pelo diálogo nativo; trechos no SQLite; embeddings locais (Ollama ou llama.cpp); citações [D1] na resposta |
| Visão (imagem anexada → modelo com visão) | ✅ | Sem modelo de visão → cartão "Instalar e continuar" |
| Botão "Baixar" em blocos de código | ✅ | Diálogo no backend; só extensões de texto (allowlist) |
| Edição de imagem | ⏳ | Roteada, ainda não executada |
| Texto para voz (TTS) | ⏳ | |
| Busca COMMUNITY no Hugging Face | ⏳ | |

## Internet

| Item | Estado | Notas |
|---|---|---|
| Seletor Desligada / Limitada / Total | ✅ | No composer e em Privacidade; padrão desligada |
| Pesquisa Wikipedia (pt, en) | ✅ | Validada ao vivo |
| SearXNG local (opcional) | ✅ | Bloqueia resultados de rede privada |
| Leitura das páginas encontradas (Total) | ✅ | Só hosts públicos, limite de tamanho, texto puro |
| Fontes numeradas na resposta | ✅ | |
| Proteção contra prompt injection | 🟡 | Resultados delimitados como dados não confiáveis; não há filtro de conteúdo |
| Brave / Mojeek (chave do usuário no keychain) | ⏳ | DuckDuckGo HTML não é usado: os termos proíbem |

## Fases 3–5

| Item | Estado |
|---|---|
| Agentes, MCP, ferramentas de arquivo/terminal/navegador | ⏳ (PermissionsEngine pronto) |
| Acesso ao computador (computer use) | ⏳ |
| Conectores (Telegram, WhatsApp…) | ⏳ |
| Keychain do SO | ⏳ (ainda não há segredos) |
| Updater assinado, assinatura de código | ⏳ |

## Segurança (correções críticas, 2026-10-29)

| Item | Estado | Notas |
|---|---|---|
| Caminhos de arquivo só via diálogo nativo do backend | ✅ | Sem `dialog:*` nas capabilities; arrastar e soltar pelo evento nativo |
| Allowlist de extensões ao salvar código | ✅ | |
| Limite de tamanho de anexo durante a cópia | ✅ | |
| Catálogo remoto assinado (minisign) | 🟡 | Verificação pronta e testada; **chave e URL oficiais não configuradas**, então a atualização remota está desligada (fail-closed) |
| Allowlist de `extraArgs` do sd-cli | ✅ | No registry e de novo no `sd-cli` |

## Testes (2026-11-04, Linux x64)

| Suite | Resultado |
|---|---|
| `cargo test --workspace` | 175 passaram, 1 ignorado (chat real contra o Ollama) |
| `cargo clippy -D warnings`, `cargo fmt --check` | ok |
| Vitest | 25 passaram |
| ESLint, tsc, Prettier | ok |
| Real: pesquisa Wikipedia | ok |
| Real: instalação whisper.cpp + transcrição pt-BR | ok |
| Real: instalação stable-diffusion.cpp | ok (Vulkan, detecta a RTX 5090) |
| Real: geração de imagem | ver seção abaixo |

## Problemas conhecidos / limitações reais

- ⚠️ Chat contra o Ollama real não testado automaticamente nesta máquina (o usuário testou manualmente: funciona).
- ⚠️ Sem E2E automatizado da janela (WebDriver).
- ⚠️ O microfone depende da permissão do WebView: no Windows o WebView2 pede autorização; no Linux (WebKitGTK) pode ser negado sem aviso.
- ⚠️ macOS: não há binário oficial do whisper.cpp; é usado um `whisper-cli` no PATH (`brew install whisper-cpp`).
- Transcrição na CPU (build oficial sem GPU); suficiente para ditado, lenta para áudios muito longos.
- A estimativa de contexto não usa o tokenizer de cada modelo.
- A busca nos documentos compara todos os trechos da conversa na memória (no máximo 20 arquivos e 400 trechos por arquivo). Não há OCR. DOCX lê o texto de `word/document.xml`. Trechos com similaridade abaixo de 0,25 não entram no prompt. Sem um modelo de embeddings instalado, o arquivo fica aguardando e a resposta avisa que não usou o documento.
- O llama.cpp só gera embeddings se o `llama-server` já estiver no ar e responder em `/v1/embeddings`. O BURO não baixa GGUF de embeddings sozinho; a instalação guiada é pelo Ollama (`nomic-embed-text`, `bge-m3`).
- O classificador de intenção é por regras; frases ambíguas caem no chat.
- Instaladores sem assinatura (SmartScreen avisa).
- Atualização remota do catálogo desligada até o mantenedor configurar a chave minisign e a URL oficial (`docs/security.md`).
