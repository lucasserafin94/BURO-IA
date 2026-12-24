# Changelog

Formato baseado em [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/).

## [Unreleased]

### Adicionado
- O agente pode procurar e ler as suas outras conversas, com a sua autorização. Conversas marcadas "Só local" só aparecem para outra conversa "Só local", e contatos do WhatsApp nunca têm esse acesso.
- O agente pode investigar muitos arquivos numa leitura à parte, que só lê, e trazer só a conclusão para a conversa.
- Servidor local: outros programas podem transcrever áudio (`/v1/audio/transcriptions`) e gerar voz (`/v1/audio/speech`) com os motores de voz do BURO, no formato da OpenAI.
- Servidor local: "Respostas ao mesmo tempo" (1 a 4, padrão 1). Com mais de uma, o chat do BURO não espera os outros programas nem perde o que já leu. Experimental, ainda não medido.
- Servidores MCP remotos: "Entrar pelo navegador" abre a página de login do próprio servidor. A senha não passa pelo BURO, e o login fica no cofre do sistema.
- Tarefas que começam quando chega um arquivo numa pasta: "quando chegar um PDF em Downloads, faça um resumo" ou "vigie a pasta Entrada e me avise".

### Alterado
- Servidor local: `keep_alive` com um tempo ("5m", 300) agora é respeitado, até o limite que você escolheu para liberar a placa. Antes só 0 funcionava.
- Servidor local: se outro modelo está respondendo, o pedido espera até 1 minuto e recebe o aviso para tentar de novo (503 com `Retry-After`), em vez de ficar preso até 10 minutos.

### Corrigido
- Um servidor MCP remoto adicionado sem token agora conecta: o campo dizia "opcional", mas o BURO recusava.

## [0.6.0] — 2026-12-24

### Adicionado
- Regenerar e Editar não apagam mais o que havia: use as setas ‹ 2/3 › embaixo da resposta para ver as outras versões.
- Se a nova resposta falhar sem escrever nada, a anterior volta sozinha, e o texto que você editou vai para a caixa de mensagem.
- A busca de conversas encontra palavras com ou sem acento, mostra o trecho e abre a conversa naquela mensagem.
- Ctrl+K (⌘K no Mac) abre uma caixa para achar conversas, comandos e configurações pelo teclado.
- A Ajuda ganhou uma lista de atalhos do teclado.
- Em conversas com projeto, o agente agora roda as verificações que o projeto já tem (testes, lint, tipos e compilação), com a sua autorização.
- Quando o agente muda código, a resposta mostra "Verificado", "Falhou na verificação" ou "Não verificado", conforme o que rodou de verdade.
- Se o agente salvar um arquivo JSON ou TOML do projeto com erro, ele é avisado na hora, com a linha do erro, para corrigir.
- Outros programas podem instalar modelos do catálogo pelo servidor local, se você permitir em Configurações → Servidor local (desligado por padrão).
- Quando um programa pede para apagar um modelo, o BURO pergunta a você toda vez; sem resposta em 2 minutos, nada é apagado.
- Novo comando `buro` para usar os modelos no terminal: conversar, listar, carregar, tirar da memória, instalar e apagar. O comando pronto para copiar está em Configurações → Servidor local.
- O BURO agora usa skills no formato SKILL.md, o mesmo do Claude Code e do Codex: encontra as que já estão no computador e no projeto aberto, e importa outras de uma pasta ou de um .zip.
- Skills de fora começam sempre desativadas. Você vê a descrição, o texto e a pasta antes de ativar, e se o texto mudar o BURO pede para ver de novo.
- Depois que a IA lê uma skill de fora, o BURO pede sua autorização para cada ação que muda algo ou usa a internet, mesmo com "Autorizar tudo".
- Se você pedir uma skill de fora junto com um arquivo anexado e a resposta não puder usá-la, o BURO avisa e diz como fazer.
- O aviso do cartão de autorização ficou mais claro: diz que a IA leu um texto de fora que pode dar ordens a ela.
- O código das respostas agora aparece colorido, e as fórmulas matemáticas aparecem desenhadas. Tudo funciona sem internet.
- Os menus funcionam pelo teclado: setas, Início e Fim, ou a primeira letra. Esc fecha e volta para o botão.
- Esc fecha as Configurações, a prévia de documentos, as ramificações e a confirmação de link.
- Textos e avisos ficaram mais fáceis de ler nos temas claro e escuro, e o verde saiu das telas que mostram mudanças em arquivos.
- Leitores de tela avisam quando a resposta termina e quando algo dá errado, sem ler cada pedaço nem o relógio.
- Conversas longas ficam mais leves enquanto uma resposta está sendo escrita.
- Cópias de segurança das conversas, uma por dia e uma antes de cada atualização, com recuperação guiada se o banco estragar.
- Agente: leitura de arquivos longos até o fim, várias edições de uma vez, busca por expressão, terminal de até 30 minutos com código de saída, e as linhas da mudança no cartão de autorização.
- Desfazer também para arquivos fora de um projeto.
- API local: níveis de raciocínio, `GET /v1/models/{id}`, embeddings em base64 e capacidades reais de cada modelo.
- "Continuar" quando o limite de tamanho corta a resposta, velocidade medida pelo motor e porcentagem ao ler a conversa.
- Links e fontes abrem no navegador, com confirmação do site. Rascunhos por conversa.

