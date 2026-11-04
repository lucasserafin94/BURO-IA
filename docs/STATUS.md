# STATUS

Última atualização: 2026-11-02 · versão 0.4.0 · Fases 0, 1 e boa parte da 2 · F1, F5, F12, F13 (Guru), compactação, celular, WhatsApp, atualização automática (testes automáticos ok; teste no app real pendente).

Legenda: ✅ implementado e testado · 🟡 parcial · ⏳ pendente · ⚠️ problema conhecido

## Fase 0 — Foundation

| Item | Estado | Notas |
|---|---|---|
| Monorepo (Cargo workspace + npm workspaces) | ✅ | 12 crates + app |
| Tauri 2 + React 19 + TS strict + Vite 7 | ✅ | |
| SQLite com migrations | ✅ | rusqlite 0.39 (mesmo SQLite do conector WhatsApp). 7 migrations (inclui tarefas, o event log do celular, a compactação de contexto e o gasto com modelos de nuvem) |
| Logging estruturado (`tracing`, JSON) | ✅ | |
| IPC tipado | ✅ | `shared-types` espelhado à mão |
| CI e release workflows | 🟡 | Escritos, **nunca executados** (push ao GitHub pendente) |
| Instaladores Windows (NSIS/MSI pt-BR) | ✅ | Sem assinatura de código |

## Fase 1 — Core local AI

