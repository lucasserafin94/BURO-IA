# BURO IA

**Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer — no seu computador.**

O BURO é um aplicativo de desktop de IA local. Por fora, é um chat. Por dentro, ele detecta o
hardware, recomenda e baixa o modelo que cabe na máquina, gerencia os motores de execução e
encaminha cada pedido para a capacidade certa. CUDA, GGUF, quantização e Ollama ficam escondidos
por padrão; quem quiser os detalhes abre a área Avançado.

O modelo roda na sua máquina. Não há telemetria. A internet do chat começa desligada.

> **Versão 0.2.0.** Chat, imagem, voz, arquivos e internet opcional já funcionam.
> O que ainda falta está em [Status e roadmap](#status-e-roadmap) e em [docs/STATUS.md](docs/STATUS.md).

Os instaladores de Windows publicados em [v0.2.0](https://github.com/lucasserafin94/BURO-IA/releases/tag/v0.2.0)
foram gerados a partir do commit `6456a99`. Eles **não estão assinados** e **ainda não incluem**
as correções de segurança do código atual (diálogos de arquivo abertos só pelo backend e catálogo
remoto com assinatura minisign). Veja [Notas de segurança](#notas-de-segurança).

## O que o BURO faz hoje

Confirmado em [docs/STATUS.md](docs/STATUS.md), [docs/PRODUCT_SPEC.md](docs/PRODUCT_SPEC.md) e
[docs/architecture.md](docs/architecture.md):

- Detecta CPU, RAM, GPUs, VRAM, disco e backends (CUDA, ROCm, Vulkan, DirectML, Metal) e classifica a máquina.
- Recomenda modelos pelo encaixe real de memória, de **Excelente** a **Incompatível**. O número de parâmetros sozinho não decide.
- Instala modelos pela interface, com progresso, velocidade, tempo restante, retomada, verificação e cancelamento.
- Conversa em streaming, com raciocínio recolhível, Markdown e blocos de código. Dá para parar a resposta.
- Modo automático (o BURO escolhe o modelo) ou escolha manual, global ou por conversa.
- Guarda o histórico em SQLite. Busca, renomeia, exclui e exporta para Markdown, JSON e HTML.
- Painel lateral com ambiente, uso da janela de contexto, memória da GPU e saídas.
- **Imagens.** Um pedido como “crie uma imagem de…” instala o stable-diffusion.cpp e o modelo compatível (Z-Image Turbo ou FLUX.1 schnell). A imagem volta no chat, com Baixar, Abrir e a pasta. A memória da GPU é liberada quando a geração termina.
- **Voz.** O primeiro clique no microfone instala o whisper.cpp e um modelo de transcrição. A transcrição é local.
- **Arquivos.** Código, texto, PDF, imagem e áudio podem ser anexados ou arrastados para o chat. Imagem usa um modelo com visão; áudio passa pelo whisper.
- **Internet opcional**, desligada por padrão. Nos modos limitada e total, pesquisa na Wikipedia (e num SearXNG seu, se configurado) e mostra as fontes. O modo total também lê as páginas encontradas.
- Quando o modelo não cabe só na placa de vídeo, pode dividir o trabalho entre GPU e RAM. A divisão também aparece no painel, em Memória.
- Pedidos de capacidades que ainda não existem (agentes, controle do computador) são reconhecidos e respondidos com um aviso. Nada é simulado.
- Tema claro, escuro ou do sistema.

O llama.cpp entra como segundo motor de chat, e só se já houver um `llama-server` em execução. Download e gestão de modelos desse motor ainda não existem.

## Requisitos

### Para usar os instaladores 0.2.0

- **Windows 10 ou 11, 64 bits.** Estes instaladores são só x64. O produto prevê Windows ARM64, Linux e macOS, mas esta release não traz instalador para eles.
- **WebView2.** O `tauri.conf.json` não muda `webviewInstallMode`, então vale o padrão do Tauri 2 (`downloadBootstrapper`): se o runtime não estiver instalado, o instalador tenta baixá-lo e precisa de internet. No Windows 10 (atualização de abril de 2018 ou mais nova) e no Windows 11 ele costuma já vir no sistema.
- **Ollama**, para conversar. O próprio aplicativo abre a página oficial: <https://ollama.com/download>. Sem o Ollama não há chat. Imagem e voz usam motores próprios (stable-diffusion.cpp e whisper.cpp), instalados na primeira vez.
- **Memória.** O aplicativo classifica a máquina assim (`HardwareProfile::tier`):
  - 16 GB ou mais de VRAM dedicada: excelente para IA local.
  - 8 GB ou mais de VRAM, ou 32 GB ou mais de RAM: muito bom para IA local.
  - 4 GB ou mais de VRAM, ou 12 GB ou mais de RAM: bom para modelos compactos.
  - Abaixo disso: recursos limitados; use modelos pequenos.
- **Como a recomendação decide.** Cerca de 95% da VRAM dedicada entra no orçamento quando há CUDA, ROCm ou Metal (e Vulkan, no motor de imagem). Cerca de 70% da RAM é o uso confortável; 90% é o limite rígido. No processador, modelos com até cerca de 4,5 bilhões de parâmetros ativos são tratados como compatíveis; maiores ficam lentos. O disco precisa do tamanho do download mais uma margem de 5%. Modelos MoE usam os parâmetros ativos, não o total.
- **Placa de vídeo para imagens.** No Windows x64 o motor prefere Vulkan quando uma GPU dedicada reporta esse backend; se não houver, usa a build de CPU. O chat pelo Ollama usa CUDA, ROCm ou Metal, não Vulkan.

O passo a passo de quem vai só instalar está em [docs/INSTALACAO.md](docs/INSTALACAO.md).

### Download da 0.2.0

Rascunho da release (quem mantém o repositório precisa publicá-la para o link valer para todo mundo):

<https://github.com/lucasserafin94/BURO-IA/releases/tag/v0.2.0>

| Arquivo | SHA-256 |
|---|---|
| `BURO-AI_0.2.0_x64-setup.exe` | `31589a33330e189f91d2890ec438e1d07873e0e35b8f9629ecdbcb5a6d2fd2f2` |
| `BURO-AI_0.2.0_x64_pt-BR.msi` | `176ecd0c30d40ab96ff0e18b22eb542ddb1e8b95e7b561fb9ac3e37891868d27` |

Os dois arquivos estão sem assinatura de código. O Windows SmartScreen vai avisar. Como conferir o hash e seguir mesmo assim: [docs/INSTALACAO.md](docs/INSTALACAO.md).

## Começar a usar

1. Baixe o `.exe` (só para o seu usuário) ou o `.msi` (pt-BR).
2. Confira o SHA-256 e instale. O guia completo está em [docs/INSTALACAO.md](docs/INSTALACAO.md).
3. Na primeira abertura o BURO mostra o hardware, pede o Ollama se ele não estiver instalado e oferece um modelo de conversa recomendado para esta máquina.
4. Quando o download terminar, escolha **Começar a conversar**.

## Desenvolvimento

Pré-requisitos, como o CI e o [CONTRIBUTING.md](CONTRIBUTING.md) definem:

| Ferramenta | Versão |
|---|---|
| Rust | MSRV **1.85** (`rust-version` no `Cargo.toml`). O CI usa a toolchain **stable** com `rustfmt` e `clippy` |
| Node.js | **22** no CI (`.github/workflows/ci.yml`). O `package.json` aceita `>=20` |
| npm | o que acompanha o Node 22; o CI roda `npm ci` e por isso o `package-lock.json` é obrigatório |
| Windows | Visual Studio Build Tools 2022 (workload C++) e WebView2 |
| Linux | `libwebkit2gtk-4.1-dev` `libayatana-appindicator3-dev` `librsvg2-dev` `patchelf` `libssl-dev` |
| macOS | Xcode Command Line Tools |
| Ollama | opcional para compilar; necessário para conversar de verdade |

```bash
npm ci
npm run dev          # Vite + Tauri (script "dev" da raiz)
npm run build        # instaladores em target/release/bundle/ (script "build" da raiz)
```

O que o CI executa, na mesma ordem dos jobs:

```bash
npm ci
npm run format:check
npm run lint
npm run typecheck
npm run test
npm run build -w @buro/desktop
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

O job de build do aplicativo, em `apps/desktop`, termina com `npx tauri build` (no macOS, `npx tauri build --target aarch64-apple-darwin`).

Teste opcional contra um Ollama real, com um modelo já instalado:

```bash
BURO_OLLAMA_IT=1 BURO_OLLAMA_MODEL=qwen3:1.7b cargo test -p buro-runtime -- --ignored
```

Se o repositório estiver numa pasta sincronizada (OneDrive, Dropbox), defina `CARGO_TARGET_DIR` fora dela. No Windows, por exemplo, `%LOCALAPPDATA%\buro-target`.

## Estrutura

```
apps/desktop/            UI React + shell Tauri (src-tauri: comandos IPC)
crates/core              vocabulário compartilhado (Capability, RuntimeKind)
crates/hardware          HardwareProfiler
crates/model-registry    catálogo CURATED, cache offline e atualização remota assinada
crates/recommendation    ModelRecommendationEngine
crates/runtime           RuntimeAdapter + Ollama + llama.cpp
crates/model-manager     fila de downloads
crates/capability-router intenção → ExecutionPlan
crates/conversations     SQLite, migrations, exportação
crates/permissions       PermissionsEngine (ainda sem ferramentas de agente na UI)
crates/image             stable-diffusion.cpp (instalação verificada + geração)
crates/speech            whisper.cpp (instalação verificada + transcrição)
crates/web               pesquisa (Wikipedia, SearXNG) e leitura segura de páginas
packages/shared-types    contrato IPC em TypeScript
registry/models.json     catálogo CURATED versionado (34 modelos)
docs/                    arquitetura, registry, segurança, status, instalação
```

Ainda não existem, de propósito, os crates `agents`, `connectors` e `updater`. Eles entram nas fases 3 a 5.

## Status e roadmap

Última leitura de [docs/STATUS.md](docs/STATUS.md): versão 0.2.0, fases 0, 1 e boa parte da 2.

| Fase | Estado |
|---|---|
| 0 — Fundação (monorepo, Tauri 2, React, SQLite, CI) | feita; instaladores Windows sem assinatura |
| 1 — IA local (hardware, catálogo, recomendação, Ollama, chat, histórico) | feita; llama.cpp só conversa com um servidor já aberto |
| 2 — Multimodal e internet | imagem, voz, anexos, visão e pesquisa feitos; edição de imagem, TTS e busca no Hugging Face ainda não |
| 3 — Agentes, MCP, ferramentas e computer use | não começou; o motor de permissões já existe |
| 4 — Conectores (Telegram, WhatsApp, Discord) e keychain | não começou |
| 5 — Updater assinado e assinatura de código | não começou |

O cliente de iPhone descrito em [docs/PRODUCT_SPEC.md](docs/PRODUCT_SPEC.md) e [docs/remote/PROPOSAL.md](docs/remote/PROPOSAL.md) é uma proposta. Não há app mobile neste repositório.

## Notas de segurança

Detalhes em [SECURITY.md](SECURITY.md) e [docs/security.md](docs/security.md).

- Local-first. Sem telemetria. Conversas, anexos e configurações ficam no computador.
- O frontend não executa shell nem acessa o disco. No código atual as capabilities do Tauri são só `core:default`: diálogo, filesystem e opener não estão liberados para a webview.
- Abrir, salvar e exportar passa por um diálogo nativo aberto no backend. A interface manda no máximo um nome sugerido.
- “Baixar” de um bloco de código só grava extensões de texto de uma allowlist.
- Binários do whisper.cpp e do stable-diffusion.cpp e os pesos baixados são fixados por tamanho e SHA-256.
- A internet do chat começa desligada. Pesquisa só em hosts públicos.
- O catálogo embutido funciona offline. Atualização remota só é aceita com assinatura **minisign** da chave embutida no binário. Enquanto `OFFICIAL_REMOTE` estiver vazio, a atualização fica desligada e a tela Avançado avisa que o aplicativo usa o catálogo embutido.
- Os instaladores **0.2.0 não têm assinatura Authenticode**. O SmartScreen avisa. Eles também foram compilados antes das correções de diálogo e de catálogo assinado.

## Licença

Licença: ainda não definida — todos os direitos reservados.

Não há arquivo de licença no repositório. Nada aqui é colocado em domínio público nem sob MIT, Apache ou outra licença até o proprietário escolher uma.
