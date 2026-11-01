# BURO AI

**Você diz o que quer fazer. O BURO encontra, instala e usa a IA certa para fazer — no seu computador.**

BURO é um app desktop de IA *local-first*. Por fora, é um chat simples. Por dentro, ele
detecta o hardware, escolhe e baixa o modelo certo, roda tudo dentro dele mesmo e roteia cada
pedido para a capacidade adequada. **Sem dependências externas: o motor de IA vem embutido**
— nenhum outro programa precisa ser instalado ou aberto. O usuário não precisa saber o que é
CUDA, GGUF ou quantização.

> Status: **0.2.0 (em desenvolvimento)** — chat, imagem, voz, arquivos e internet. Veja o que
> funciona e o que falta em [docs/STATUS.md](docs/STATUS.md).

## O que funciona hoje

- Detecção real de hardware (GPU/VRAM/backends, CPU, RAM, disco) e classificação da máquina.
- Recomendação de modelos com base no encaixe real de memória (*Excelente → Incompatível*).
- Motor de IA próprio (llama.cpp): a primeira mensagem instala o motor e o modelo recomendado
  sozinha e responde; o motor roda escondido, só neste computador, e fecha junto com o BURO.
- Instalação de modelos pela interface, com progresso, velocidade, tempo restante e cancelamento.
- Chat com respostas em streaming, raciocínio recolhível, Markdown e blocos de código.
- Modo automático (o BURO escolhe o modelo) ou seleção manual.
- **Sem censura**: modo que relaxa as regras do modelo (conversa, imagem e vídeo), deixa ele
  responder mesmo com capacidade pendente e responde no seu idioma; mais download de modelos
  uncensored/abliterated pelo Hugging Face com botões rápidos de busca ([guia com lista completa](docs/GUIA-SEM-CENSURA.md)).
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
crates/web               pesquisa (Wikipedia, SearXNG) e leitura segura de páginas
packages/shared-types    contrato IPC em TypeScript
registry/models.json     catálogo CURATED versionado
docs/                    arquitetura, registry, segurança, status
```

## Privacidade

Tudo roda localmente. Sem telemetria. As únicas conexões de rede são as que você inicia:
baixar modelos e, se configurado, atualizar o catálogo. Veja [SECURITY.md](SECURITY.md).

## Licença

Ainda não definida. Repositório privado; todos os direitos reservados ao proprietário até
que uma licença seja escolhida.