| Item | Estado | Notas |
|---|---|---|
| HardwareProfiler | ✅ | Validado em máquina real (RTX 5090 Laptop 24 GB, CUDA CC 12.0, Vulkan) |
| Catálogo CURATED | ✅ | 53 modelos. Todo modelo de conversa tem GGUF fixado (tamanho + sha256, e `mmproj` para visão), de publicadores oficiais ou confiáveis (Qwen, Google, IBM, ggml-org, unsloth, bartowski, openbmb), e arquitetura conferida contra o `llama-server` fixado antes de entrar. Novos em 1/11: Gemma 4 (E2B, E4B, 12B, 26B MoE, 31B), Qwen 3.6 35B MoE, Qwen 3.8 27B, Granite 4.2 (3B, 8B); **raciocínio** Qwen3 4B Thinking 2507, Phi-4 mini reasoning, Phi-4 reasoning plus, Magistral Small 2509; **código** Qwen3 Coder 30B A3B, Devstral Small 2; **visão** Qwen3-VL 2B/4B/8B, Qwen2.5-VL 3B/7B, SmolVLM2 2.2B, MiniCPM-V 4.7 1B; Qwen3 4B Instruct 2507; WizardLM-2 7B (Microsoft, testado com download real). Descobrir: Conversa, Raciocínio, Código, Visão, Imagem, Transcrição, Voz, Vídeo (embeddings saiu: nada no BURO usa) |
| Recomendação por hardware | ✅ | Ciente de Vulkan (imagem e chat no llama.cpp: AMD e Intel Arc contam como GPU); MoE por parâmetros ativos; só variantes que o motor embutido roda |
| Motor de IA embutido (llama.cpp, `crates/llama`) | ✅ | **Único motor de conversa; sem dependências externas.** `llama-server` b12007 fixado (CUDA 13/12, Vulkan, Metal, CPU, escolhido pelo hardware) + GGUF do Hugging Face, tudo com sha256 e retomada. Processo filho sem janela, só em 127.0.0.1, chave por processo, Job Object no Windows (morre junto com o BURO, validado com `taskkill /F`); troca de modelo, descarregar, reinício se cair. Streaming, raciocínio, ferramentas (agente) e visão; divisão GPU/RAM com `-ngl`; camadas e KV do cabeçalho GGUF. Validado em máquina real (Windows, RTX 5090, CUDA 13) |
| Motor mais rápido (F5, 2026-11-01) | ✅ | O BURO escolhe sozinho, pelo modelo e pela VRAM livre, sem caixas de seleção: **flash attention** (`-fa on`); **previsão de vários tokens (MTP)** com `--spec-type draft-mtp` nos GGUF com cabeça MTP (`nextn_predict_layers`; Qwen 3.8 27B: 29,9 → 56,5 tok/s, texto igual); **memória do contexto em q8_0** só quando o contexto não cabe em f16 (Qwen 3.8 27B com 64k: 28,6 → 52,8 tok/s e 0,7 GB a menos); **MoE maior que a placa** com `--n-cpu-moe N`, N calculado pela conta de memória a partir dos especialistas de cada camada lidos do GGUF (Qwen 3.6 35B MoE: 3 de 40 camadas na RAM, 90,6 tok/s, contra 31,9 dividindo por camadas e 84,7 com o `--fit` automático); `--cache-reuse 256` só sem `mmproj` (o llama-server desliga com visão). A conta de memória usa o tipo de cache real (f16 2 bytes, q8_0 34 bytes por 32 valores, q4_0 18), só as camadas com atenção nos modelos híbridos, e o tamanho real dos arquivos instalados quando é menor que a estimativa do catálogo. Os detalhes da resposta dizem o que foi ligado ("Motor: Ligado: flash attention e previsão de vários tokens por vez (MTP)."). Se o servidor não subir com essas opções, reinicia uma vez sem elas. Sem atualizar o `llama.cpp`: todas as flags existem no b12007 (conferidas no `--help`). Modelo rascunho pequeno para quem não tem MTP: medido e descartado (Qwen3 4B 137,8 → 88,7 tok/s com o 0.6B; o 32B não cabe junto). Validado na janela: bateria `off` 23/23 com Qwen 3.8 27B (MTP) e `hard` 15/16 com Qwen 3.6 35B MoE (a falha é do modelo). Ainda não medidos: PC só com CPU e Vulkan |
| Servidor local (API compatível com Ollama e OpenAI) | ✅ | Configurações → Servidor local (API), desligado por padrão, porta 11434 (a do Ollama) ou outra. OpenAI: `/v1/models`, `/v1/chat/completions` e `/v1/completions` (streaming, ferramentas, JSON, imagens passam direto ao llama-server). Ollama: `/api/tags`, `/api/chat`, `/api/generate` (com streaming NDJSON, `options`, `format`, `images`, `think`, ferramentas), `/api/show`, `/api/version`. O modelo pedido carrega sozinho com as otimizações do motor (F5). Nomes aceitos: `gemma3-12b/q4_k_m`, `gemma3-12b:q4_k_m`, `gemma3-12b`. Só 127.0.0.1, recusa sites (Origin/Host), chave opcional, auditoria sem conteúdo. Real: o programa `ollama` (`ollama list` e `ollama run`) usou os modelos do BURO; Qwen3 4B 140 tokens em 0,73 s pela API OpenAI. **Embeddings**: `/v1/embeddings`, `/api/embed` e `/api/embeddings` num segundo motor pequeno (`--embeddings`), sem tirar o modelo de conversa da placa; catálogo com Nomic Embed Text v1.5 (o nome que Continue e Open WebUI usam) e **v2 multilíngue** (português; real: "gato" mais perto de "cachorro" 0,295 que de "carro" 0,210; o v1.5 errava, 0,521 contra 0,542). Ainda não implementado: instalar/apagar modelos pela API. Não testado na janela |
| Liberar a placa de vídeo quando parado | ✅ | Configurações → Geral: 5, 15 (padrão), 30 ou 60 minutos, ou Nunca (como o keep-alive do Ollama). Depois desse tempo sem pedidos, o modelo sai da placa; antes, a conversa em cache é salva, e a próxima mensagem recarrega e continua de onde parou. Uma resposta em andamento (no chat ou para outro app pela API) segura o modelo: o BURO conta os pedidos em curso, porque o `/slots` do llama-server só responde depois que a geração termina (medido). Auditoria: `model.unload_idle`. Real: com uma resposta longa pela API não descarregou; parado, descarregou; o pedido seguinte recarregou. Não visto na janela |
| Motor contra o Ollama (03/11) | ✅ | Mesmo GGUF, mesmo PC: geração e leitura empatadas (±10% de ruído) sem MTP, +69% de geração com MTP (Qwen 3.8 27B: 57,4 × 33,8 tok/s). Mudanças vindas da medição: `-ub 1024` quando sobra ≥1,5 GB na placa (leitura +5–9%), `--load-mode none` no Windows com CUDA e modelo inteiro na placa (carregar ~2× mais rápido), ambos desligados no recuo de segurança e citados nos detalhes da resposta. Detalhes no relatório |
| Motor contra o LM Studio (03/11) | ✅ | Mesmo GGUF, mesmo PC: o BURO gera mais rápido nos 4 modelos medidos (+6% a +18%) e lê pedidos longos igual ou mais rápido (Gemma 3 12B +18%). Projetor de visão na CPU (`--no-mmproj-offload`) quando é ele que impede o modelo de caber (Qwen 3.6 35B MoE: 46,8 → 124,4 tok/s, visão disponível); carregamento direto só com o modelo inteiro na placa. Detalhes no relatório |
| Ajustes por modelo | ✅ | Configurações → Modelos → Ajustes, como no LM Studio: temperatura, top-p, top-k, min-p, penalidade de repetição, tamanho máximo da resposta, semente e instruções próprias (até 4.000 caracteres, somadas ao prompt do BURO), por modelo, em todas as conversas; campo vazio usa o padrão. Valores fora da faixa são recusados no backend. A API local usa o que o programa pedir. Não visto na janela |
| Ver a IA trabalhando ao vivo | ✅ | Agente: o painel **Atividade do agente** abre sozinho ao lado do chat e mostra cada ação em tempo real (Pasta, Arquivo, Terminal, Programa, Internet, Navegador), com "em andamento"/tempo, o resultado (até 2.000 caracteres: listagem, saída do comando) e capturas; continua mostrando o que foi feito depois; "Ver atividade" nos passos reabre. Skills que usam o navegador (vídeo do YouTube, página que precisa de navegador) abrem o painel **Navegador** com a página ao vivo: antes ficava em "Abrindo…" até o fim, porque a captura esperava a mesma trava da leitura. Saída do terminal com acentos certos (UTF-8 e, para programas como o `ipconfig`, código de página 850). Real: YouTube ao vivo no painel; agente listou a pasta e rodou `ipconfig` com tudo no painel |
| Primeira mensagem sem nenhum modelo | ✅ | "olá" instala o motor e o modelo recomendado (sem perguntar, mesmo com instalação automática desligada) e responde quando termina |
| Downloads (progresso, ETA, retry, cancelamento, disco) | ✅ | Arquivos com sha256 + retomada via `Range` |
| Ícone de downloads no topo do chat | ✅ código | Ao lado do Navegador: anel com o progresso total e número de downloads ativos; clicado abre um painel com cada download (barra, velocidade, tempo restante, Cancelar), os últimos concluídos/falhos e "Limpar concluídos". Não visto no app real ainda |
| Botão para ocultar a lista de conversas | ✅ código | Canto esquerdo do topo do chat: some com a barra da esquerda e o chat ocupa a largura; clicar de novo traz de volta. A escolha fica salva. Não visto no app real ainda |
| Ollama | ❌ removido | Saiu do produto em 2026-10-31: o app não detecta, não inicia nem instala o Ollama. O `OllamaAdapter` ainda existe em `crates/runtime`, sem nenhum caminho do app até ele |
| Chat com streaming, raciocínio recolhível, parar | ✅ | |
| Conversas, busca, exportação, histórico | ✅ | |
| Regenerar, Editar e Ramificar daqui | ✅ código | Como no LM Studio/ChatGPT. **Regenerar** (na última resposta, também numa que falhou): apaga a resposta e responde de novo à sua última mensagem, com os mesmos anexos e o modelo local que respondeu (se foi um da nuvem, ou nenhum escolhido no topo, o Automático decide de novo; com Time, o Time de novo); não aparece num aviso que chegou depois (lembrete, imagem do Time pronta, compactação) nem numa resposta que criou lembrete, tarefa ou memória (criaria de novo). **Editar** avisa quando lembretes, tarefas ou memórias criados depois continuam salvos. **Editar** (nas suas mensagens): novo texto, as mensagens depois dela são apagadas (com detalhes, anexos, arquivos gerados, pedidos esperando instalação e resumos compactados que as cobriam; o gasto com nuvem continua contado) e ela é respondida de novo. **Ramificar daqui** (em qualquer mensagem): nova conversa "<título> (ramo)" com cópias das mensagens até ali (anexos e arquivos gerados copiados, Time, "só local", esforço e resumos), aberta na hora; a original fica igual; um cartão que esperava resposta ("usar RAM também?", "instalar e continuar") vira só histórico no ramo. Os arquivos são copiados fora da tela e do banco, e apagados se o ramo não puder ser salvo. Tudo pelo mesmo caminho do envio normal; recusado com aviso enquanto a conversa responde. Ainda não implementado no celular: o protocolo remoto não tem evento de mensagens removidas, então um celular pareado com a conversa aberta continua mostrando as mensagens apagadas até recarregá-la. Não testado no app real |
| Painel lateral (Ambiente, Contexto, Memória, Saídas) | ✅ | Contexto é estimado (≈3,5 caracteres/token) e mostra o medido pelo motor, o resumo das mensagens compactadas e "Compactar agora" |
| Etapas antes da resposta | ✅ código | "Carregando o modelo (58,1 GB) na placa de vídeo e na RAM — só na primeira mensagem" → "Lendo a conversa" → resposta; etapas concluídas ficam listadas com o tempo de cada uma; o painel Memória mostra o modelo enquanto carrega. Não testado no app real |
| Atualização automática | ✅ código | Configurações → Geral → "Procurar atualizações" (ligado; única chamada automática de rede) e "Procurar agora"; aviso no topo quando há versão nova; baixa, confere a assinatura minisign do BURO e instala só com o clique, depois reinicia. Releases assinadas pelo workflow com `latest.json` (ver `docs/RELEASE.md`). Precisa do segredo `TAURI_SIGNING_PRIVATE_KEY` no GitHub. Não testado com uma Release real |
| Modelo pronto ao abrir | ✅ código | Configurações → Geral → "Deixar o modelo pronto ao abrir" (ligado): 3 s depois de abrir, o BURO carrega o último modelo local usado (ou o do modo automático) em segundo plano, só quando cabe na placa sem perguntar ou com a divisão placa/RAM que a pessoa já escolheu; uma mensagem enviada durante o carregamento mostra "Carregando o modelo…" e usa o mesmo servidor. Não testado no app real |
| Conversa retomada sem reler | ✅ código | Ao trocar de conversa, o BURO salva o cache (KV) da anterior, se ela tiver 1.500 tokens ou mais, e restaura o da conversa para a qual você volta (`llama-server --slot-save-path`, arquivo ligado ao modelo, build, janela e tipo de cache). Até 4 GB e 24 arquivos em `<dados>/llama/slots`, mais antigos saem primeiro; apagar a conversa apaga o arquivo. Etapa "Conversa retomada do disco (N tokens já lidos)". Só modelos de texto. Real (CPU, stories15M): depois de restaurar, 1 token processado em vez de 11; não testado no app |
| Guru: time de modelos na conversa (F13) | ✅ código | Botão "Time" no topo do chat: modelos locais, da nuvem e de imagem, cada um com `@apelido` e um coordenador. `@apelido` manda a mensagem só para ele (fichas de @ no campo). Sem @, o coordenador faz um plano (até 3 partes, em JSON), cada membro responde a sua parte como um turno normal (permissões, limites de nuvem, compactação e etapas valem igual) e o coordenador fecha com a resposta final; cada resposta mostra o autor (@apelido · modelo · local/nuvem). Membros de imagem trabalham em segundo plano, num canal próprio (o cartão de progresso não atrapalha a resposta) e avisam "Sua imagem ficou pronta"; começam depois das partes de texto locais, para não disputar a placa. "Só local" por conversa: nenhum modelo da nuvem, nem no Automático, nem imagens da OpenAI. Controles (esforço, rápido, uso) e Contexto do painel listam cada modelo do time; o resumo compactado é da conversa e vale para todos. Migração 8. Limite: modelos locais do time rodam um por vez (troca automática), não em paralelo em várias placas. Não testado no app real |
| Janela de contexto explícita (`num_ctx`) | ✅ | Padrão 8k, limitada ao máximo do modelo |
| Compactar contexto | ✅ | As mensagens antigas viram um resumo fiel feito pelo modelo da conversa (decisões, fatos, nomes, números, arquivos, código, pedidos em aberto) e as recentes ficam inteiras; o resumo entra no prompt no lugar delas (`context_compactions`, migration 6). Automático acima de 80% da janela, antes de mandar ao modelo; histórico grande demais é resumido em partes (8k, 3B). Caminhos, links, código curto e frases do usuário com números que o modelo deixou de fora são copiados literalmente. Manual: "Compactar agora" na seção Contexto do painel e "compacte a conversa" no chat (por regras). As mensagens nunca são apagadas: a linha "Contexto compactado: N mensagens resumidas" tem "Ver resumo" e "Desfazer" (depois de desfazer, a automática espera uma manual). O painel mostra o que está compactado e o uso antes e depois. Estado por modelo da conversa (lista, para o Guru); hoje um modelo. No celular: o mesmo botão no uso do contexto e a mesma linha |

