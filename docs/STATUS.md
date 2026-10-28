# STATUS

Última atualização: 2026-10-28 · versão 0.1.0 · Fases 0 e 1.

Legenda: ✅ implementado e testado · 🟡 parcial · ⏳ pendente · ⚠️ problema conhecido

## Fase 0 — Foundation

| Item | Estado | Notas |
|---|---|---|
| Monorepo (Cargo workspace + npm workspaces) | ✅ | `crates/*`, `apps/desktop`, `packages/shared-types` |
| Tauri 2 + React 19 + TS strict + Vite 7 | ✅ | |
| Núcleo Rust em crates separadas | ✅ | 9 crates + app |
| SQLite com migrations | ✅ | `PRAGMA user_version`, append-only, recusa schema futuro |
| Logging estruturado (`tracing`, JSON em arquivo) | ✅ | `BURO_LOG` para filtro |
| IPC tipado | ✅ | `shared-types` espelhado à mão (sem geração automática) |
| CI (format, lint, typecheck, testes, build 3 SOs) | 🟡 | Workflows escritos; **ainda não executados no GitHub** |
| Release workflow (tauri-action, rascunho) | 🟡 | Escrito; não executado. Sem assinatura |
| Documentação | ✅ | README, ARCHITECTURE, SECURITY, CONTRIBUTING, docs/* |

## Fase 1 — Core local AI

| Item | Estado | Notas |
|---|---|---|
| HardwareProfiler (SO, arch, CPU, RAM, GPU, VRAM, discos) | ✅ | Validado em Windows real (RTX 5090 Laptop, 24 GB, CUDA CC 12.0) |
| Backends reais (CUDA/ROCm/Vulkan/Metal/DirectML/CPU) | 🟡 | Windows validado em máquina real; Linux/macOS só por testes de parser |
| HardwareProfile persistido | ✅ | Tabela `hardware_profiles` (últimos 5) |
| Model Registry CURATED (JSON versionado, offline, update remoto) | ✅ | 20 modelos; update remoto exige URL configurada |
| Model Registry COMMUNITY (busca Ollama/HF) | ⏳ | Fase 2 |
| ModelRecommendationEngine | ✅ | 6 classificações, MoE por parâmetros ativos, disco, memória unificada |
| RuntimeAdapter + OllamaAdapter | ✅ | detect/start/stop/list/pull/cancel/delete/load/unload/ps/chat stream |
| LlamaCppAdapter | 🟡 | Chat via `llama-server` já em execução; sem download/gestão de modelos |
| Instalação do Ollama | 🟡 | Guiada (abre página oficial). Não instala silenciosamente, por decisão de segurança |
| Download com progresso, velocidade, ETA, cancelamento | ✅ | |
| Retry de download / retomada | ✅ | 3 tentativas com backoff. Retomada via blobs parciais do Ollama |
| Verificação de espaço em disco antes do download | ✅ | Tamanho real via manifesto do registro Ollama |
| Checksum | ✅ | sha256 verificado pelo Ollama, exibido como fase "Verificando integridade" |
| Fila de downloads | ✅ | Um por vez |
| Pausa de download | ⏳ | Cancelar + reiniciar retoma do ponto (blobs parciais); sem botão de pausa |
| Modo automático / seleção manual de modelo | ✅ | Global (Configurações) e por conversa (seletor no topo) |
| Chat com streaming | ✅ | `ipc::Channel`; raciocínio `<think>` recolhível |
| Parar geração | ✅ | Conteúdo parcial salvo como "interrompida" |
| Conversas persistidas (SQLite) e histórico ao reabrir | ✅ | Teste `history_survives_reopen` |
| Busca de conversas (título + conteúdo) | ✅ | |
| Renomear / excluir conversa | ✅ | |
| Exportar Markdown / JSON / HTML | ✅ | Diálogo nativo; caminho validado |
| Metadados por mensagem (modelo, runtime, tokens, latência, 1º token) | ✅ | Visíveis com "Mostrar detalhes" |
| Recuperação de falha de runtime no chat | ✅ | Reinicia o Ollama e tenta uma vez |
| Onboarding (hardware → runtime → modelo) | ✅ | |
| Configurações: Geral, Modelos (Instalados/Descobrir), Privacidade, Avançado | ✅ | |
| Configurações: Agentes, Conexões, Áudio | ⏳ | Telas marcadas "Ainda não implementado" |
| Dark/light mode | ✅ | Automático / claro / escuro |
| CapabilityRouter (intenção → plano) | 🟡 | Classificador por regras pt/en. Só capabilities de texto executam; as demais geram aviso honesto |
| PermissionsEngine | 🟡 | Implementado e testado; nenhum consumidor ainda (sem ferramentas) |
| Audit log | 🟡 | Download/remoção de modelo e exclusão de conversa |

## Fases 2–5

| Item | Estado |
|---|---|
| Anexos, whisper.cpp (STT), visão com imagem, ComfyUI, geração de imagem | ⏳ (botões de anexo/microfone desabilitados e rotulados) |
| Auto-install de capability + PendingExecution | ⏳ |
| ModelLifecycleManager (swap de VRAM entre modelos) | ⏳ (há `load/unload/ps` no adapter e o botão "Liberar memória") |
| Agentes, MCP, ferramentas, navegador, terminal sandbox | ⏳ |
| Conectores (Telegram/WhatsApp/Discord), pairing | ⏳ |
| Keychain do SO para segredos | ⏳ (nenhum segredo existe ainda) |
| Updater assinado, assinatura de código, crash reporting opt-in | ⏳ |

## Testes executados (2026-10-28, Windows 11 x64)

| Suite | Resultado |
|---|---|
| `cargo test --workspace` | 101 passaram, 1 ignorado (teste com Ollama real) |
| `cargo clippy --workspace --all-targets -- -D warnings` | sem avisos |
| `cargo fmt --all -- --check` | ok |
| `vitest run` | 14 passaram |
| `eslint --max-warnings 0`, `tsc` strict | ok |
| `tauri build` (release) | ok: NSIS 2,8 MB, MSI 3,7 MB |
| Smoke do binário de release | abre, migra o banco e detecta o hardware (log verificado) |

Cobertura por área: hardware (parsers nvidia-smi / registro do Windows / sysfs / macOS +
detecção real), score de modelos, roteamento, permissões (incluindo o cenário E), parsing
do registry, Ollama (descoberta, lista, pull com progresso, erro, cancelamento, chat
streaming, modelo inexistente, erro no meio do stream, recuperação após 500, delete,
manifesto), downloads (fila, retry, cancelamento, disco), persistência (reabrir mantém
histórico), exportação e store de streaming da UI.

## Problemas conhecidos / limitações reais

- ⚠️ **Não verificado contra um Ollama real nesta máquina.** Os testes de integração usam um
  servidor que imita a API documentada. O teste real (`real_ollama_chat`, ignorado por
  padrão) e o fluxo completo na UI (instalar modelo → "Olá" → resposta) precisam ser rodados
  manualmente.
- ⚠️ **Sem E2E automatizado da UI** (WebDriver/tauri-driver). Primeira execução, instalação
  e reabertura foram cobertas por testes de unidade e integração e por um smoke do binário,
  não por automação da janela.
- ⚠️ CI e release workflows **nunca rodaram**; podem precisar de ajustes no primeiro push.
- A VRAM de iGPUs Intel no Windows vem do registro e representa memória compartilhada
  (aparece como "unificada"). Ela não é usada para recomendação.
- Os tamanhos do catálogo são estimativas. O download usa o tamanho real do manifesto.
- O classificador de intenção é heurístico e pode errar em frases ambíguas. Nesse caso,
  o padrão seguro é cair no chat.
- `shared-types` é mantido à mão; uma mudança de tipo no Rust exige atualização manual.
- Instaladores não são assinados (o Windows SmartScreen vai alertar).
