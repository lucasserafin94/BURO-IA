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
| Botão "Baixar" em blocos de código | ✅ | Diálogo no backend; só extensões de texto (allowlist) |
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

| Item | Estado | Notas |
|---|---|---|
| Skills (catálogo + criadas pelo usuário) | ✅ | 10 skills oficiais escolhidas por regras (não pelo modelo): YouTube, ler página, abrir site, resumo de documento, tradutor, revisor, e-mails, posts, explicar simples, revisor de código. Aba Skills: ativar, criar, editar, apagar. Requisito faltando → aviso com correção em um clique |
| YouTube: resumo e transcrição | ✅ | Navegador do BURO abre o vídeo, recusa cookies, abre "Mostrar transcrição" com cliques reais e lê o texto (validado: 34 mil caracteres). Transcrição completa salva em arquivo junto da resposta; sem legendas → resposta pelo título/descrição avisando |
| Textos longos em janelas pequenas | ✅ | Leitura em partes (anotações por parte, depois resumo), mesmo `num_ctx` do chat. Validado com Llama 3.2 3B em 8k: resumo correto de um vídeo de 34 mil caracteres em ~13 s |
| Tarefas e lembretes | ✅ | Criados por regras no chat ou na tela Tarefas ("me lembre amanhã às 9h…", "todo dia às 8h…", "a cada 2 horas…", "dias úteis"); agendador com notificação, mensagem na conversa e Telegram. Pedidos agendados passam pelo fluxo normal. O BURO precisa estar aberto |
| Telegram | ✅ código / ⏳ validação | Token no cofre de senhas do sistema; só conexões de saída; pareamento por código de 6 dígitos (10 min); aprovações do agente por botões; imagens/vídeos como mídia. Não testado com um bot real (precisa do token do usuário) |
| WhatsApp | ❌ não planejado como está | API oficial exige servidor público e conta empresarial; alternativas violam os termos |
| Discord | ⏳ | |
| Navegador do BURO (DevTools) | ✅ | Janela visível do Edge/Chrome com perfil próprio, porta de controle só em 127.0.0.1. Ler (texto + elementos numerados), clicar e digitar de verdade, rolar, voltar. Validado em página real e no YouTube |
| Painel Navegador | ✅ código | Visão ao vivo da janela, barra de endereço, cliques e digitação do usuário; abre sozinho quando o agente ou uma skill usa o navegador |
| Instalar o Ollama com um clique | ✅ Windows | Baixa o instalador oficial (ollama.com), executa só com assinatura digital válida da Ollama Inc. (conferida; arquivo sem assinatura é recusado) e instala em silêncio, com progresso. Mac/Linux: página oficial de download |
| Abrir programas instalados | ✅ | "abra o app NVIDIA", "abra a calculadora": busca no Menu Iniciar (Get-StartApps) e abre pela entrada do menu, por regras, sem shell. Validado com o NVIDIA App. Só Windows |
| Agente no PC | 🟡 | Arquivos (listar, ler, buscar, criar, apagar → Lixeira), terminal (120 s), web e navegador; tudo pelo PermissionsEngine; clicar/digitar em sites e escrever/executar pedem aprovação; apagar pede sempre; auditoria. Modelos pequenos usam ferramentas com menos precisão |
| Memória de longo prazo | ✅ | "lembre que…" / "esqueça que…"; Configurações → Memória |
| Roteamento com árbitro | ✅ | Regras → skills → árbitro com o modelo carregado (few-shot). Real: 7/8 com Nemotron 30B, 8/8 com Llama 3.2 3B, ~30–300 ms |
| Prompt para modelos pequenos | ✅ | Regras curtas e lista de capacidades com "como pedir"; validado com Llama 3.2 3B |
| Keychain do SO | ✅ | Windows Credential Manager / Keychain / keyring do kernel (Telegram) |
| MCP | ⏳ | |
| Transcrever arquivos de vídeo anexados | ⏳ | Precisa extrair o áudio (ffmpeg); hoje só links do YouTube |
| Updater assinado, assinatura de código | ⏳ | |