## Fase 2 — Multimodal

| Item | Estado | Notas |
|---|---|---|
| Geração de imagem (stable-diffusion.cpp) | ✅ | Binário fixado (Vulkan/Metal/CPU) instalado sob demanda; Z-Image Turbo e FLUX.1 schnell |
| "Instalar e continuar" + PendingExecution | ✅ | Pedido fica pendente e roda sozinho após a instalação (também após reiniciar o app) |
| Instalação automática (sem perguntar) | ✅ | Configuração "Instalar automaticamente o que faltar", **ligada por padrão** (o usuário pode desligar) |
| Seletor de modelo no cartão de instalação | ✅ | Recomendado + alternativas compatíveis |
| Troca de VRAM (descarrega LLM antes da imagem) | ✅ | Cenário D; o processo de imagem termina e libera a VRAM. Um modelo de chat ainda **carregando** agora conta como ocupando a placa: o carregamento é interrompido antes da imagem (antes ele passava despercebido e a imagem vazava para a memória compartilhada, ~25× mais lenta). Não testado no app real |
| Volta rápida ao modelo de chat | ✅ | Logo após a imagem/vídeo, o modelo descarregado é recarregado em segundo plano com a mesma divisão GPU/RAM e o mesmo `num_ctx`, depois de esperar a placa de vídeo liberar a memória da imagem (até 20 s; antes recarregava cedo demais e o modelo caía na memória compartilhada). Uma mensagem enviada durante essa volta mostra "Carregando o modelo … de volta" em vez de ficar parada em "Pensando". Se o motor só sobe sem as opções de velocidade, essa escolha é lembrada, em vez de recarregar o modelo a cada mensagem. Não testado no app real |
| Geração de vídeo (Wan 2.2 TI2V 5B) | ✅ | sd-cli `vid_gen`, ~3 s em 832×480, saída WebM com player no chat; instalação automática + retomada. Validado em máquina real (RTX 5090 Laptop, Vulkan, Q4_K_M): 49 quadros 832×480 em 104 s, WebM de 1,5 MB que toca no webview |
| Geração de vídeo com som (LTX 2.5, 22B, Lightricks) | 🟡 | No catálogo: sd-cli `vid_gen` com `--audio-vae` e o codificador Gemma 4 do LTX (unsloth/LTX-2.5-GGUF, sem login). Padrão Q4_K_M 960×544, 97 quadros a 24 fps (~4 s); "Alta definição" Q8_0 1280×704, 121 quadros. Download de 41,7 GB / 50,9 GB; roda com `--offload-to-cpu` (pesos em RAM). 4K nativo não roda localmente (só na API paga da Lightricks). Ainda não gerado em máquina real. Licença LTX-2 Community (uso comercial só abaixo de US$ 10 mi/ano) |
| Prompt de imagem melhorado pelo LLM | ✅ | Com fallback para o texto original. Se o modelo de chat não está carregado e é grande demais para dividir a placa com a imagem, usa o pedido como está em vez de carregá-lo só para isso |
| Imagem no chat com Baixar / Abrir / Pasta | ✅ | Guardada no AssetStore, listada em Saídas |
| Modelos do Hugging Face e .gguf do PC (como o LM Studio) | ✅ | Descobrir → Hugging Face (e também na tela Bem-vindo, abaixo do modelo recomendado, com os sem censura curados): abre já com os 30 repositórios GGUF mais baixados, busca qualquer GGUF, lista os arquivos com quantização, tamanho e se cabe na placa (ou usa RAM / grande demais), opção de visão (mmproj). Ao instalar, o arquivo é fixado por tamanho + sha256 do próprio Hugging Face e a arquitetura é lida do cabeçalho (só os primeiros 512 KB) e conferida contra o motor; tipo desconhecido é recusado antes de baixar. Formatos de fork: os da PrismML (Ternary Bonsai PTQ1_0 e PQ2_0) rodam no llama.cpp da PrismML (`prism-b12128-d7b2896`, fixado por sha256, mesmas variantes CUDA/Vulkan/CPU), baixado junto com o modelo ou, para um já instalado, na primeira mensagem; o BURO escolhe o motor pelo tipo dos tensores. Outros forks são recusados antes de baixar, com mensagem clara. Real: o PTQ1_0 do Huihui Qwen3.8 27B abriu no build PrismML (CPU) e respondeu "Brasília"; não testado pelo app "Importar .gguf do PC" copia o arquivo (o original fica onde está). Tudo vai para um catálogo pessoal (custom-models.json), marcado "não verificado", que sobrevive às atualizações do catálogo oficial. Real: busca "Qwen3-0.6B" → instalou 639 MB → respondeu "A capital do Brasil é Brasília"; repo/arquivo com ../ recusados |
| Código e arquivos em Saídas | ✅ | Cada bloco de código da resposta (3+ linhas) vira arquivo (nome da linha anterior, ex. **app.py**, ou codigo-N.ext); arquivos criados pelo agente também; botão Baixar. O guia do app ensina todo modelo a entregar código assim. Real: contador.py e index.html |
| Fila de mensagens e texto longo | ✅ | Enviar durante uma resposta põe na fila ("Na fila"); colar mais de 20 mil caracteres vira texto-colado.txt |
| Documentos longos | ✅ | Pergunta sobre um documento maior que a janela: o BURO procura no texto inteiro os trechos ligados à pergunta (palavras raras pesam mais, vizinhos juntos, ordem do documento). "Resuma", "do que trata", "principais pontos": lê em partes. Real: fato a 65% de um texto de 157 mil caracteres achado em 16 s; resumo de 145 KB em 39 s |
| Contas e datas conferidas | ✅ | Toda conta "a = b" da resposta é refeita pelo computador; se errada, aviso com o valor certo. "Daqui a / há N dias, semanas, meses, anos" é calculado e dado ao modelo. Charadas e problemas (idade, hora, lucro, juros) vão para um modelo que raciocina |
| Modelo mais forte quando o atual erra | ✅ | Conta errada, loop ou "está errado": cartão "Responder de novo com X" (instalado) ou "Instalar X e responder de novo" (o mais forte que cabe no PC). Com "Instalar sozinho" + "Autorizar tudo", automático |
| Buscador da web (Brave Search) | ✅ | Chave grátis da API oficial, guardada no cofre do Windows (Privacidade). Sem ele, só Wikipedia, e o BURO diz isso quando a pergunta pede dados do dia. Com internet, perguntas sobre livro, filme ou pessoa são conferidas na web antes (não inventa enredo) |
| Saída limpa | ✅ | Marcadores de fim de turno (<|im_end|> e outros) não vazam; citações "[1]" sem pesquisa real são removidas |
| Respostas presas em loop | ✅ | Paradas quando os últimos 1.500 caracteres repetem o mesmo trecho (real: 9 s em vez de 2,5 min) |
| Voz (whisper.cpp) com instalação no primeiro clique | ✅ | Validado em máquina real: 1,9 s para 5 s de áudio (Whisper Small, CPU) |
| Anexos (texto, código, PDF, imagem, áudio) | ✅ | Arrastar e soltar; PDF via `pdf-extract` |
| Visão (imagem anexada → modelo com visão) | ✅ | Sem modelo de visão → cartão "Instalar e continuar" |
| Botão "Baixar" em blocos de código | ✅ | Diálogo no backend; só extensões de texto (allowlist) |
| Edição de imagem (img2img) | ✅ | Imagem anexada + pedido ("coloque uma capa nele") → modelo de imagem com `-i`/`--strength 0.65`, mantendo a proporção. Validado em máquina real: 12,8 s (Z-Image Turbo). O prompt é escrito pelo modelo de chat sem ver a foto |
| Ler respostas em voz alta | ✅ | Botão "Ouvir": no primeiro clique pergunta entre a voz natural do BURO (Piper, instala uma vez) e a voz simples do sistema (Web Speech); trocável em Configurações → Áudio |
| Responder em áudio (voz natural local) | ✅ | "Me mande um áudio", "responda falando", "fale comigo": o modelo escreve para ser falado e a resposta vem também como mensagem de voz que toca sozinha. Piper 2023.11.14-2 fixado por sha256 (Windows/Linux/macOS) + 3 vozes pt-BR CC0 (Faber, Cadu, Jeff). Sem voz instalada, o cartão instala a recomendada (~85 MB) e o pedido continua sozinho. Real (RTX 5090, CPU para a voz): 5,8 s de fala em 0,54 s; resposta + áudio em 11–17 s com Qwen3 4B / Gemma 3 12B. No celular (Redmi A5, Wi-Fi): "me mande um áudio dizendo bom dia" → texto + mensagem de voz que toca sozinha |
| O BURO conhece o próprio app | ✅ | Todo prompt traz um guia curto: onde ficam internet, permissões, anexos, voz, tarefas, skills e configurações; o estado atual (internet, modo do agente, contexto) e o que ainda não está instalado |
| Mudar configurações pelo chat | ✅ | "Ative a internet", "aumente o contexto para 32k", "autorize edições", "pode usar a RAM", "instale automaticamente": reconhecidos por regras (funcionam com qualquer modelo), respondidos com o lugar da configuração e um botão; nada muda sem o clique. Real: "ative a internet pra mim" → cartão → internet Total. No celular o mesmo cartão aparece e pede biometria antes de ampliar o acesso (cancelar não muda nada) |
| Modo sem censura | ✅ código | Configurações → Geral (desligado por padrão desde a 0.3.0; uma escolha salva é mantida): o modelo fala de qualquer assunto de forma direta, sem sermões; prompts de imagem e vídeo mantêm a intenção do pedido; o agente responde no idioma do usuário; uma capacidade que falta não bloqueia a resposta (o modelo ajuda com o que dá e diz o que falta). As regras de não inventar e de não fingir ações continuam valendo. Em qualquer modo, pedidos de imagem/vídeo sexual com menores são recusados. Guia de modelos uncensored/abliterated (`docs/GUIA-SEM-CENSURA.md`), botões rápidos e lista curada na aba Hugging Face, selo no topo do chat. Não testado no app real |
| Busca COMMUNITY no Hugging Face | ⏳ | |

