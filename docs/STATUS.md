# STATUS

Última atualização: 2026-10-29 · versão 0.2.0 (em desenvolvimento) · Fases 0, 1 e boa parte da 2.

Legenda: ✅ implementado e testado · 🟡 parcial · ⏳ pendente · ⚠️ problema conhecido

## Fase 0 — Foundation

| Item | Estado | Notas |
|---|---|---|
| Monorepo (Cargo workspace + npm workspaces) | ✅ | 12 crates + app |
| Tauri 2 + React 19 + TS strict + Vite 7 | ✅ | |
| SQLite com migrations | ✅ | 2 migrations (meta de mensagens, pedidos pendentes) |
| Logging estruturado (`tracing`, JSON) | ✅ | |
| IPC tipado | ✅ | `shared-types` espelhado à mão |
| CI e release workflows | 🟡 | Escritos, **nunca executados** (push ao GitHub pendente) |
| Instaladores Windows (NSIS/MSI pt-BR) | ✅ | Sem assinatura de código |

## Fase 1 — Core local AI

| Item | Estado | Notas |
|---|---|---|
| HardwareProfiler | ✅ | Validado em máquina real (RTX 5090 Laptop 24 GB, CUDA CC 12.0, Vulkan) |
| Catálogo CURATED | ✅ | 34 modelos: chat, visão, código, imagem, voz. Tags/tamanhos/licenças dos novos verificados no registro Ollama |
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
| Volta rápida ao modelo de chat | ✅ | Logo após a imagem/vídeo, o modelo descarregado é recarregado em segundo plano com a mesma divisão GPU/RAM e o mesmo `num_ctx` |
| Geração de vídeo (Wan 2.2 TI2V 5B) | ✅ | sd-cli `vid_gen`, ~3 s em 832×480, saída WebM com player no chat; instalação automática + retomada. Validado em máquina real (RTX 5090 Laptop, Vulkan, Q4_K_M): 49 quadros 832×480 em 104 s, WebM de 1,5 MB que toca no webview |
| Prompt de imagem melhorado pelo LLM | ✅ | Com fallback para o texto original |
| Imagem no chat com Baixar / Abrir / Pasta | ✅ | Guardada no AssetStore, listada em Saídas |
| Voz (whisper.cpp) com instalação no primeiro clique | ✅ | Validado em máquina real: 1,9 s para 5 s de áudio (Whisper Small, CPU) |
| Anexos (texto, código, PDF, imagem, áudio) | ✅ | Arrastar e soltar; PDF via `pdf-extract` |
| Visão (imagem anexada → modelo com visão) | ✅ | Sem modelo de visão → cartão "Instalar e continuar" |
| Botão "Baixar" em blocos de código | ✅ | Recusa executáveis |
| Edição de imagem (img2img) | ✅ | Imagem anexada + pedido ("coloque uma capa nele") → modelo de imagem com `-i`/`--strength 0.65`, mantendo a proporção. Validado em máquina real: 12,8 s (Z-Image Turbo). O prompt é escrito pelo modelo de chat sem ver a foto |
| Ler respostas em voz alta | ✅ | Botão "Ouvir" com as vozes do sistema (Web Speech, local); voz e velocidade em Configurações → Áudio |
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
| Memória de longo prazo | ✅ | "lembre que…" / "esqueça que…"; tabela `memories` (migration 3), até 200 itens; entra no prompt do chat e do agente; Configurações → Memória |
| Roteamento com árbitro | ✅ | Regras primeiro; mensagens ambíguas que parecem ação vão a um classificador com o modelo carregado (exemplos few-shot, mesmo `num_ctx`): 7 de 8 corretas no teste real, ~0,3 s |
| Agente no PC: arquivos (listar, ler, buscar, criar, apagar → Lixeira), terminal (PowerShell/sh, 120 s), pesquisa e leitura de páginas | 🟡 Funciona com modelos Ollama que suportam ferramentas; todo passo passa pelo PermissionsEngine; escrever/executar pede aprovação (cartão Autorizar/Negar), apagar pede sempre; leitura liberada exceto pastas do sistema e de credenciais; auditoria em `audit_log`. Cenário E coberto por testes. Ainda não validado ponta a ponta no app |
| Navegador com capturas de tela | ✅ `web_screenshot`: Edge/Chrome headless com perfil descartável, só URLs públicas e internet "Total"; a captura aparece no cartão e vai para modelos com visão. Validado (7 s) |
| MCP | ⏳ |
| Acesso ao computador (computer use) | ⏳ |
| Conectores (Telegram, WhatsApp…) | ⏳ |
| Keychain do SO | ⏳ (ainda não há segredos) |
| Updater assinado, assinatura de código | ⏳ |

## Testes (2026-10-29, Windows 11 x64)

| Suite | Resultado |
|---|---|
| `cargo test --workspace --lib --tests` | 134 passaram, 1 ignorado |
| `cargo clippy -D warnings`, `cargo fmt --check` | ok |
| Vitest | 16 passaram |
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
- O árbitro de intenção depende do modelo de chat instalado; sem ele, valem só as regras.
- Recuperação: gerações e cartões interrompidos por travamento são fechados ao abrir; panics vão para o log; o agente reinicia o Ollama uma vez se ele cair.
- Instaladores sem assinatura (SmartScreen avisa).