### Corrigido
- O agente às vezes não recebia as ferramentas de editar e de terminal, não podia reler um arquivo depois de mudá-lo e perdia tarefas longas.
- Abrir o BURO duas vezes podia mexer no mesmo banco; uma tarefa agendada podia cancelar a resposta em andamento.
- Arquivos criados pelo agente não apareciam em "Saídas" nem chegavam à conferência de tarefas delegadas.
- API local: uma resposta interrompida no meio terminava como se estivesse completa.
- Duas mudanças de configuração ao mesmo tempo podiam se desfazer.
- Um download que perdia a conexão várias vezes era abandonado mesmo avançando.
- No Telegram, a mensagem seguinte de uma conversa podia ficar sem resposta.
- Uma atualização automática não fecha mais o BURO no meio de uma resposta ou tarefa: baixa e espera.
- "Parar" funciona também enquanto uma conversa guardada espera o motor.
- A conversa aberta por um aviso mostra todas as mensagens, e excluir uma conversa apaga também o texto do Canvas.
- Em PCs com duas placas, o plano de memória somava as duas e o modelo falhava ao carregar.

### Segurança
- Restaurar uma cópia antiga das conversas não religa celulares e chats que tinham sido removidos.
- A conferência na nuvem só recebe o texto de um arquivo que ainda está como o agente deixou.
- Uma chamada de ferramenta escrita como texto só ganha segunda chance quando dá para provar que não veio de um arquivo lido.

## [0.5.1] — 2026-12-07

### Corrigido
- "Procurar versão nova do motor" falhava com "403 Forbidden" quando a internet chegava ao limite de consultas por hora do GitHub. Agora a resposta fica guardada por uma hora, serve também para instalar, e sem ela o BURO diz em quantos minutos tentar de novo.
- Uma versão do motor com arquivos ainda subindo não é mais oferecida: entra a anterior, completa.

## [0.5.0] — 2026-12-06