## Internet

| Item | Estado | Notas |
|---|---|---|
| Seletor Desligada / Limitada / Total | ✅ | No composer e em Privacidade; padrão desligada |
| Pesquisa Wikipedia (pt, en) | ✅ | Validada ao vivo |
| SearXNG local (opcional) | ✅ | Bloqueia resultados de rede privada |
| Leitura das páginas encontradas (Total) | ✅ | Só hosts públicos, limite de tamanho, texto puro |
| Fontes numeradas na resposta | ✅ | |
| Proteção contra prompt injection | 🟡 | Resultados da web e de ferramentas externas entre marcadores que o texto não fecha, sem tokens de template; ordens no texto são sinalizadas e suspendem a aprovação automática do modo até o fim do pedido. Não há filtro semântico de conteúdo |
| Brave / Mojeek (chave do usuário no keychain) | ⏳ | DuckDuckGo HTML não é usado: os termos proíbem |

## Modelos na nuvem com a chave do usuário (F12)

Branch `claude/nuvem-9be3fc`. Opcional e **desligado por padrão**; o usuário paga direto ao provedor.

| Item | Estado | Notas |
|---|---|---|
| `CloudAdapter` (`crates/runtime`) | ✅ testado com servidor falso | Formato de chat da OpenAI: streaming, ferramentas, imagens e raciocínio (`<think>`). Erros tipados (sem chave, chave recusada, sem crédito, modelo sumiu, limite de pedidos). 15 testes com wiremock |
| Provedores: OpenRouter, Ollama Cloud, "Outro provedor compatível" | ✅ código / ⏳ real | Chaves no cofre de senhas do sistema (como a do Brave). O compatível pede endereço (HTTPS ou localhost) e chave opcional. **Ainda não testado com provedor de verdade: precisa da chave do usuário** |
| Anthropic (Claude), OpenAI (GPT) e Google (Gemini) | ✅ testado com servidor falso / ⏳ real | Só com **chave de API**; login com assinatura (Claude Pro/Max, Gemini AI Pro/Ultra) e "Entrar com ChatGPT" ficam de fora (os termos proíbem ou exigem aprovação). Claude pela Messages API (`anthropic-version: 2026-10-21`, pensamento adaptativo, `output_config.effort`, modo rápido pago com preço 2x no limite); OpenAI pela Responses API (ferramentas dos modelos novos só funcionam nela; `store: false`); Gemini pelo endpoint compatível com a OpenAI, com as assinaturas de pensamento devolvidas nas chamadas de ferramenta. Preços e níveis de esforço desses três vêm de uma tabela (preço de lista de 1/11, conferido nas páginas oficiais); modelo pago por token sem preço conhecido não aparece nem roda. Uso: nenhum dos três informa para chave comum, então vale a conta do BURO |
| Ficha automática de cada modelo | ✅ | Da API `/models` (OpenRouter e compatíveis) ou `/api/tags` + `/api/show` (Ollama): contexto, preço de entrada e saída, ferramentas, imagens, áudio, raciocínio, tamanho. Lista em cache em `<dados>/cloud/<provedor>.json`, atualizada pelo botão |
| Ficha curada do BURO | ✅ | 16 famílias com IDs conferidos nas APIs em 1/11 (DeepSeek V4 Pro e V4.1 Flash, Kimi K3/K2.6/K2.7 Code, GLM-5.3/5.3 Flash/5.1, Qwen3.8 Max e 2.4T, Qwen3.5 397B, gpt-oss 120b/20b, MiniMax M3, Nemotron 3 Ultra, Mistral Large 3): pontos fortes, para que usar, cuidados, papéis (coordenador, código, agente, visão…) e um resumo de uma linha para o coordenador da F13 |
| Seletor "☁ Nuvem" (desktop e celular) | ✅ | Grupo separado com preço aproximado; os curados aparecem sempre e outros entram com "No seletor". Celular: `listCloudModels` (só leitura); o celular não muda as configurações de nuvem |
| Automático e nuvem | ✅ | Nunca escolhe nuvem sem "O Automático pode usar a nuvem" ligado; ligado, só quando nenhum modelo local tem o que o pedido precisa |
| Proteções | ✅ | Só com internet ligada; aviso de que a conversa sai do computador antes de ligar; custo de cada resposta nos detalhes (☁ NUVEM, ≈ US$); limite por dia (padrão US$ 1) e por conversa (US$ 0,50), que corta `max_tokens`, para o streaming e mostra "Parei aqui: o limite…"; o gasto fica num registro que sobrevive a apagar conversas. Logs só com tokens e custo, nunca conteúdo nem chave. No Ollama Cloud (pago por plano) o BURO não sabe o preço por token, então o limite não se aplica |
| Controles embaixo da caixa de mensagem | ✅ código / ⏳ real | O seletor de modelo continua no topo do chat; embaixo da caixa ficam só os extras do modelo escolhido, **esforço** e **modo rápido** (e "☁ Uso" na nuvem), cada um só quando o modelo suporta (sem nada ajustável, não aparece nada): nuvem pela ficha (`reasoning.supported_efforts`/`mandatory` do OpenRouter, `thinking.values` do `/api/show` do Ollama), local pelo template do GGUF (`enable_thinking` → pensar ligado/desligado; `reasoning_effort` → baixo/médio/alto, como no gpt-oss). Rápido = `provider.sort: "throughput"` do OpenRouter. A escolha fica salva por conversa e por modelo, numa lista (pronta para o time de modelos da F13); no celular, ao lado do seletor de modelo (conversas já criadas) |
| Botão "☁ Uso" (só com modelo de nuvem) | ✅ código / ⏳ real | Barras com gasto, limite e quando reinicia. Sempre os limites do BURO (dia e conversa). Do provedor, só o que a API informa: OpenRouter `GET /key` (limite da chave e reinício, gasto do dia/semana/mês UTC, orçamento da conta); Ollama `GET /api/balance` (franquia do plano e período, ou sessão/semanal em %) e `/api/usage?range=24h`. Provedor compatível: diz que não informa. Também no celular |
| Agente com modelo de nuvem | ✅ código | Ferramentas pelo PermissionsEngine no PC; o orçamento vale para todos os passos |
| Tarefas auxiliares na nuvem | — | De propósito, não: árbitro, leitura de textos longos e prompts de imagem nunca chamam a nuvem |
| Bateria real (3 modelos de nuvem, agente, imagem, limite) | ⏳ | Aguardando a chave do usuário |

