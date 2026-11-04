# Arquitetura do BURO AI

> "Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer."

O usuário vê **um chat**. O sistema vê hardware, modelos, capabilities, runtimes, downloads,
roteamento e permissões. Este documento descreve como essas peças se encaixam.

## Visão geral

```
┌──────────────────────── apps/desktop (Tauri 2) ─────────────────────────┐
│  React + TS (UI)                                                         │
│   Onboarding · Chat · Configurações                                      │
│   TanStack Query (estado assíncrono) · Zustand (estado de UI/stream)     │
│        │  invoke() tipado (src/lib/ipc.ts)   ▲ Channel<ChatEvent>        │
│        ▼                                     │ evento buro://download    │
│  src-tauri: comandos (commands/*) ── AppState ───────────────────────────│
└────────┬──────────────┬──────────────┬──────────────┬───────────────────┘
         │              │              │              │
   capability-router  recommendation  model-manager  conversations (SQLite)
         │              │              │                    │
         │              │              │                    └── rag (trechos, cosseno, escape)
         │        model-registry   runtime (RuntimeAdapter)
         │              │              ├── OllamaAdapter  → HTTP localhost:11434
         │          hardware           └── LlamaCppAdapter → llama-server (OpenAI API)
       core (Capability, RuntimeKind, Locality)          permissions (motor de decisão)
```

Regra central: **o frontend nunca executa nada**. Toda ação passa por um comando Rust, que
valida a entrada e chama o subsistema certo. O frontend não tem permissões de shell nem de
filesystem; a única permissão de plugin é o diálogo nativo "Salvar como" usado na exportação.

## Crates

| Crate | Responsabilidade | Depende de |
|---|---|---|
| `buro-core` | Vocabulário compartilhado: `Capability`, `RuntimeKind`, `Locality` | — |
| `buro-hardware` | `HardwareProfiler`: SO, arquitetura, CPU, RAM, GPUs, VRAM, discos, backends | sysinfo |
| `buro-model-registry` | `ModelDescriptor`, catálogo CURATED embutido, cache offline e atualização remota assinada (minisign) | core |
| `buro-recommendation` | `ModelRecommendationEngine`: pontua modelos contra o hardware real | core, hardware, registry |
| `buro-runtime` | Trait `RuntimeAdapter` + `OllamaAdapter` + `LlamaCppAdapter` | core |
| `buro-model-manager` | Fila de downloads: progresso, velocidade/ETA, retry, cancelamento, checagem de disco | runtime |
| `buro-capability-router` | Mensagem → `ExecutionPlan` (capabilities, passos, faltantes) | core |
| `buro-conversations` | SQLite + migrations: conversas, mensagens, execuções, settings, audit log, exportação | — |
| `buro-permissions` | `PermissionsEngine`: risco, escopos de concessão, decisões | — |
| `apps/desktop/src-tauri` | Shell Tauri: comandos IPC, estado, logging, ciclo de vida | todos |

Estrutura pedida que **ainda não existe como crate** (deliberadamente, para evitar crates
vazias): `agents`, `connectors`, `updater`. Elas entram nas fases 3–5 (ver `docs/STATUS.md`).

## Fluxos principais

### Primeira execução

1. `get_settings` → `onboardingCompleted = false` → tela de onboarding.
2. `get_hardware_profile(refresh=true)` → `HardwareProfiler::detect()` (em `spawn_blocking`)
   → persistido na tabela `hardware_profiles`.
3. `get_runtime_status` → `OllamaAdapter::detect()` procura o executável (PATH + locais
   conhecidos por SO) e testa `GET /api/version`.
   - não instalado → botão abre a página oficial de download (URL fixa no adapter);
   - instalado e parado → `start_runtime` executa `ollama serve` sem janela e aguarda saúde.
4. `get_recommendations(CHAT)` → engine retorna o recomendado + outras opções.
5. `start_model_download` → tamanho real via manifesto do registro Ollama → checagem de disco
   → `DownloadManager` → `POST /api/pull` em streaming → eventos `buro://download`.
6. Concluído → "Começar a conversar" grava `onboardingCompleted = true`.

### Mensagem de chat