## Segurança (correções críticas, 2026-10-29)

| Item | Estado | Notas |
|---|---|---|
| Caminhos de arquivo só via diálogo nativo do backend | ✅ | Sem `dialog:*` nas capabilities; arrastar e soltar pelo evento nativo |
| Allowlist de extensões ao salvar código | ✅ | |
| Limite de tamanho de anexo durante a cópia | ✅ | |
| Catálogo remoto assinado (minisign) | 🟡 | Verificação pronta e testada; **chave e URL oficiais não configuradas**, então a atualização remota está desligada (fail-closed) |
| Allowlist de `extraArgs` do sd-cli | ✅ | No registry e de novo no `sd-cli` |

## Testes (2026-10-29, Windows 11 x64)

| Suite | Resultado |
|---|---|
| `cargo test --workspace --lib --tests` | 211 passaram (+ testes reais `--ignored`: navegador, YouTube, navegador após travamento, Menu Iniciar) |
| `cargo clippy -D warnings`, `cargo fmt --check` | ok |
| Vitest | 26 passaram |
| ESLint, tsc, Prettier | ok |
| Real: pesquisa Wikipedia | ok |
| Real: instalação whisper.cpp + transcrição pt-BR | ok |
| Real: instalação stable-diffusion.cpp | ok (Vulkan, detecta a RTX 5090) |
| Real: geração de imagem | ver seção abaixo |
| **Real, na janela do app** (DevTools do WebView2 + `BURO_DATA_DIR`) | 25 pedidos reais digitados no chat: conversa, conta, código, tradução, revisão, e-mail, memória, lembretes, tarefas, pedido vago, data, avisos de internet, pasta Documentos (OneDrive), imagem anexada, geração de imagem, página real, site inexistente, YouTube, pesquisa |
| — Llama 3.2 3B, internet desligada | 21/21 (limite do modelo: erra fatos que não sabe, com aviso de que pode estar desatualizado) |
| — Qwen 3.8 27B, internet desligada | 21/21, respostas em 1–8 s |
| — Imagem anexada (visão) | descrição correta em 7 s, sem loop de instalação |

## Problemas conhecidos / limitações reais

- ⚠️ Os testes da janela (`scripts/e2e`) são um roteiro local (DevTools do WebView2), ainda fora do CI. Telegram não foi testado com um bot real.
- ⚠️ Pesquisa: Wikipedia (e o SearXNG do usuário) não traz notícias do dia; sem SearXNG, perguntas sobre fatos muito recentes podem ficar sem resposta (o modelo diz que os resultados não respondem). Buscadores que proíbem uso automatizado não são usados.
- ⚠️ Modelos de 3B: seguem o fluxo (skills, tarefas, avisos são por regras), mas erram fatos e revisões de texto mais difíceis.
- ⚠️ O microfone depende da permissão do WebView: no Windows o WebView2 pede autorização; no Linux (WebKitGTK) pode ser negado sem aviso.
- ⚠️ macOS: não há binário oficial do whisper.cpp; é usado um `whisper-cli` no PATH (`brew install whisper-cpp`).
- Transcrição na CPU (build oficial sem GPU); suficiente para ditado, lenta para áudios muito longos.
- A estimativa de contexto não usa o tokenizer de cada modelo.
- O árbitro de intenção depende do modelo de chat instalado; sem ele, valem só as regras.
- Recuperação: gerações e cartões interrompidos por travamento são fechados ao abrir; panics vão para o log; o agente reinicia o Ollama uma vez se ele cair.
- Instaladores sem assinatura (SmartScreen avisa).
- Atualização remota do catálogo desligada até o mantenedor configurar a chave minisign e a URL oficial (`docs/security.md`).
