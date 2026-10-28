# BURO AI Architecture

## Visão geral

BURO AI é dividido em quatro camadas principais:

1. **UI Desktop** — experiência de chat, onboarding e configurações.
2. **BURO Core** — regras de domínio, roteamento, permissões e estado.
3. **Runtime Adapters** — integração com engines como Ollama, llama.cpp, MLX, ComfyUI e whisper.cpp.
4. **External Connectors** — web, MCP, browser/computer use, Telegram/WhatsApp e outros canais.

```text
User
  ↓
Desktop UI
  ↓
BURO Core
  ├─ Hardware Profiler
  ├─ Model Registry
  ├─ Recommendation Engine
  ├─ Capability Router
  ├─ Model Lifecycle Manager
  ├─ Conversations
  └─ Permissions Engine
        ↓
Runtime Adapters / Tools / Connectors
```

## Regras de arquitetura

- O domínio não conhece detalhes de UI.
- O domínio não depende diretamente de Ollama, ComfyUI ou outro provider.
- Cada runtime é integrado por adapter.
- Cada ação agentic sensível passa pelo Permissions Engine.
- Modelos são descritos por capacidades, não apenas por família ou número de parâmetros.
- Hardware é modelado por capacidades reais e recursos disponíveis.
- Integrações cloud são opcionais e explicitamente identificadas.

## Estrutura de repositório

```text
apps/
  desktop/              # React/Vite + shell Tauri
crates/
  buro-core/            # tipos e regras de domínio independentes de runtime
  hardware/             # planejado
  model-registry/       # planejado
  runtime-manager/      # planejado
  capability-router/    # planejado
  conversations/        # planejado
  permissions/          # planejado
  agents/               # planejado
  connectors/           # planejado
docs/
  PRODUCT_SPEC.md
  STATUS.md
  superpowers/plans/
```

Somente módulos realmente necessários devem ser criados. A árvore acima representa fronteiras planejadas, não obrigação de criar crates vazios prematuramente.

## Tipos centrais

### HardwareProfile

Representa SO, arquitetura, CPU, RAM, GPUs e armazenamento. Deve suportar VRAM dedicada e memória unificada.

### ModelDescriptor

Descreve um modelo independentemente do runtime: capacidades, variantes, origem, licença, tamanho, requisitos, runtimes suportados e trust level.

### Capability

Enumeração funcional como `CHAT`, `VISION`, `IMAGE_GENERATION`, `SPEECH_TO_TEXT`, `TOOLS` e `COMPUTER_USE`.

### ExecutionPlan

Plano produzido pelo Capability Router para transformar uma intenção do usuário em uma sequência de etapas executáveis.

### RuntimeAdapter

Contrato para engines de inferência. O core deve depender desse contrato, nunca de uma implementação concreta.

## Lifecycle de modelos

O `ModelLifecycleManager` será responsável por load/unload e uso de memória. A decisão deve considerar VRAM/RAM atuais, não apenas capacidade teórica da GPU.

## Persistência

SQLite será usado para conversas, mensagens, assets, instalações e estado local. Segredos ficam fora do banco em keychain/credential manager do sistema operacional.

## Segurança

Frontend não executa shell diretamente. Ações de sistema passam por backend Rust e policy/permissions engine. Sidecars devem rodar com menor privilégio possível.

## Evolução

Fase 0 estabelece shell e fronteiras. Fase 1 implementa hardware/model/runtime/chat. Multimodal e agentes entram apenas após o core local estar validado.