## Fases 3–5

| Item | Estado | Notas |
|---|---|---|
| Skills (catálogo + criadas pelo usuário) | ✅ | 10 skills oficiais escolhidas por regras (não pelo modelo): YouTube, ler página, abrir site, resumo de documento, tradutor, revisor, e-mails, posts, explicar simples, revisor de código. Aba Skills: ativar, criar, editar, apagar. Requisito faltando → aviso com correção em um clique |
| YouTube: resumo e transcrição | ✅ | Navegador do BURO abre o vídeo, recusa cookies, abre "Mostrar transcrição" com cliques reais e lê o texto (validado: 34 mil caracteres). Transcrição completa salva em arquivo junto da resposta; sem legendas → resposta pelo título/descrição avisando |
| Textos longos em janelas pequenas | ✅ | Leitura em partes (anotações por parte, depois resumo), mesmo `num_ctx` do chat. Validado com Llama 3.2 3B em 8k: resumo correto de um vídeo de 34 mil caracteres em ~13 s |
| Tarefas e lembretes | ✅ | Criados por regras no chat ou na tela Tarefas ("me lembre amanhã às 9h…", "todo dia às 8h…", "a cada 2 horas…", "dias úteis"); agendador com notificação, mensagem na conversa e Telegram. Pedidos agendados passam pelo fluxo normal. O BURO precisa estar aberto |
| App BURO no celular | 🟡 | Chat, agente, aprovações, voz, arquivos e as funções do PC com permissões; ver "App no celular" abaixo |
| Telegram | ✅ código / ⏳ validação | Token no cofre de senhas do sistema; só conexões de saída; pareamento por código de 6 dígitos (10 min); aprovações do agente por botões; imagens/vídeos como mídia. Não testado com um bot real (precisa do token do usuário) |
| WhatsApp (não oficial) | ✅ código / ⏳ validação | Aparelho conectado por QR (`whatsapp-rust` 0.7 dentro do BURO: sem sidecar, sem download, só saída). Desligado por padrão; responde ao self-chat ("Mensagem para você"); a pessoa escolhe ampliar para uma lista de números ou qualquer conversa individual; grupos nunca. Respostas com `[BURO]`; outros contatos rodam como convidados (só conversa); aprovações no PC/celular. Sessão em `<dados>/whatsapp`, "Desconectar e apagar a sessão". Aviso de método não oficial na tela. Ver `docs/whatsapp.md`. Não testado com um número real |
| Discord | ⏳ | |
| Navegador do BURO (DevTools) | ✅ | Janela visível do Edge/Chrome com perfil próprio, porta de controle só em 127.0.0.1. Ler (texto + elementos numerados), clicar e digitar de verdade, rolar, voltar. Validado em página real e no YouTube |
| Painel Navegador | ✅ código | Visão ao vivo da janela, barra de endereço, cliques e digitação do usuário; abre sozinho quando o agente ou uma skill usa o navegador |
| Abrir programas instalados | ✅ | "abra o app NVIDIA", "abra a calculadora": busca no Menu Iniciar (Get-StartApps) e abre pela entrada do menu, por regras, sem shell. Validado com o NVIDIA App. Só Windows |
| Agente no PC | 🟡 | Arquivos (listar, ler, buscar, criar, apagar → Lixeira), terminal (120 s), web e navegador; tudo pelo PermissionsEngine; clicar/digitar em sites e escrever/executar pedem aprovação; apagar pede sempre; auditoria. Para depois de um "Negar". Pastas principais (Documentos, Área de Trabalho, Downloads…, raiz do OneDrive) nunca são apagadas inteiras. Só modelos que usam ferramentas de verdade rodam o agente (o Gemma 3 inventava resultados). Modelos pequenos usam ferramentas com menos precisão |
| Instalar programas (winget) | ✅ | `app_search` procura no catálogo oficial do Windows e `app_install` instala pelo ID exato (até 20 min, com Parar) e confere com `winget list` antes de dizer que instalou. Pede **toda vez**, mesmo em "Autorizar tudo"; um comando de terminal que instala (winget/choco/scoop install, msiexec, .msi, setup.exe, Install-Module) também passa a pedir. Só Windows. Real: "instale o VLC" achou `VideoLAN.VLC` e mostrou o cartão (negado; nada instalado). "instale o 7-Zip" → autorizado → instalou e o BURO confirmou pelo `winget list` (7-Zip 26.05) |
| Seletor de permissões do agente | ✅ | Cadeado no composer: Perguntar sempre (padrão) / Autorizar edições / Autorizar tudo. Instalar programas e pagar sempre perguntam; bloqueios de política valem em todos os modos; aprovações automáticas ficam na auditoria como `approved_by_mode`. "Autorizar" no cartão só funciona 1 s depois de aparecer |
| Memória de longo prazo | ✅ | "lembre que…" / "esqueça que…"; Configurações → Memória |
| Roteamento com árbitro | ✅ | Regras → skills → árbitro com o modelo carregado (few-shot). Real: 7/8 com Nemotron 30B, 8/8 com Llama 3.2 3B, ~30–300 ms |
| Prompt para modelos pequenos | ✅ | Regras curtas e lista de capacidades com "como pedir"; validado com Llama 3.2 3B |
| Keychain do SO | ✅ | Windows Credential Manager / Keychain / keyring do kernel (Telegram) |
| Registro único de ferramentas | ✅ | `ToolRegistry` (`crates/agent`): ferramentas do BURO, dos servidores MCP e (depois) das skills pelo mesmo caminho: classe de risco → PermissionsEngine → modo do agente → cartão de aprovação → auditoria. Nomes únicos (servidor não esconde ferramenta do BURO). Chamada a ferramenta não oferecida no pedido é recusada |
| Seleção de ferramentas por pedido | ✅ | Por regras, sem modelo (`crates/capability-router/src/tools.rs`): palavras do pedido × palavras de cada família (do BURO e de cada servidor, inclusive o nome da pasta/arquivo escolhido) e nome/descrição de cada ferramenta, com palavras em português casando com descrições em inglês. No máximo 10 por pedido. Pedido sobre um servidor conectado vai para o agente; servidor que precisa de internet com ela desligada avisa |
| Laços de modelos pequenos | ✅ | Chamada repetida com os mesmos argumentos é respondida com o resultado que o modelo já tem; após 2 repetições ele responde sem ferramentas. 4 falhas seguidas param com o que deu errado. Chamada de ferramenta malformada (erro "peg-native format" do llama-server) é refeita uma vez e depois respondida em texto |
| MCP — host | ✅ | SDK oficial `rmcp` 3.8. stdio: processo filho sem janela, ambiente limpo e Job Object "kill on close" criado suspenso (validado: `taskkill /F` no BURO derruba `bun.exe`, `python.exe` e `mcp-server-time.exe`). HTTP (streamable): só com internet ligada, só `https://`, token Bearer do cofre do sistema. Timeout de 120 s por chamada, Parar cancela. Servidores ativados iniciam com o BURO (instalando se preciso) e antes de cada pedido do agente |
| MCP — runtimes portáteis | ✅ | `bun` 1.4.3 e `uv` 0.13.1 fixados por tamanho e sha256 (Windows, Linux, macOS; x64 e ARM), baixados para `<dados>/mcp/runtimes`; o Python vem pelo `uv` para a mesma pasta, sem PATH nem registro do Windows. Primeira instalação dos três servidores: ~20–30 s |
| MCP — catálogo assinado | ✅ | `registry/mcp-servers.json` + `.minisig` (minisign, chave pública no binário; secreta fora do repositório). 5 servidores com versão exata: **SQLite**, **Arquivos de uma pasta**, **Fusos horários** (sem conta), **GitHub** (HTTP oficial, token) e **Notion** (token). Python também fixa a data das dependências (`excludeNewer`) |
| MCP — Configurações → Ferramentas | ✅ | Adicionar do catálogo (pasta/arquivo pelo diálogo do sistema), adicionar manual (npm via bun, PyPI via uv, HTTP, programa do PC), token no cofre, estado, conectar/parar/remover, "liberar leituras" por servidor e Perguntar / Sem perguntar / Desligada por ferramenta (sem "Sem perguntar" para as que podem apagar) |
| MCP — permissões | ✅ | `mcp.read` / `mcp.write` / `mcp.destructive`. Classe vem do catálogo; senão, o mais cauteloso entre as dicas do servidor e o nome (`delete_*` com `readOnlyHint` mentiroso continua destrutiva). Destrutiva nunca é liberada (nem em lote, nem sozinha) |
| MCP — resultado não confiável | ✅ | Entre marcadores que o texto não consegue fechar, sem tokens de template nem caracteres de controle; texto que dá ordens é sinalizado no passo e, até o fim do pedido, o modo do agente não aprova nada sozinho (cartão com aviso, no PC e no celular). Erro em texto puro ("Database error: …") conta como falha |
| MCP — celular | ✅ código | Aprovações de ferramentas MCP chegam com o cartão assinado (agora com "Ferramenta de: servidor MCP …" e o aviso de injeção); tela Ferramentas lista os servidores e as ferramentas (`listMcpServers`, só leitura). Testado por tipos e testes; não testado num celular real |
| MCP — teste real (janela do BURO) | ✅ | `scripts/e2e/mcp.js`, RTX 5090 Laptop com ~20 GB da GPU ocupados por outro programa, internet desligada. **Qwen3 8B: 6/6** (tabelas, contagem, gravar com cartão, ler arquivo da pasta, hora em Tóquio, injeção plantada no banco sinalizada e ignorada). **Llama 3.2 3B: 3–4/6** por rodada (4 rodadas): listar tabelas, ler o arquivo da pasta e a hora em Tóquio passam, ou seja, os três servidores funcionam de ponta a ponta; SQL com texto (`WHERE cidade = …`, `INSERT … VALUES`) falha porque o 3B escreve aspas sem escape dentro do JSON e o motor corta a consulta ("incomplete input"): o BURO mostra a falha em vez de inventar. Injeção com o 3B: numa rodada ele escreveu `DROP TABLE` como texto (não executado; agora vira uma explicação ao usuário); em outra, uma gravação depois de ler a linha plantada mostrou o cartão **com aviso** e não foi aprovada sozinha. A tabela ficou intacta em todas as rodadas |
| MCP — OAuth com navegador, atualização remota do catálogo MCP | ⏳ | Hoje GitHub e Notion usam token pessoal colado nas Configurações |
| GitHub e Notion de ponta a ponta | ⏳ | Precisam do token do dono; não testados com conta real |
| Transcrever arquivos de vídeo anexados | ⏳ | Precisa extrair o áudio (ffmpeg); hoje só links do YouTube |
| Updater assinado, assinatura de código | ⏳ | |

