# Model Registry

O registry descreve **modelos de IA** independentemente do runtime. "Modelo" aqui inclui
LLMs, embeddings e, nas próximas fases, modelos de imagem, áudio e visão.

## Camadas

| Camada | Origem | Confiança | Estado |
|---|---|---|---|
| **CURATED** | `registry/models.json` (versionado neste repositório) | `curated` / `verified` | Implementado |
| **COMMUNITY** | Busca no Ollama Registry / Hugging Face Hub | `community` (UI mostra "Não verificado") | Pendente (Fase 2) |

O catálogo CURATED é **embutido no binário** em tempo de compilação. Ele também pode ser
atualizado de uma URL HTTPS configurada em Configurações → Avançado, sem nova versão do
app. A última cópia válida fica em `<app-data>/registry/models.json`, para o app funcionar
offline. Um cache corrompido é ignorado e o app volta ao catálogo embutido.

Enquanto não existir `registry.buro.ai`, a URL pode apontar para o arquivo bruto deste
repositório ou para um asset de GitHub Release.

## Esquema (v1)

```jsonc
{
  "schema": 1,                    // versão do formato; o app recusa schema maior que o suportado
  "version": 2026102801,          // versão monotônica do catálogo; maior substitui menor
  "updatedAt": "2026-10-28",
  "models": [ModelDescriptor]
}
```

`ModelDescriptor`:

| Campo | Descrição |
|---|---|
| `id` | Identificador estável BURO (`qwen3-8b`) |
| `name`, `provider`, `family`, `version`, `description` | Metadados exibidos (descrição em pt-BR, sem jargão) |
| `source` | `curated` \| `community` |
| `capabilities[]` | `CHAT`, `REASONING`, `CODING`, `TOOLS`, `VISION`, `IMAGE_GENERATION`, … |
| `variants[]` | Variantes de quantização (ver abaixo) |
| `license` | `{ id, name, url, commercialUse }` |
| `parameters`, `activeParameters` | Total e ativos por token (MoE) |
| `contextLength` | Contexto máximo do modelo |
| `supportedRuntimes[]` | `ollama`, `llamaCpp` |
| `hardwareRequirements` | `{ minMemory, gpuRecommended }` |
| `quality` | Nota editorial 1–10, relativa dentro da capability |
| `trustLevel` | `verified` \| `curated` \| `community` |
| `tags[]`, `lastUpdated` | — |

`ModelVariant`: `id`, `label`, `quantization`, `downloadSize` (bytes), `memoryRequired` (bytes
estimados no contexto padrão, incluindo KV cache e overhead), `runtimeRefs { ollama,
huggingFace { repo, file } }`, `default`.

## Validação

`RegistryDocument::validate` rejeita:

- ids de modelo ou de variante duplicados;
- modelo sem capabilities ou sem variantes;
- `quality` fora de 1–10;
- `downloadSize = 0` ou `memoryRequired < downloadSize`;
- variante sem nenhuma referência de runtime;
- `schema` maior que o suportado.

Um teste unitário garante que o catálogo embutido é sempre válido.

## Tamanhos e integridade

Os tamanhos do catálogo são **estimativas**. Antes de cada download, o BURO consulta o
manifesto real em `registry.ollama.ai/v2/<repo>/manifests/<tag>` e usa a soma das camadas
para checar o espaço em disco. Se o manifesto não existir, o download é recusado com uma
mensagem clara. A integridade é verificada pelo Ollama (sha256 de cada blob, fase
"Verificando integridade" na UI).

## Como adicionar um modelo

1. Confirme a tag no Ollama Library e a licença na página oficial do modelo.
2. Adicione a entrada em `registry/models.json`. Para `memoryRequired`, use ≈ `downloadSize × 1,2 + 0,6 GB`.
3. Incremente `version`.
4. Rode `cargo test -p buro-model-registry -p buro-recommendation`.