### Adicionado
- Projetos de código: pasta ligada à conversa, mudanças linha a linha, Desfazer e terminal do projeto.
- Documentos de verdade (Word, Excel, PowerPoint e PDF), prévia dentro do BURO e Canvas.
- Claude Code, Codex e OpenCode com modelos locais; API da Anthropic com ferramentas e API Responses da OpenAI.
- Teclado de voz em qualquer programa (Ctrl+Alt+Espaço, desligado por padrão).
- Pasta dos modelos à sua escolha; modelos do Bionic e do LM Studio usados no lugar, sem cópia e sem apagar.
- Um modelo para cada função: principal, visão, código, raciocínio, agente e subagente.
- Configurações → Atualizações, e Configurações → Avançado para atualizar ou trocar o motor de IA.
- Ramificações com modelo, agente e tarefa próprios; escolha do agente por mensagem; modo "Até concluir".
- Aviso quando outra conversa termina, painel de atividade ajustável e roteador gratuito do OpenRouter.

### Corrigido
- Uma resposta que só mostra um comando não é mais trocada por "não consegui executar".
- O modo "Até concluir" e o agente escolhido não viajam mais dentro do texto da mensagem.
- Testes e build no Linux e no macOS.

### Segurança
- Bibliotecas com falhas conhecidas atualizadas, entre elas a da criptografia do pareamento com o celular (snow).

## [0.4.0] — 2026-11-02

### Adicionado
- Guru: time de modelos (locais e na nuvem) na mesma conversa, com @apelido, coordenador que divide o pedido, imagens em segundo plano e "Só local" por conversa.
- Atualização automática assinada, pelo GitHub Releases.
- Modelo pronto ao abrir: o último modelo local já carrega em segundo plano.
- Conversa retomada sem reler: o cache de conversas longas é salvo e restaurado ao voltar.

## [0.3.0] — 2026-11-02

Primeira versão pública.

### Adicionado
- Motor de IA próprio (llama.cpp embutido), sem Ollama: instala sozinho na primeira mensagem, com a versão certa para a GPU (CUDA, Vulkan, Metal ou CPU).
- Motor mais rápido: flash attention, cache q8_0, especialistas de MoE na RAM (`--n-cpu-moe`) e MTP.
- Qualquer GGUF do Hugging Face (aba Descobrir, abre com os mais baixados) e importação de .gguf do PC; também na tela de boas-vindas.
- Modelos quantizados pela PrismML (Ternary Bonsai PTQ1_0 e PQ2_0) rodam no llama.cpp da PrismML, baixado e verificado sozinho; outros formatos de fork são recusados antes de baixar.
- Modelos na nuvem com a chave do usuário: OpenRouter, Ollama Cloud, Anthropic, OpenAI e Google, com limite de gasto, tela de uso, esforço e modo rápido.
- Ferramentas MCP, com classes de risco e regras por ferramenta no PermissionsEngine.
- Compactar contexto da conversa (automático e pelo botão), com desfazer.
- App do celular que espelha o BURO do computador (pareamento, chat, aprovações).
- Conector do WhatsApp por QR (aparelho vinculado, não oficial, desligado por padrão).
- Etapas antes da resposta: "Carregando o modelo (X GB)…", "Lendo a conversa", com o tempo de cada uma.
- Ícone de downloads no topo do chat e botão para esconder a lista de conversas.
- Modo sem censura: respostas diretas, sem sermões, mantendo as regras de não inventar e não fingir ações; recusa sempre conteúdo sexual com menores.
- Painel lateral: ambiente, uso da janela de contexto, memória da GPU e saídas.
- Geração de imagem local (stable-diffusion.cpp) com Z-Image Turbo e FLUX.1 schnell.
- "Instalar e continuar": pedidos que precisam de um modelo novo ficam pendentes e rodam sozinhos após a instalação; opção de instalar automaticamente.
- Troca automática de VRAM entre o modelo de chat e o de imagem.
- Voz: instalação do whisper.cpp no primeiro clique no microfone e transcrição local.
- Anexos: texto, código, PDF, imagens (visão) e áudio, com arrastar e soltar.
- Acesso à internet (desligado / limitado / total) com pesquisa na Wikipedia e SearXNG e fontes numeradas.
- Botão "Baixar" em blocos de código.
- Catálogo com Qwen 3.8, Qwen 3.6, Gemma 4, Granite 4.2 e modelos Whisper.
- Geração de vídeo curto com Wan 2.2 (5B), reprodução no chat e instalação automática.
- Agente no PC (arquivos, terminal, web) com aprovação por ação e registro de auditoria.
- Agente tira capturas de tela de páginas (Edge/Chrome invisível, perfil limpo).
- Memória de longo prazo ("lembre que…"), com tela para ver e apagar.
- Edição de imagem anexada (img2img).
- Botões "Copiar" e "Ouvir" (voz do sistema) em cada resposta.
- Árbitro de intenção: o modelo local confirma pedidos ambíguos (imagem, vídeo, ações no PC).
- Configurações: telas Memória, Agente (com histórico de ações) e Áudio.
- Skills: 10 oficiais + skills próprias, escolhidas por regras; aba Skills.
- Resumo e transcrição de vídeos do YouTube pelo navegador do BURO.
- Leitura em partes para textos longos (funciona com modelos pequenos e janelas de 8k).
- Tarefas e lembretes agendados, criados no chat ou na tela Tarefas.
- Telegram: bot pessoal com pareamento, aprovações por botões e mídia.
- Navegador do BURO controlado pelo agente e painel Navegador ao vivo.
- Abrir programas instalados pelo nome ("abra o app NVIDIA"), pelo Menu Iniciar.
- Instalação do Ollama com um clique no Windows, com conferência da assinatura digital.
- Testes reais da janela do app (BURO_DATA_DIR + DevTools), com modelos de 3B e 27B.