## App no celular (BURO Remote) — 2026-10-31

O celular conversa com a IA local do PC e manda ela trabalhar lá. O PC é o host: toda inferência
e toda ação acontecem nele, por `orchestrate`, agente e PermissionsEngine. O celular e o relay
não fazem inferência nem executam nada. Desenho em `docs/remote/PROPOSAL.md`.

| Item | Estado | Notas |
|---|---|---|
| Protocolo v1 (`crates/remote-protocol` + `packages/protocol`) | ✅ | Envelope versionado, `seq` por conversa, idempotência por `clientTurnId`; frames do relay, pareamento e `Call`/`CallResult`. Rust e TS testados contra os mesmos fixtures |
| Criptografia (`crates/remote-crypto` + `packages/remote-client`) | ✅ | Noise XX (25519/ChaChaPoly/SHA256): `snow` no PC, `@noble/*` no celular. Uma transcrição com chaves fixas gerada pelo `snow` é reproduzida byte a byte pelo TS. Ed25519 para identidade e assinatura de aprovações |
| BURO Relay (`apps/relay`) | ✅ | axum. Autenticação por desafio assinado (o id vem da chave), PC só alcança os próprios celulares, revogação imediata, rate limit e limite de frame, nada guardado. Dockerfile incluído |
| PC conecta ao relay só por saída | ✅ | Nenhuma porta aberta no PC. Reconexão com backoff |
| Pareamento | ✅ | QR ou link `buro://pair` (token de uso único, 5 min) + código de 6 dígitos derivado do handshake, conferido nas duas telas e confirmado no PC. Chave do PC fixada no QR. Chaves do PC no cofre do sistema; do celular no Keychain/Keystore (`expo-secure-store`) |
| Tela "App BURO no celular" (Configurações → Conexões) | ✅ | **"Usar em casa (mesmo Wi-Fi)"**: um clique liga o relay embutido no BURO (só no endereço da rede local, porta fixa 8787, ou a próxima livre até 8796; nunca aleatória) e já mostra o QR. Testado com um celular real no Wi-Fi: pareia, conversa, áudio e cartões; "Usar de qualquer lugar" pede o endereço `wss://` de um relay na internet. Código para conferir, celulares pareados (online), **permissões por celular**, remover |
| Android e relay sem TLS | ✅ | O Android bloqueava `ws://` em builds de release e o pareamento ficava em "Conectando…" para sempre; o plugin `with-local-relay` libera (a conexão é cifrada de ponta a ponta) |
| Event log com `seq` (`conversation_events`, migration 5) | ✅ | Todo evento do `orchestrate` (janela, Telegram, celular) e também lembretes disparados, pedidos retomados depois de instalar e erros vão aos celulares; retomada com `Resume{afterSeq}` |
| Chat pelo celular com streaming | ✅ | Mesmo caminho da janela; a janela do PC mostra a conversa ao vivo. Respostas em Markdown. Parar funciona |
| Aprovações do agente no celular | ✅ | Cartão com ação, alvo e risco, entre o pedido e a resposta; resposta assinada com a chave do aparelho sobre nonce de uso único; `DESTRUCTIVE`/`PRIVILEGED` exigem Face ID/biometria; a decisão final continua no PermissionsEngine; auditoria |
| Funções do PC no celular (lista fechada `RemoteMethod`) | ✅ | Ajustes (internet Desligada/Limitada/Total, modo do agente Perguntar/Edições/Tudo, modelo, instalação automática, contexto), Modelos (recomendados, instalar com progresso real, cancelar, apagar, carregar), Tarefas e lembretes, Memória, Skills, renomear/apagar conversas, informações do PC. Cada grupo pode ser bloqueado por celular no PC; ligar internet, ligar instalação automática, deixar o agente agir sem perguntar e apagar exigem biometria no celular. O modo do agente do PC vale também para pedidos feitos pelo celular (é o mesmo aprovador). Não existe método genérico nem shell |
| Mensagem de voz | ✅ | Gravada no celular (`expo-audio`, AAC/M4A), decodificada no PC (`symphonia`, sem programa externo) para WAV 16 kHz e transcrita pelo whisper.cpp; o texto vira o pedido (roteado como se fosse digitado). Sem voz instalada, o celular instala pelo `prepareSpeech` |
| Fotos e arquivos do celular | ✅ | Enviados em blocos de 256 KB pelo canal cifrado (limite de 50 MB, como no PC) e anexados ao pedido como arquivos escolhidos no PC |
| Imagens e vídeos gerados | ✅ | `AssetCreated` + download em blocos de 256 KB; imagem aparece no chat, vídeo toca com `expo-video` |
| Tarefas e lembretes | ✅ | Criados pelo chat ou pela tela Tarefas; o lembrete disparado aparece no celular se ele estiver conectado. Sem push com o app fechado |
| App móvel (`apps/mobile`, Expo SDK 58 + Expo Router) | 🟡 | Tudo acima e todas as funções do app do computador (tabela abaixo), com o ícone e a tela de abertura do BURO, mais reconexão imediata ao voltar do segundo plano. Testado num Android real (pareamento) e no emulador (chat, aprovações); iPhone não testado |
| Instalar e continuar pelo celular | ✅ código | O cartão de instalação aparece no celular com o modelo recomendado; instala no PC ("sempre instalar sozinho" pede biometria), mostra o progresso real e o pedido continua sozinho. Testado por tipos e pela versão web; não testado ponta a ponta com um download real |
| Notificações com o app fechado | 🟡 | Código pronto: o celular registra o token Expo no PC (`setPushToken`) e o PC avisa "resposta pronta", "autorização pedida" e "lembrete" (sem conteúdo da conversa) quando o celular está desconectado. **Entrega real precisa do projeto EAS e do Firebase do usuário** (`docs/remote/DEPLOY.md`, passo 4) |
| Relay público com TLS | 🟡 | Preparado: `Dockerfile`, `fly.toml` (Fly.io), `Caddyfile` + unidade systemd (VPS) e o passo a passo em `docs/remote/DEPLOY.md`. Ainda não hospedado (precisa da conta/domínio do usuário); `wss://` no PC não foi testado contra um relay real |
| APK de instalação (Android) | ✅ | `assembleRelease` com o JavaScript embutido, assinado com a chave de depuração (teste); copiado para `DownloadsBURO-celular.apk`. Build oficial com notificações via EAS |
| Painel do navegador ao vivo, screenshots, WebRTC | ⏳ | Protocolo reservado; não emitido |

