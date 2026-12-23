# BURO AI

**Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer — no seu computador.**

BURO é um app desktop de IA *local-first*. Por fora, é um chat simples. Por dentro, ele
detecta o hardware, escolhe e baixa o modelo certo, roda tudo dentro dele mesmo e roteia cada
pedido para a capacidade adequada. **Sem dependências externas: o motor de IA vem embutido**
— nenhum outro programa precisa ser instalado ou aberto. O usuário não precisa saber o que é
CUDA, GGUF ou quantização.

> Status: **0.5.1**. Chat, imagem, vídeo, voz, arquivos, internet,
> agente no PC, ferramentas MCP, modelos na nuvem com a sua chave e app do celular. Veja o que
> funciona e o que falta em [docs/STATUS.md](docs/STATUS.md).

## Baixar

Os instaladores ficam em [Releases](https://github.com/lucasserafin94/BURO-IA/releases):
`BURO.AI_0.5.1_x64-setup.exe` para Windows (instala só para o seu usuário, sem senha de
administrador). Na primeira mensagem, o BURO baixa sozinho o motor de IA e o modelo certo
para o seu computador.

**Aviso do Windows:** o instalador ainda não tem assinatura digital, então o Windows mostra
"O Windows protegeu o computador". Clique em **Mais informações → Executar assim mesmo**.
As versões para macOS e Linux são geradas pelo mesmo processo, mas ainda não foram testadas.

## O que funciona hoje

- Detecção real de hardware (GPU/VRAM/backends, CPU, RAM, disco) e classificação da máquina.
- Recomendação de modelos com base no encaixe real de memória (*Excelente → Incompatível*).
- Motor de IA próprio (llama.cpp): a primeira mensagem instala o motor e o modelo recomendado
  sozinha e responde; o motor roda escondido, só neste computador, e fecha junto com o BURO.
- Instalação de modelos pela interface, com progresso, velocidade, tempo restante e cancelamento.
- Chat com respostas em streaming, raciocínio recolhível, Markdown e blocos de código.
- Modo automático (o BURO escolhe o modelo) ou seleção manual.
- **Sem censura** (desligado por padrão): o modelo fala de qualquer assunto de forma direta,
  sem sermões, e continua sem inventar fatos nem fingir ações; mais download de modelos
  uncensored/abliterated pelo Hugging Face ([guia](docs/GUIA-SEM-CENSURA.md)). Em qualquer
  modo, o BURO recusa imagem ou vídeo sexual envolvendo menores.
- **Qualquer GGUF do Hugging Face**, inclusive os quantizados pela PrismML (Ternary Bonsai),
  que rodam no llama.cpp da PrismML, baixado e verificado automaticamente.
- **Modelos na nuvem com a sua chave** (opcional, desligado por padrão): OpenRouter, Ollama
  Cloud, Anthropic, OpenAI e Google, com limite de gasto e tela de uso.
- **Ferramentas MCP**: conecte servidores MCP; cada ação passa pelas permissões do BURO.
- **Compactar contexto**: resume as mensagens antigas quando a conversa fica longa (automático
  ou pelo botão), com desfazer.
- **Guru, um time de modelos na conversa**: junte modelos locais e da nuvem, fale com cada um por `@apelido` ou deixe o coordenador dividir o pedido; imagens ficam prontas em segundo plano e "Só local" mantém a conversa fora da nuvem.
- **Projetos de código**: ligue uma pasta à conversa, veja cada mudança linha a linha, desfaça a
  resposta inteira e use o terminal do projeto.
- **Documentos e Canvas**: cria Word, Excel, PowerPoint e PDF sem o Office, mostra a prévia e deixa
  editar a resposta ao lado do chat.
- **Agentes e ramificações**: escolha o agente de cada mensagem, deixe trabalhar "Até concluir" ou
  divida o objetivo em ramos, cada um com o seu modelo.
- **Sua pasta de modelos**: guarde os modelos onde quiser e use no lugar, sem copiar, os que o Bionic
  ou o LM Studio já baixaram. Um modelo para cada função: visão, código, raciocínio, agente.
- **Claude Code, Codex e OpenCode** com modelos deste computador, pelo servidor local.
- **Motor atualizável**: troque entre CUDA, Vulkan e CPU ou atualize o llama.cpp pelo próprio app.
- **Celular e WhatsApp**: o app do celular espelha o BURO do computador; o WhatsApp conecta por
  QR como aparelho vinculado (método não oficial, desligado por padrão).
- Histórico local em SQLite, busca, renomear/excluir e exportação para Markdown, JSON e HTML.
- **Imagens**: "crie uma imagem de…" instala o modelo certo para a sua GPU (ou pergunta), e
  a imagem aparece no chat com Baixar/Abrir. A memória da GPU é liberada automaticamente.
- **Voz**: o microfone instala o reconhecimento de voz no primeiro uso e transcreve localmente.
- **Arquivos**: código, texto, PDF, imagens (com modelo de visão) e áudio — arraste para o chat.
- **Internet opcional**: desligada por padrão; quando ligada, pesquisa e cita as fontes.
- Pedidos que exigem capacidades ainda não implementadas (agentes, controle do PC) são
  **detectados e avisados com honestidade**. Nada é fingido.

## Rodando

Pré-requisitos: Rust stable, Node 20+ e as dependências do Tauri para o seu SO (veja
[CONTRIBUTING.md](CONTRIBUTING.md)). Nada mais: o app baixa o motor de IA e os modelos
sozinho, com verificação sha256.

```bash
npm install
npm run dev
```

Build de release (instaladores em `target/release/bundle/`):

```bash
npm run build
```

Testes:

```bash
cargo test --workspace
npm test
```

## Estrutura

```
apps/desktop/            UI React + shell Tauri (src-tauri: comandos IPC)
crates/core              vocabulário compartilhado (Capability, RuntimeKind)
crates/hardware          HardwareProfiler
crates/model-registry    catálogo de modelos (CURATED, offline, update remoto assinado)
crates/recommendation    ModelRecommendationEngine
crates/runtime           RuntimeAdapter + cliente do llama-server
crates/llama             motor de IA embutido (llama.cpp: instalação, GGUF, processo)
crates/model-manager     fila de downloads
crates/capability-router intenção → ExecutionPlan
crates/conversations     SQLite, migrations, exportação
crates/permissions       PermissionsEngine
crates/image             stable-diffusion.cpp (instalação verificada + geração)
crates/speech            whisper.cpp (instalação verificada + transcrição)
crates/api-server        servidor local (APIs OpenAI, Ollama e Anthropic)
crates/cli               comando `buro` (cliente do servidor local)
crates/web               pesquisa (Wikipedia, SearXNG) e leitura segura de páginas
packages/shared-types    contrato IPC em TypeScript
registry/models.json     catálogo CURATED versionado
docs/                    arquitetura, registry, segurança, status
```

## Privacidade

Tudo roda localmente. Sem telemetria. As únicas conexões de rede são as que você inicia:
baixar modelos e motores, pesquisar na internet (desligada por padrão), atualizar o catálogo e,
se você ligar, falar com modelos na nuvem, Telegram ou WhatsApp. Veja [SECURITY.md](SECURITY.md).

## Licença

[MIT](LICENSE).

Componentes baixados pelo app, cada um com a sua licença: llama.cpp e o fork da PrismML
(MIT), stable-diffusion.cpp (MIT), whisper.cpp (MIT) e Piper (MIT, com os dados do espeak-ng, GPL-3.0).
Nenhum deles vem dentro do instalador: são baixados na primeira vez que você usa. Os modelos têm licenças próprias,
mostradas na página de cada um no Hugging Face; confira antes de usar comercialmente.
