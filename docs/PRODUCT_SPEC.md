# BURO AI — especificação de produto

Este documento consolida as especificações do proprietário. Se houver conflito, vale a mais
recente. O que está implementado fica em `docs/STATUS.md`.

> Promessa: **"Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer."**
> O usuário vê um chat. O sistema vê hardware, modelos, capabilities, runtimes, ferramentas,
> agentes, permissões, downloads, memória e roteamento.

## Parte A — BURO Desktop (host)

1. **Experiência.** Um chat simples: sidebar de conversas, nova conversa, histórico, busca,
   composer com anexos e microfone, configurações, exportação e respostas em streaming.
   Identidade visual própria, sem copiar nenhum produto. Dark e light mode. Complexidade
   técnica (CUDA, GGUF, quantização, Ollama…) escondida por padrão, com uma área
   "Avançado".
2. **Princípio central.** O usuário não escolhe ferramentas. O CapabilityRouter separa a
   intenção do modelo que vai executá-la. Se faltar uma capability: analisa o hardware,
   recomenda o melhor modelo, mostra o tamanho e oferece "Instalar e continuar". Depois da
   instalação, executa o pedido original sem que o usuário precise repetir. Existe um modo
   "sempre automático".
3. **Primeira execução.** Detecta SO, arquitetura, CPU, RAM, GPUs (NVIDIA, AMD, Intel,
   Apple), VRAM ou memória unificada, disco e runtimes. Grava um HardwareProfile. Mostra
   "Recomendado para este computador" e depois as outras opções.
4. **Plataformas.** Windows x64/ARM64, Linux x64/ARM64 e macOS Apple Silicon. Adapters de
   hardware e runtime; nunca assumir CUDA.
5. **Stack.** Tauri 2, Rust, React, TS strict, Vite, TanStack Query, Zustand, SQLite com
   migrations. Segredos no keychain do SO, nunca em texto puro.
6. **Núcleo.** HardwareProfiler, Model Registry (CURATED versionado e atualizável + COMMUNITY
   via Ollama/Hugging Face, funcionando offline), ModelRecommendationEngine (seis níveis, de
   Excelente a Incompatível; parâmetros sozinhos não decidem), RuntimeAdapter (Ollama
   primeiro, llama.cpp, e depois MLX, ComfyUI, whisper.cpp, TTS, navegador), ModelLifecycle
   Manager (descarregar e carregar conforme a VRAM), DownloadManager (progresso, retomada,
   retry, cancelamento, checksum, disco, fila) e AssetStore.
7. **Multimodal.** Voz com whisper.cpp → LLM; TTS com adapter próprio; imagem com workflows
   internos (sem expor node graph); visão (o LLM com visão, ou um modelo de visão, ou
   recomendar e instalar).
8. **Web.** SearchProvider e BrowserProvider desacoplados. Mostrar as fontes e nunca fingir
   atualidade.
9. **Agentes.** LLM + Agent Runtime + Tools + Permissions. Ferramentas: arquivos, busca,
   navegador, HTTP, sandbox de código e de terminal, MCP. Computer use como capability
   separada.
10. **Permissões.** READ_ONLY, SAFE_ACTION, WRITE, DESTRUCTIVE e PRIVILEGED. Escopos:
    uma vez, esta conversa, sempre e negar. Ações perigosas nunca viram "sempre" por acidente.
    Pagamentos ficam bloqueados por padrão. Nada destrutivo roda só porque o LLM pediu.
11. **Conexões remotas.** ConnectorAdapter (Telegram, WhatsApp, Discord, …) com autenticação,
    allowlist, pairing, audit log e confirmação extra. Nenhuma porta pública por padrão.
12. **Configurações.** Geral, Modelos (Instalados e Descobrir, por categoria), Agentes,
    Conexões, Áudio, Privacidade e Avançado. O modo automático vem ligado por padrão.
13. **Privacidade e segurança.** Local-first. Telemetria só opt-in. Mostrar LOCAL ou CLOUD.
    Defense-in-depth: o frontend nunca executa shell; caminhos são validados; downloads
    sanitizados e verificados; origem dos modelos registrada; aviso para modelos community;
    proteção contra prompt injection; audit log.
14. **Exportação e updater.** Markdown, JSON e HTML. Updater oficial do Tauri com releases
    assinadas. Atualização do catálogo separada da atualização do app.
15. **Qualidade.** Testes de hardware, score, roteamento, permissões, parsing do registry,
    Ollama, downloads e chat. E2E de primeira execução, instalação, chat e reabertura.
    `docs/STATUS.md` sempre atualizado. Commits pequenos. Nunca dizer "feito" com o build
    quebrado.
16. **Cenários de aceitação.** A: instalação limpa → recomendar → instalar → "Olá". B: pedir
    imagem sem modelo → instalar → a imagem é gerada sozinha. C: áudio → transcrição → LLM.
    D: LLM ocupando a VRAM → descarregar → gerar a imagem sem crash. E: deletar arquivo via
    agente exige confirmação.
17. **Fases.** 0 foundation · 1 core local AI · 2 multimodal · 3 agentes · 4 conexões ·
    5 produção.