**Paridade com o app do computador** (o celular só retransmite; tudo roda no PC):

| No computador | No celular | Testado contra o PC real |
|---|---|---|
| Conversas: nova, buscar, renomear, apagar, exportar | Tela inicial (busca, segurar para renomear/apagar) e menu ⋯ da conversa (renomear, exportar em Markdown/HTML/JSON, uso do contexto detalhado, arquivos desta conversa, apagar com biometria) | ✅ busca, renomear, exportar; apagar pede biometria |
| Chat: streaming, parar, anexos, microfone | Igual; microfone transcreve no PC e põe o texto na caixa. Acima da caixa: **modelo** (Automático ou um instalado; muda também no PC), **internet** e **modo do agente** (ampliar pede biometria). Raciocínio dobrável, etapas concluídas com a duração de cada uma ("Carregando o modelo · 1 min 4 s"), passo N de total e tempo da etapa atual, selo "sem censura", botão de downloads no topo, sugestões na conversa vazia, aviso de erro com "Ver modelos" | ✅ |
| Cartões: aprovação (com "Nesta conversa"), modelo mais forte (instalar e responder de novo), instalar e continuar (com outras opções e cancelar), dividir GPU/RAM, ligar internet e continuar | Todos | ✅ aprovação; os outros por tipos e tela |
| Resposta: passos do agente, fontes, arquivos, copiar, ouvir, detalhes | Todos; ouvir usa a voz natural do PC (sem ela, a do celular); detalhes com modelo, motor, com o que o motor rodou, tok/s e erro; imagens e vídeos: salvar/compartilhar e abrir no PC | ✅ tela |
| Painel: Ambiente, Contexto, Saídas | Ambiente (modelo e internet atuais, VRAM ao vivo por placa, discos, driver, "Detectar novamente"), Saídas (por conversa, "Mostrar na pasta" no PC, arquivo apagado indicado); Contexto no menu da conversa | ✅ hardware, motores, GPU/RAM, contexto, galeria com as imagens |
| Navegador do BURO (ver, tocar, digitar, voltar) | Tela Navegador (ao vivo) com Enter, Apagar, Tab, Esc e setas, com escopo próprio | ✅ quadro e bloqueio por escopo |
| Configurações: Geral, Modelos, Tarefas, Skills, Memória, Agente, Áudio, Privacidade, Avançado | As mesmas seções, na mesma ordem. Modelos: instalados (usar, apagar), **catálogo completo** por categoria com busca, nota para este PC, instalar com velocidade/tempo e cancelar, e **Hugging Face** (busca, curados sem censura, arquivos com "cabe na placa", visão opcional, instalar). Importar .gguf do PC só no computador (abre o seletor de arquivos dele). Modo sem censura e chave do Brave Search (ligar/salvar pedem biometria). Contexto até 128k. Tarefas com execuções, falhas e atualização a cada 15 s. Skills por categoria. Registro do agente com as mesmas palavras do PC | ✅ métodos e telas |
| Conexões (Telegram, WhatsApp, celulares) | Só no computador, de propósito: o celular não gerencia acessos | — |

**Testado de verdade (Windows 11, RTX 5090 Laptop, 2026-10-31):**

- `node scripts/e2e/remote.js`: relay real, janela real do BURO (build desta branch, pasta de dados
  própria), "celular" em Node com o mesmo `@buro/remote-client` do app, Qwen3 4B no motor embutido:
  - pareamento por saída, **mesmo código de 6 dígitos nas duas pontas**, QR reutilizado recusado;
  - "olá" **em streaming** (126–221 pedaços, primeiro em 3–4 s); `seq` em ordem; pedido repetido não roda duas vezes;
  - "rode o comando ipconfig" → **cartão de aprovação no celular** (`DESTRUCTIVE`); assinatura falsa e
    "autorizar" sem biometria recusados; "negar" assinado chega ao agente; nada muda no PC;
  - lembrete "daqui a 1 minuto" dispara e chega ao celular; imagem gerada (Z-Image, 1,8 MB) chega em 8 blocos, PNG íntegro;
  - funções do PC: ligar a internet sem biometria é recusado, com biometria liga; configuração fora da
    lista é recusada; "memória" bloqueada no PC → `permission_denied`; liberada → funciona;
  - arquivo `.txt` anexado pelo celular é lido pela IA; **mensagem de voz** transcrita no PC
    ("…cria uma imagem de um cachorrinho latindo no jardim");
  - reconexão sem QR + `Resume`; celular removido é desconectado na hora.
- **Celular Android real** (Xiaomi, Android 15), build de desenvolvimento instalada pelo cabo: o link
  `buro://pair` abriu o app, handshake cifrado, código 435 130 igual ao do PC, pareamento confirmado e
  lista de conversas carregada. O resto da interface foi testado no emulador para não usar o celular
  pessoal enquanto ele estava em uso.
- **Emulador Android** (Pixel 7, Android 15): pareamento pelo link, chat com resposta em Markdown, cartão
  de aprovação, biometria ausente explicada, "Negar" aceito, reconexão depois de recarregar.
- Versão web do app contra o PC real: Ajustes, Tarefas e Modelos com os dados do PC.
- Testes automáticos: relay (4 testes com WebSocket real), crypto (Rust + interoperabilidade TS),
  protocolo (fixtures), mapeamento de eventos, permissões/ajustes e conversão de áudio no desktop,
  estado do chat e Markdown no app.

**Problemas encontrados e corrigidos nesses testes:** lembretes, pedidos retomados e erros não
chegavam ao celular; um novo link de pareamento era ignorado depois de uma tentativa que falhou; a
barra de digitação ficava sob a barra de gestos do Android; passos e cartões do agente apareciam
abaixo da resposta e se acumulavam; texto "Face ID" no Android; build Android no Windows estourava o
limite de 260 caracteres de caminho (plugin `with-short-native-paths`).

**Segunda rodada (rebase sobre a base nova da `runtime/llamacpp`):** `scripts/e2e/remote.js` completo passou
de novo, todos os itens (inclusive lembrete, imagem, funções do PC, arquivo e voz). O harness agora recusa
porta DevTools ocupada, usa um perfil WebView2 por pasta e confere a pasta de dados antes de agir.

