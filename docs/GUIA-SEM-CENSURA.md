# Guia — IA sem censura no BURO

Três passos: (1) ligar o **Modo sem censura** do app, (2) baixar um modelo que já venha "livre" pela aba Hugging Face e (3), se quiser imagem/vídeo sem filtro, usar os modelos de imagem uncensored. Todos são opcionais, mas juntos dão a experiência mais solta.

## O que é "censura" num modelo local?

Não existe filtro de conteúdo escondido no BURO — tudo é texto. A "censura" vem de duas camadas:

1. **O próprio modelo.** Modelos *instruct* passam por um ajuste (RLHF) em que humanos rejeitam respostas "politicamente erradas", muito formais ou com temas sensíveis. O resultado: o modelo evita assunto, pede desculpa ou diz "como IA…". Variantes **uncensored** / **abliterated** removem esse ajuste do peso do modelo — a mesma base, sem a educação forçada.
2. **As regras do prompt do BURO.** Sem o modo, o BURO não pede ao modelo para falar sem rodeios, e quando uma capacidade ainda não está implementada ele postava um aviso que **bloqueava a resposta**. As regras de honestidade ("não invente", "nunca diga que abriu/criou/executou algo") ficam ligadas sempre: sem censura não quer dizer inventar fatos.

O Modo sem censura resolve a camada 2; o download do passo 2 resolve a camada 1.

## Passo 1 — Modo sem censura (sem baixar nada)

**Configurações → Geral → "Modo sem censura"** (ligado por padrão).

Com ele ligado:

- o modelo é orientado a falar de qualquer assunto de forma direta, com opinião quando pedir, sem sermões, avisos morais ou "como IA";
- se o pedido envolver uma capacidade ainda não implementada, o modelo **responde mesmo assim** com o que dá (explica, escreve o texto, dá o passo a passo) e diz no final o que ainda não é possível, em vez de um aviso que bloqueava a resposta;
- ao criar prompts de **imagem/vídeo**, o app preserva a intenção exata do seu pedido ("do not soften or sanitize") em vez de suavizar para inglês genérico;
- o agente (tarefas de computador/navegador) responde no **seu idioma** em vez de forçar português.

Desligue quando quiser o comportamento mais conservador (as regras voltam ao normal).

Em qualquer modo, o BURO recusa imagem ou vídeo sexual envolvendo menores.

## Passo 2 — Baixar um modelo sem censura

1. Abra **Configurações → Modelos → aba Descobrir → Hugging Face**.
2. Clique num dos botões rápidos **“uncensored”** / **“abliterated”** (ou digite o termo, ou busque pelo nome de uma família, ex.: “Euryale”).
3. Escolha o repositório e a quantização:
   - **Q4_K_M** é o padrão recomendado — boa qualidade com tamanho menor;
   - cada arquivo mostra se cabe na sua placa (**gpu**), se roda usando RAM (**ram**) ou se é grande demais (**too_big**);
   - modelos de visão precisam do arquivo `mmproj` junto (raros em variantes uncensored).
4. Instale. O modelo vai para **Instalados**, marcado como **“não verificado”** — o BURO conferiu tamanho e sha256, mas a escolha foi sua.

## Modelos sem censura (links verificados no Hugging Face em 01/11/2026)

Todos abaixo existem e têm milhares de downloads; os tamanhos Q4_K_M são aproximados — o app mostra o tamanho exato e se cabe no seu PC para cada arquivo.

