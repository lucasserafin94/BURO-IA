# Model Registry

O registry descreve **modelos de IA** independentemente do runtime. "Modelo" aqui inclui
LLMs, embeddings e, nas próximas fases, modelos de imagem, áudio e visão.

## Camadas

| Camada | Origem | Confiança | Estado |
|---|---|---|---|
| **CURATED** | `registry/models.json` (versionado neste repositório) | `curated` / `verified` | Implementado |
| **COMMUNITY** | Busca no Ollama Registry / Hugging Face Hub | `community` (UI mostra "Não verificado") | Pendente (Fase 2) |

O catálogo CURATED é **embutido no binário** em tempo de compilação. Ele também pode ser
atualizado do catálogo oficial (URL fixa no binário), sem nova versão do app, desde que o
arquivo venha com assinatura minisign válida (`models.json.minisig`) da chave embutida. A
última cópia válida fica em `<app-data>/registry/models.json` (+ `.minisig`), para o app
funcionar offline. Um cache corrompido ou sem assinatura válida é ignorado e o app volta ao
catálogo embutido.

Enquanto a chave e a URL oficial não forem configuradas (`OFFICIAL_REMOTE = None`), a
atualização remota fica desligada. Como gerar a chave e assinar: `docs/security.md`,
seção "Catálogo remoto assinado". `extraArgs` vindos de catálogo remoto passam por uma
allowlist (`ALLOWED_SD_EXTRA_ARGS`).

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
estimados para 4096 tokens de contexto, incluindo KV cache e overhead), `runtimeRefs { ollama,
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

Modelos de conversa são arquivos GGUF do Hugging Face em `runtimeRefs.huggingFace`
(`repo`, `file`, `size`, `sha256` e, para visão, `mmproj`). O motor embutido só baixa
arquivos fixados: o tamanho exato serve para checar o espaço em disco e o sha256 é conferido
durante o download (fase "Verificando integridade" na UI). `runtimeRefs.ollama` continua no
catálogo, mas o app não o usa mais.

## Como adicionar um modelo

1. Escolha o GGUF no Hugging Face e copie `size` e `sha256` de
   `https://huggingface.co/api/models/<repo>/tree/main` (`lfs.size`, `lfs.oid`); confira a
   licença na página oficial do modelo. Modelos com visão precisam também do `mmproj`.
2. Adicione a entrada em `registry/models.json`. Para `memoryRequired`, use ≈ `downloadSize × 1,2 + 0,6 GB` (vale para 4096 tokens de contexto; o app soma o KV cache de contextos maiores).
3. Incremente `version`.
4. Rode `cargo test -p buro-model-registry -p buro-recommendation`.