```
send_message(conversationId, text, model?, Channel)
  ├─ grava mensagem do usuário (e título da conversa)
  ├─ installed_models() em todos os runtimes ativos (inicia o Ollama sob demanda)
  ├─ available = capabilities dos modelos instalados ∩ capabilities implementadas
  ├─ CapabilityRouter::plan() → ExecutionPlan
  │    ├─ faltando algo não implementado → mensagem "notice" honesta, nada é executado
  │    └─ só WEB_SEARCH faltando → aviso "pode estar desatualizado" + chat
  ├─ select_model(): manual → modelo escolhido; automático → especialista da capability
  │   primária (ex.: CODING) e depois melhor encaixe no hardware
  ├─ grava placeholder do assistente (status streaming) → evento Started
  ├─ RuntimeAdapter::chat_stream → eventos Delta; conteúdo parcial salvo a cada 1,5 s
  │    └─ runtime caiu (NotRunning) → reinicia e tenta 1 vez
  └─ grava conteúdo final + Execution (modelo, runtime, tokens, latência, 1º token, erro)
       → evento Finished / Failed
```

O plano separa **intenção** (o que o usuário quer) de **modelo** (quem executa). O router
nunca cita modelos; quem escolhe o modelo é `select_model` com base no registry e no
hardware.

Mensagens que ficaram `streaming` porque o app fechou à força são marcadas como
`cancelled` na inicialização (`Store::recover_interrupted`).

## Runtime abstraction

`RuntimeAdapter` define `detect / install_url / start / stop / health_check / list_models /
loaded_models / pull_model / delete_model / load_model / unload_model / chat_stream /
capabilities`. Os métodos que um runtime não suporta retornam `RuntimeError::Unsupported`,
e a UI consulta `capabilities()` antes de oferecer a ação.

- **OllamaAdapter**: API HTTP documentada (`/api/version`, `/api/tags`, `/api/ps`,
  `/api/pull`, `/api/delete`, `/api/chat`, `/api/generate` com `keep_alive` para
  carregar/descarregar). Respeita `OLLAMA_HOST`. Modelos de raciocínio: o campo `thinking`
  é convertido em blocos `<think>…</think>`, que a UI recolhe.
- **LlamaCppAdapter**: conversa com um `llama-server` já em execução (SSE OpenAI-compatível,
  `BURO_LLAMACPP_URL`). Download e gestão de modelos para llama.cpp ainda não existem.

O `stop()` só encerra servidores que **o BURO iniciou**; o Ollama do usuário nunca é morto.
Ao sair do app, o servidor gerenciado é encerrado, para o app continuar leve.

## Recomendação

Cada variante de cada modelo com a capability pedida é avaliada assim:

1. **Orçamento de memória.** GPU com backend acelerado real (CUDA, ROCm ou Metal): 95% da
   VRAM dedicada, ou a parcela utilizável da memória unificada (75% da RAM no Apple
   Silicon). RAM: 70% utilizável, 90% como limite rígido.
2. **Posicionamento.** O modelo pode caber inteiro na GPU (*Excelente* se usar ≤ 85% do
   orçamento, senão *Boa*), ficar híbrido entre GPU e RAM (*Compatível* ou *Lenta*), rodar
   só na CPU (*Compatível* se tiver ≤ 4,5 B parâmetros ativos, senão *Lenta*), ficar no
   limite (*Não recomendada*) ou não caber (*Incompatível*).
3. **Disco.** Se o download × 1,05 for maior que o espaço livre, a variante é *Incompatível*.
   Modelos já instalados não sofrem essa penalidade.
4. **Pontuação.** Base da classificação + qualidade editorial × peso, menos uma penalidade
   por parâmetros ativos fora da GPU, mais um bônus para Q8 inteiro na GPU e para modelos
   já instalados.

Modelos MoE usam **parâmetros ativos**, não totais. Por isso o número de parâmetros sozinho
nunca define a compatibilidade (há um teste unitário cobrindo isso).

## Persistência

Um único `buro.db` (SQLite em modo WAL) fica na pasta de dados do app. As migrations são
uma lista append-only em `crates/conversations/src/migrations.rs`, versionada por
`PRAGMA user_version`. Um banco de versão futura é recusado e nunca corrompido.

Tabelas: `conversations`, `messages`, `attachments`, `executions`, `tool_calls`,
`generated_assets`, `settings`, `hardware_profiles`, `audit_log`,
`conversation_documents` e `document_chunks`. `attachments` guarda os arquivos de uma
mensagem. `conversation_documents` guarda os documentos indexados da conversa; os vetores
ficam em `document_chunks.embedding` (BLOB de `f32` little-endian). `tool_calls` ainda não
é preenchida.

**Segredos nunca vão para o SQLite.** Na Fase 1 nenhum segredo é necessário. Quando houver,
serão guardados no keychain / Credential Manager do SO (ver `docs/security.md`).

## IPC tipado

- Rust: structs `serde(rename_all = "camelCase")`. Os erros são sempre
  `CommandError { code, message }`.