## Parte B — BURO Mobile (cliente remoto do iPhone)

1. **Papel.** O Desktop é o host e a fonte de verdade. O Mobile é cliente remoto: não baixa
   modelos grandes e não duplica a inferência. O Relay é independente, sem lógica de modelo,
   e não é a fonte de verdade.
2. **Stack.** Expo, React Native, TS strict e Expo Router, desenvolvidos a partir do Windows,
   com EAS Build para iOS (development build e, depois, TestFlight). Pacotes compartilhados:
   `packages/protocol`, `packages/shared-types` e `packages/design-tokens`. Não compartilhar
   componentes DOM com RN.
3. **Visual.** A mesma identidade do Desktop, adaptada ao iPhone: drawer de conversas, nova
   conversa, chat, anexos, microfone, configurações e status do host. A infraestrutura não
   aparece no chat.
4. **Conversas.** Sincronizadas nos dois sentidos, com streaming em tempo real. Cada evento
   tem `event_id`, `conversation_id`, `turn_id`, `timestamp` e `sequence_number`. Retomada a
   partir do último evento confirmado. IDs idempotentes, sem duplicar prompts.
5. **Pairing.** Configurações → Dispositivos → QR no Desktop; o iPhone escaneia; o Desktop
   pergunta "X deseja conectar". Identidade criptográfica persistente. Segredos no iOS
   Keychain e no keychain do desktop. Revogação pelo desktop.
6. **Conectividade.** Precisa funcionar em qualquer rede (Wi-Fi, 5G, NAT, CGNAT), sem IP fixo
   e sem port forwarding: Desktop e Mobile fazem conexão outbound WSS ao Relay. Criptografia
   ponta a ponta com protocolo auditado (nada de algoritmo próprio). No futuro, WebRTC direto
   com TURN.
7. **Presença.** "Notebook-Lucas · Online/Offline", versão, capabilities e tarefas, sem
   detalhes técnicos desnecessários.
8. **Chat, imagem e vídeo remotos.** O Desktop decide capability e modelo. O fluxo de
   instalação aparece no Mobile ("Instalar no computador e continuar"), com progresso real, e
   o pedido continua sozinho. Assets são entregues com segurança; vídeo começa pelo preview;
   o relay não guarda arquivos grandes.
9. **Atividade de agente.** Card inline ("Agente trabalhando · 00:42", screenshot, ação
   atual) com detalhes: timeline, ferramentas, terminal, arquivos, downloads, aprovações e
   resultados. Nunca mostrar o raciocínio privado. Eventos: TurnStarted, ProgressUpdated,
   ToolStarted/Progress/Completed, BrowserScreenshot, ComputerScreenshot,
   TerminalStarted/Output, FileChanged, DownloadStarted/Progress/Completed, ApprovalRequired,
   AssetCreated, TurnCompleted/Failed.
10. **Screenshots.** Autorizadas e otimizadas, uma por ação (Live View só no futuro). Nunca
    entram em log e só vão ao dispositivo autenticado.
11. **Aprovações remotas.** O PermissionsEngine do Desktop é a autoridade. A aprovação é
    vinculada a dispositivo, sessão, turno, ação e expiração, com anti-replay. Face ID para
    ações de risco alto.
12. **Arquivos e áudio.** Buscar, ver, enviar e baixar arquivos do host pelo protocolo
    autenticado, nunca por um servidor HTTP público. Voz gravada no iPhone e transcrita no
    host.
13. **Background e push.** O iOS suspende o app; a tarefa continua no host. Em fase própria,
    APNs avisa "tarefa concluída", "aprovação necessária" e erros. Ao reabrir, retoma pelo
    último `sequence_number`.
14. **Segurança obrigatória.** Pairing, revogação, transporte cifrado, identidade do
    dispositivo, armazenamento seguro, anti-replay, expiração de sessão, audit log, rate
    limit, checagem de permissões e nenhuma porta pública. Nunca aceitar shell remoto
    arbitrário.
15. **Protocolo.** Versionado (`protocol_version`), com negociação. Envelope: `message_id`,
    `device_id`, `host_id`, `conversation_id`, `turn_id`, `sequence_number`, `type`,
    `timestamp` e `payload`.
16. **Resiliência a testar.** Troca Wi-Fi↔5G, perda de internet, desktop reiniciado, mobile
    suspenso, relay reiniciado, mensagem duplicada, eventos fora de ordem e tarefa rodando com
    o celular offline.
17. **Fases.** Protocolo → relay → shell e pairing → chat → streaming e eventos → assets →
    atividade de agente e screenshots → aprovações e biometria → push e background. Branches e
    PRs separadas. CI valida o TS do mobile. EAS preparado; nada é publicado automaticamente
    na App Store. Credenciais da Apple só entram por interação do proprietário.
18. **Aceitação final.** No 5G: "Notebook-Lucas · Online" → pesquisar o driver da NVIDIA com o
    agente, vendo as screenshots → aprovar uma ação no celular → resposta no iPhone → "gere
    uma imagem baseada nisso" → gera ou instala e continua. Tudo parecendo uma única IA.