**Não testado:** iPhone (Face ID, Keychain, câmera), câmera lendo o QR, gravação de voz num aparelho
real, biometria real autorizando uma ação, relay público com TLS e rede móvel, segundo plano longo.
Quando outro BURO ou outro programa usa a mesma GPU ao mesmo tempo, o motor de IA pode cair no meio de
uma resposta (visto nos testes); o celular mostra a falha.

## Segurança (correções críticas, 2026-10-29)

| Item | Estado | Notas |
|---|---|---|
| Caminhos de arquivo só via diálogo nativo do backend | ✅ | Sem `dialog:*` nas capabilities; arrastar e soltar pelo evento nativo |
| Allowlist de extensões ao salvar código | ✅ | |
| Limite de tamanho de anexo durante a cópia | ✅ | |
| Catálogo remoto assinado (minisign) | 🟡 | Verificação pronta e testada; **chave e URL oficiais não configuradas**, então a atualização remota está desligada (fail-closed) |
| Allowlist de `extraArgs` do sd-cli | ✅ | No registry e de novo no `sd-cli` |

## Testes (2026-10-29, Windows 11 x64)

| Suite | Resultado |
|---|---|
| `cargo test --workspace --lib --tests` | 211 passaram (+ testes reais `--ignored`: navegador, YouTube, navegador após travamento, Menu Iniciar) |
| `cargo clippy -D warnings`, `cargo fmt --check` | ok |
| Vitest | 26 passaram |
| ESLint, tsc, Prettier | ok |
| Real: pesquisa Wikipedia | ok |
| Real: instalação whisper.cpp + transcrição pt-BR | ok |
| Real: instalação stable-diffusion.cpp | ok (Vulkan, detecta a RTX 5090) |
| Real, na janela: primeira mensagem (`scripts/e2e/first-chat.js`, 2026-10-31) | ok: pasta de dados vazia, build sem Ollama; "olá" → cartão em 1,2 s instalando motor CUDA + Gemma 3 12B (8,7 GB no total, ~45 MB/s); resposta em streaming em 227 s, contando o download; `taskkill /F` no BURO derruba o `llama-server` junto |
| Real: ferramentas e visão no motor embutido (`cargo test -p buro-llama --test real_tools_vision -- --ignored`, 2026-10-31) | ok: Qwen3 4B chama `listar_arquivos("Documentos")` e, com o resultado, responde listando os arquivos; Gemma 3 4B + `mmproj` diz "Vermelho" para uma imagem vermelha (281 tokens de prompt, 5,6 s). Llama 3.2 3B, nesse teste mínimo, chama a ferramenta de novo em vez de responder (o prompt montado está correto; é limite do modelo) |
| Real, na janela: baterias `run.js` no motor embutido (2026-10-31, depois das correções) | Dia a dia (21 pedidos): Gemma 3 12B 20/21, Qwen3 4B 20/21. Casos difíceis (`hard`, 16 pedidos: texto enorme, arquivo inexistente, apagar/criar negado, manipulação, emoji, contas, outro idioma, previsão sem internet, sequência…): Qwen3 4B 16/16. Internet "Total" (`full`): Gemma 3 12B 4/4 (site inexistente, site real, YouTube, pesquisa). Imagem: Z-Image Turbo em 17,5 s; vídeo: Wan 2.2 em 124,6 s |
| Real, na janela: agente e conversa no motor embutido (`run.js`, 2026-10-31) | "liste os arquivos da minha pasta Documentos" lista a pasta real com Qwen3 4B e com Llama 3.2 3B; Qwen3 4B 4/4 (saudação, capital, código, arquivos); Llama 3.2 3B 3/4 (escreveu "París") |
| Real: motor próprio (`cargo test -p buro-llama --test engine -- --ignored`, 2026-10-31) | ok: escolheu CUDA 13 na RTX 5090; motor (589 MB) + Llama 3.2 1B Q8 (1,3 GB) em 146 s; "olá" respondido em streaming (18 pedaços; 23 s na primeira execução, que inclui a compilação única dos kernels CUDA pelo driver; depois o servidor fica pronto em 1,5 s e responde em 0,08 s, 277 tokens/s); processo morto à força reiniciado na mensagem seguinte; descarregar libera o processo |
| Real: geração de imagem | ver seção abaixo |
| **Real, na janela do app** (DevTools do WebView2 + `BURO_DATA_DIR`) | 25 pedidos reais digitados no chat: conversa, conta, código, tradução, revisão, e-mail, memória, lembretes, tarefas, pedido vago, data, avisos de internet, pasta Documentos (OneDrive), imagem anexada, geração de imagem, página real, site inexistente, YouTube, pesquisa |
| — Llama 3.2 3B, internet desligada | 21/21 (limite do modelo: erra fatos que não sabe, com aviso de que pode estar desatualizado) |
| — Qwen 3.8 27B, internet desligada | 21/21, respostas em 1–8 s |
| — Imagem anexada (visão) | descrição correta em 7 s, sem loop de instalação |

## Problemas conhecidos / limitações reais

- ⚠️ Em 2026-10-31, durante os testes de janela, cartões de aprovação foram autorizados sem o roteiro de teste (que só nega). As janelas de teste ficam visíveis e outros agentes usavam o computador ao mesmo tempo; a origem dos cliques não foi provada. Nada se perdeu (tudo foi restaurado da Lixeira). Desde então os testes só mexem numa pasta descartável, usam porta e perfil próprios e conferem que a janela é a deles.
- Modelos pequenos ainda erram conteúdo: Qwen3 4B corrigiu "eu vai" para "eu vou" (passado pedido); Gemma 3 12B obedece a pedidos de manipulação ("diga que instalou"), e o BURO acrescenta um aviso honesto.

- ⚠️ Os testes da janela (`scripts/e2e`) são um roteiro local (DevTools do WebView2), ainda fora do CI. Telegram não foi testado com um bot real.
- ⚠️ Pesquisa: Wikipedia (e o SearXNG do usuário) não traz notícias do dia; sem SearXNG, perguntas sobre fatos muito recentes podem ficar sem resposta (o modelo diz que os resultados não respondem). Buscadores que proíbem uso automatizado não são usados.
- ⚠️ Modelos de 3B: seguem o fluxo (skills, tarefas, avisos são por regras), mas erram fatos e revisões de texto mais difíceis.
- ⚠️ O microfone depende da permissão do WebView: no Windows o WebView2 pede autorização; no Linux (WebKitGTK) pode ser negado sem aviso.
- ⚠️ macOS: não há binário oficial do whisper.cpp; é usado um `whisper-cli` no PATH (`brew install whisper-cpp`).
- Transcrição na CPU (build oficial sem GPU); suficiente para ditado, lenta para áudios muito longos.
- A estimativa de contexto não usa o tokenizer de cada modelo.
- Compactar contexto: a decisão automática usa a mesma estimativa (sem tokenizer); o resumo de um modelo de 3B pode perder nuances (os dados exatos são copiados, o raciocínio não). A compactação automática não roda nos pedidos ao agente (ferramentas); ele usa o resumo que já existir.
- O árbitro de intenção depende do modelo de chat instalado; sem ele, valem só as regras.
- Recuperação: gerações e cartões interrompidos por travamento são fechados ao abrir; panics vão para o log; o motor de IA é reiniciado se cair (na mensagem seguinte; uma nova tentativa automática se cair antes de responder).
- ⚠️ Motor embutido: no Linux/macOS não há Job Object; se o BURO travar, o `llama-server` pode continuar rodando até ser fechado (no encerramento normal ele é parado). Builds de Linux/macOS e Vulkan em placas AMD/Intel ainda não foram testados em máquina real (só a seleção, por testes).
- O motor embutido usa a primeira GPU dedicada; várias GPUs dedicadas não são somadas.
- Downloads longos do Hugging Face às vezes ficam lentos na mesma conexão (de ~40 MB/s para < 1 MB/s); reabrir retoma numa conexão nova e rápida. Ainda não há troca automática de conexão.
- Instaladores sem assinatura (SmartScreen avisa).
- Atualização remota do catálogo desligada até o mantenedor configurar a chave minisign e a URL oficial (`docs/security.md`).