- TS: `packages/shared-types/src/index.ts` espelha esses tipos, e `src/lib/ipc.ts` é o único
  lugar que chama `invoke`.
- O streaming de chat usa `tauri::ipc::Channel` (ordenado, por chamada). O progresso de
  download usa um evento global (`buro://download`) para alcançar todas as telas.

## Logging

`tracing` com duas camadas: stdout legível e arquivo JSON diário (`buro.log` na pasta de logs
do app). O filtro vem de `BURO_LOG` (padrão `info`). Conteúdo de mensagens e segredos não são
logados.

## Plataformas

| Plataforma | Detecção de GPU | Backends reportados |
|---|---|---|
| Windows x64/ARM64 | `nvidia-smi` + registro de classe de vídeo (`qwMemorySize`, VRAM real > 4 GB) | CUDA (CC ≥ 5.0), Vulkan (se `vulkan-1.dll`), DirectML |
| Linux x64/ARM64 | `nvidia-smi` + `/sys/class/drm/*` (`mem_info_vram_*`) | CUDA, ROCm (`/dev/kfd` + ROCm), Vulkan (se `libvulkan.so.1`) |
| macOS Apple Silicon | `system_profiler SPDisplaysDataType -json` | Metal, memória unificada |
| Qualquer | — | CPU (sempre disponível como fallback) |

Os backends só são reportados quando há evidência concreta (a ferramenta do driver
respondeu, a biblioteca existe ou a plataforma garante). O nome comercial da GPU sozinho
não basta.

## Fase 2: multimodal, internet e retomada de pedidos

```
mensagem (+ anexos) ──► orchestrate()
   │  kinds dos anexos (Documento / Imagem / Áudio) entram no CapabilityRouter
   ├─ falta capability instalável (IMAGE_GENERATION, VISION, SPEECH_TO_TEXT)?
   │     → PendingExecution + mensagem "installRequired" (cartão com recomendado e opções)
   │     → instalação automática se "Instalar automaticamente" estiver ligado
   ├─ IMAGE_GENERATION → image::run_image_generation
   │     prompt reescrito pelo LLM → libera VRAM do Ollama se não couber (Cenário D)
   │     → sd-cli (processo filho; VRAM é devolvida ao terminar) → AssetStore → mensagem "image"
   └─ chat
         WEB_SEARCH (internet ligada) → web::research → contexto delimitado + fontes [n]
         anexos: texto/código/PDF → contexto; imagem → `images` do Ollama; áudio → whisper
         documentos da conversa → embedding da pergunta → cosseno top-k → bloco
         `<dados_documento>` com o texto escapado e citações [D1]
```

**Documentos da conversa.** O botão "Documentos" abre o diálogo nativo no backend
(PDF, TXT, Markdown, DOCX). O caminho não vem da UI. O `PermissionsEngine` trata a
escolha como leitura `Once` daquele arquivo; em seguida o arquivo é copiado para a pasta
do BURO com limite de 50 MB. O texto é extraído, partido em trechos com sobreposição e
embedado por um modelo local (`EMBEDDINGS` no catálogo: Nomic Embed Text, leve; BGE-M3,
melhor em português). A indexação pode ser cancelada. Na mensagem seguinte, os trechos
mais próximos entram no prompt como dado não confiável, e a resposta mostra as citações.

**Retomada.** Quando um download termina, o *sink* do `DownloadManager` só envia a referência
instalada para um canal. O `resume::worker` é uma tarefa única, criada no `setup`. Ele vê as
capabilities do modelo e chama `image::resume_pending` ou `chat::resume_chat_pending`. O
resultado aparece na conversa pelo evento global `buro://chat-event`. Esse desenho evita
recursão entre "instalar" e "retomar", e os pedidos continuam pendentes mesmo depois de
reiniciar o app (`recover_interrupted` os devolve à fila).

**Motores nativos.** `buro-image` (stable-diffusion.cpp) e `buro-speech` (whisper.cpp)
fixam um release upstream. Nome, tamanho e sha256 de cada pacote ficam no código. O
download é verificado e retomável (`buro_model_manager::http`). A extração recusa entradas
que escapam do diretório (zip-slip / tar traversal), e os modelos são arquivos fixados por
sha256 no catálogo.

**Internet.** `buro-web` oferece `SearchProvider`s permitidos para apps distribuídos
(Wikipedia e SearXNG do usuário) e `fetch_page_text`, que só aceita hosts públicos HTTP(S),
tem limite de tamanho e devolve texto puro. O modo "Limitada" só pesquisa. O modo "Total"
também lê as páginas encontradas.