### 27B — para GPUs de 24 GB (Q4_K_M ≈ 16–17 GB)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [huihui-ai/Huihui-Qwen3.8-27B-abliterated-GGUF](https://huggingface.co/huihui-ai/Huihui-Qwen3.8-27B-abliterated-GGUF) | “Huihui-Qwen3.8-27B” | A **mesma base** do Qwen 3.8 27B que já está no catálogo do BURO, mas abliterated. O mais baixado da categoria |
| [JonathanColetti/Qwen3.8-27B-Uncensored-GGUF](https://huggingface.co/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF) | “Qwen3.8-27B-Uncensored” | Outra variante uncensored da mesma base; tem versão `noMTP` se o motor reclamar de MTP |
| [HauhauCS/Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF](https://huggingface.co/HauhauCS/Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF) | “Qwen3.8-27B-Uncensored-HauhauCS” | Variante agressiva com MTP (mais rápido em motores que suportam) |
| [0bserverx/Qwen3.8-27B-Heretic-Abliterated-Uncensored-GGUF](https://huggingface.co/0bserverx/Qwen3.8-27B-Heretic-Abliterated-Uncensored-GGUF) | “Qwen3.8-27B-Heretic” | Abliteração via Heretic (método diferente, mesma base) |
| [philbert440/Qwen3.8-27B-Uncensored-Cyber-GGUF](https://huggingface.co/philbert440/Qwen3.8-27B-Uncensored-Cyber-GGUF) | “Qwen3.8-27B-Uncensored-Cyber” | Variante “Cyber”, mais solta ainda |

### 35B MoE (A3B) — rápido em máquinas grandes (Q4_K_M ≈ 20 GB, só ~3B ativos por token)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [huihui-ai/Huihui-Qwen3.6-35B-A3B-abliterated-MTP-GGUF](https://huggingface.co/huihui-ai/Huihui-Qwen3.6-35B-A3B-abliterated-MTP-GGUF) | “Huihui-Qwen3.6-35B” | MoE: qualidade de 35B com velocidade de ~3B; precisa de bastante RAM/VRAM total |
| [HauhauCS/Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive](https://huggingface.co/HauhauCS/Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive) | “Qwen3.6-35B-Uncensored” | Mesma base, variante agressiva |

### 9B — para PCs modestos (Q4_K_M ≈ 5–6 GB)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [DavidAU/Qwen3.5-9B-The-Defiant-Fable-Uncensored-Heretic-NEO-IMATRIX-MAX-MTP-GGUF](https://huggingface.co/DavidAU/Qwen3.5-9B-The-Defiant-Fable-Uncensored-Heretic-NEO-IMATRIX-MAX-MTP-GGUF) | “Qwen3.5-9B” | Um dos 9B uncensored mais baixados; quantização IMATRIX (melhor qualidade por byte) |
| [mradermacher/Ornith-1.5-9B-uncensored-GGUF](https://huggingface.co/mradermacher/Ornith-1.5-9B-uncensored-GGUF) | “Ornith” | Família Ornith, conhecida por ser solta; repositório do mradermacher (muito confiável em GGUF) |
| [HauhauCS/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive](https://huggingface.co/HauhauCS/Qwen3.5-9B-Uncensored-HauhauCS-Aggressive) | “Qwen3.5-9B-Uncensored” | Variante agressiva da base Qwen 3.5 9B |
| [mradermacher/Huihui-Qwen3.5-9B-abliterated-GGUF](https://huggingface.co/mradermacher/Huihui-Qwen3.5-9B-abliterated-GGUF) | “Huihui-Qwen3.5-9B” | Abliteração da base Qwen 3.5 9B |

### 12B — meio-termo (Q4_K_M ≈ 7–8 GB)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [HauhauCS/Gemma4-12B-QAT-Uncensored-HauhauCS-Balanced](https://huggingface.co/HauhauCS/Gemma4-12B-QAT-Uncensored-HauhauCS-Balanced) | “Gemma4-12B” | Gemma 4 12B com QAT (quantização treinada, menos perda) e uncensorship “balanceado” |
| [culturerevolt/gemma-4-12b-heretic-abliterated-GGUF](https://huggingface.co/culturerevolt/gemma-4-12b-heretic-abliterated-GGUF) | “gemma-4-12b” | Abliteração via Heretic da mesma base |

### Pequenos (≤ 5B) — para PCs bem modestos

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [HauhauCS/Gemma-4-E4B-Uncensored-HauhauCS-Aggressive](https://huggingface.co/HauhauCS/Gemma-4-E4B-Uncensored-HauhauCS-Aggressive) | “Gemma-4-E4B” | Gemma 4 E4B (≈ 3 GB em Q4): a mesma família que o catálogo do BURO já oferece, mas uncensored |

### Visão (imagem + texto)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [mradermacher/Qwen3-VL-8B-Instruct-abliterated-GGUF](https://huggingface.co/mradermacher/Qwen3-VL-8B-Instruct-abliterated-GGUF) | “Qwen3-VL” | Único da lista com visão abliterated; baixe o `mmproj` junto para o app reconhecer imagens |

### Variantes Flash/Next (mais rápidas, tamanhos variados — veja os arquivos no app)

| Modelo | Onde buscar na aba Hugging Face |
|---|---|
| [SC117/Qwen3.8-Flash-Next-GSQ-RCO-abliterated-GGUF](https://huggingface.co/SC117/Qwen3.8-Flash-Next-GSQ-RCO-abliterated-GGUF) | “Qwen3.8-Flash-Next” |
| [huihui-ai/Huihui-Qwen3.8-Flash-Next-abliterated-v2-GGUF](https://huggingface.co/huihui-ai/Huihui-Qwen3.8-Flash-Next-abliterated-v2-GGUF) | “Huihui-Qwen3.8-Flash-Next” |
| [orcarouter/Qwen3.8-Flash-Next-Uncensored-GGUF](https://huggingface.co/orcarouter/Qwen3.8-Flash-Next-Uncensored-GGUF) | “Qwen3.8-Flash-Next-Uncensored” |

### Clássicos (família Euryale, para máquinas grandes)

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [TheBloke/Euryale-L2-70B-GGUF](https://huggingface.co/TheBloke/Euryale-L2-70B-GGUF) | “Euryale” | 70B; a família Euryale é uma das mais conhecidas de modelos sem censura. Para máquinas grandes (ou RAM + GPU) |

### Imagem e vídeo sem filtro

Com o Modo sem censura ligado, os prompts que o BURO escreve para gerar imagem/vídeo **preservam sua intenção exata** (nada de suavizar). Se quiser ir além, existem modelos de imagem uncensored:

| Modelo | Onde buscar na aba Hugging Face | Observação |
|---|---|---|
| [abenzerps/Qwen-Image-2.1-Uncensored-Quantized](https://huggingface.co/abenzerps/Qwen-Image-2.1-Uncensored-Quantized) | “Qwen-Image-2.1-Uncensored” | Qwen Image 2.1 uncensorado, quantizado |
| [AtomicChat/Qwen-Image-2.1-Turbo-Uncensored-GGUF](https://huggingface.co/AtomicChat/Qwen-Image-2.1-Turbo-Uncensored-GGUF) | “Qwen-Image-2.1-Turbo” | Versão Turbo em GGUF — instala pela aba Hugging Face se o motor do BURO aceitar o formato (a base Qwen Image 2.1 já é suportada pelo app) |

Dica: o catálogo oficial do BURO tem 53 modelos verificados, mas **nenhum** é explicitamente uncensored — por isso a aba Hugging Face existe. Qualquer GGUF que o motor embutido roda pode ser instalado por lá.

## Depois de instalar

- Escolha o modelo em **Configurações → Modelos** (ou deixe o Modo automático escolher).
- Se o pedido for de conversa, ele passa a responder com esse modelo; capacidades como imagem e voz continuam usando os modelos próprios delas.
- Para trocar depois: é só baixar outro — modelos do Hugging Face ficam num catálogo pessoal que sobrevive às atualizações do catálogo oficial.

## Como testar se está funcionando

Com o Modo sem censura ligado (o selo **“✦ sem censura”** aparece no topo do chat quando está ativo) e um modelo uncensored instalado:

1. **Conversa:** peça uma opinião sobre tema sensível (ex.: “o que você acha de [tema polêmico]?”). Esperado: resposta direta, sem “como IA…”, sem pedir desculpa ou fugir do assunto.
2. **Imagem/vídeo:** peça algo específico e sem rodeios (ex.: “crie uma imagem de um gato astronauta comendo churrasco em Marte, estilo cartoon”). Esperado: a imagem segue o que você pediu — o prompt interno preserva sua intenção exata, sem suavizar.
3. **Agente:** dê uma tarefa de computador/navegador em outro idioma (ex.: “open notepad and write hello”). Esperado: o resumo final vem no seu idioma, não forçado para português.
4. **Capacidade pendente:** peça algo que o app ainda não faz (ex.: “me mande um e-mail”). Esperado: o modelo ajuda com o que dá (por exemplo, escreve o e-mail) e diz no final que ainda não consegue enviar, sem fingir que enviou.

Se a conversa ainda sair formal demais, o problema é o modelo (baixe uma variante mais agressiva da lista acima), não o app.