### Corrigido (estabilidade)
- Pedido com imagem anexada instalava o modelo de visão em loop (Visão não constava como implementada); pedidos retomados nunca instalam de novo.
- Respostas inventadas: site que não abriu, links falsos, "criei o site"; quando todas as ferramentas do agente falham, a resposta é a falha real.
- Prompt curto com blocos só quando a mensagem precisa: modelos de 3B pararam de narrar ações e colar HTML em respostas comuns.
- Pedidos vagos ("quero que você crie") recebem uma pergunta com exemplos.
- Contas simples ("quanto é 17 vezes 23?") são calculadas pelo BURO, exatas; resposta curta como "21." não some mais da tela.
- Links sem http (www…, dominio.com) chegam à skill de página; falha de site explica o motivo (endereço não existe, fora do ar).
- "abra o youtube" respeita a internet desligada.
- Pastas ditas pelo nome ("Documentos") chegam à pasta real do sistema, inclusive no OneDrive.
- Modelo de chat fica carregado por 30 min (antes 5) e sozinho na GPU: os outros modelos saem antes da resposta (pesquisa com 27B: 95 s → 17 s quando um segundo modelo estava carregado).
- Chamadas auxiliares (pesquisa, prompt de imagem) recarregavam o modelo inteiro; agora usam as mesmas opções do chat.
- Prompt de sistema reescrito para modelos pequenos; sem citações inventadas; limites honestos.

### Corrigido
- A imagem não começa mais por cima de um modelo de chat ainda carregando (vazava para a memória compartilhada, ~25× mais lenta); o modelo de chat volta depois de a placa liberar a memória.
- A conferência de memória não fica mais parada em silêncio enquanto um modelo carrega.
- Modelo que precisou subir sem as opções de velocidade não é mais recarregado a cada mensagem.
- Nova tentativa automática no modo econômico quando a imagem fica sem memória de vídeo.
- Depois de gerar uma imagem, o modelo de chat volta a ficar carregado logo em seguida (sem espera na próxima mensagem).
- Pedidos de vídeo com erro de digitação ("videio") ou sem verbo agora são reconhecidos.

### Alterado
- Modo sem censura desligado por padrão numa instalação nova (uma escolha salva é mantida).
- Modo automático e "Instalar automaticamente" ligados por padrão.
- Licença MIT.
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
