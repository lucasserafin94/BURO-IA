# BURO AI — Product Specification

## Visão

BURO AI é um aplicativo desktop local-first que apresenta ao usuário uma interface de chat simples, enquanto internamente detecta hardware, administra modelos de IA, roteia capacidades, instala componentes necessários e executa ferramentas/agentes.

A promessa central do produto é:

> Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer.

## Princípios

1. **Interface simples:** chat, conversas recentes e configurações. Complexidade técnica fica oculta por padrão.
2. **Local-first:** conversas, arquivos e inferência permanecem locais sempre que possível. Uso de cloud deve ser explícito.
3. **Automático por padrão:** o usuário não precisa escolher manualmente modelo, runtime ou ferramenta para cada tarefa.
4. **Multimodelo:** texto, visão, imagem, voz, embeddings e agentes são capacidades diferentes e podem usar modelos/runtimes diferentes.
5. **Hardware-aware:** recomendações consideram GPU, VRAM/memória unificada, RAM, CPU, armazenamento, SO e runtimes disponíveis.
6. **Multiplataforma:** arquitetura preparada para NVIDIA, AMD, Intel e Apple Silicon em Windows, Linux e macOS.
7. **Seguro:** ações agentic passam por um mecanismo explícito de permissões e confirmação para operações sensíveis.

## Fluxo inicial

Na primeira execução, o BURO detecta o hardware e cria um `HardwareProfile`. Se nenhum modelo de chat estiver instalado, recomenda opções compatíveis e permite instalar pela própria interface. Após o download, inicia o chat sem exigir terminal ou conhecimento sobre quantização, GGUF, CUDA, ROCm, Metal ou runtimes.

## Capability Router

Cada solicitação é transformada em um `ExecutionPlan` com capacidades necessárias, por exemplo:

- `CHAT`
- `REASONING`
- `CODING`
- `TOOLS`
- `VISION`
- `IMAGE_GENERATION`
- `IMAGE_EDITING`
- `SPEECH_TO_TEXT`
- `TEXT_TO_SPEECH`
- `VIDEO_GENERATION`
- `EMBEDDINGS`
- `BROWSER_AGENT`
- `COMPUTER_USE`

Se uma capacidade já estiver instalada, o sistema a usa automaticamente. Se não estiver, consulta o registro de modelos, avalia compatibilidade com o hardware e oferece **Instalar e continuar**. A solicitação original deve ser retomada automaticamente após a instalação.

## Model Registry

O registro separa:

- **Curated:** modelos com metadados confiáveis e compatibilidade validada pelo projeto.
- **Community:** modelos descobertos em provedores suportados, como Ollama e Hugging Face, sem garantia de validação BURO.

Cada modelo registra capacidades, variantes, runtimes suportados, requisitos de hardware, tamanho, licença, origem e nível de confiança.

## Runtime abstraction

O restante da aplicação não deve depender diretamente de um runtime específico. A interface `RuntimeAdapter` deverá suportar operações como detectar, instalar, iniciar, parar, verificar saúde, listar modelos, carregar/descarregar e gerar/streamar respostas.

Adaptadores previstos:

- Ollama
- llama.cpp
- MLX
- ComfyUI
- whisper.cpp
- TTS
- Browser/Computer Agent

## Gerenciamento de memória

O sistema deve administrar o ciclo de vida dos modelos. Exemplo: se o LLM ocupa quase toda a VRAM e o usuário pede geração de imagem, o BURO pode descarregar temporariamente o LLM, carregar o modelo de imagem, gerar o resultado e restaurar o modelo principal.

## Agentes e permissões

Agente é tratado como `LLM + runtime agentic + tools + permissions`, não como apenas outro modelo.

Permissões previstas incluem leitura/escrita/exclusão de arquivos, shell, navegação, downloads, instalação de software, microfone e rede. Operações destrutivas ou privilegiadas exigem confirmação explícita.

## Conexões externas

A arquitetura deve permitir conectores futuros para Telegram, WhatsApp e outros canais, com pairing, allowlist, auditoria e políticas específicas para comandos remotos.

## UX

A interface deve ter identidade própria BURO e usar padrões familiares de chat sem clonar marcas, assets ou identidade visual proprietária de terceiros.

Elementos principais:

- sidebar com nova conversa, histórico e configurações;
- chat central com streaming;
- composer com texto, anexos e microfone;
- configurações de modelos, agentes, conexões, áudio, privacidade e avançado;
- modo automático habilitado por padrão.

## Fases

### Fase 0 — Foundation

Repositorio, Tauri 2, React/TypeScript, Rust core, SQLite, logging, IPC tipado, CI e documentação.

### Fase 1 — Core Local AI

Hardware profiler, model registry, recommendation engine, Ollama adapter, model manager, download pela UI, chat, streaming, conversas persistentes e onboarding.

### Fase 2 — Multimodal

Attachments, Whisper, visão, ComfyUI, geração de imagem, auto-install de capabilities e lifecycle manager.

### Fase 3 — Agents

Capability Router avançado, MCP, filesystem, browser, terminal sandbox e permissions engine.

### Fase 4 — Connections

Telegram, WhatsApp, comandos remotos e secure pairing.

### Fase 5 — Production

Installers, updater, releases assinadas, profiling, auditoria de segurança e documentação de produção.
