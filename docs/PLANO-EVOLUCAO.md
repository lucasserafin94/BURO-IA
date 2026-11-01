# Plano de evolução do BURO — IA local de nível mundial

Data: 2026-11-01. Base: `main` em `c51f945`.

Este plano cobre os itens 1, 2, 3, 5, 6, 7, 8, 9, 10 e 11 da comparação com LM Studio,
Jan, Msty, AnythingLLM e Open WebUI. O item 4 (servidor local compatível com a API da
OpenAI) ficou de fora, porque não foi pedido; entra depois se o dono quiser.

O objetivo não é copiar os concorrentes. Para cada item há uma seção **"Além dos concorrentes"**
com o que o BURO faz melhor.

## Regras que valem para tudo

- **Independente.** Nada exige programa instalado fora do BURO. O que precisar de runtime
  (Python, Node, modelos) é baixado sob demanda para a pasta do BURO, com versão e sha256
  fixados, como já é feito com o `llama-server` e o `sd-cli`.
- **Tudo pelo backend Rust e pelo PermissionsEngine.** Nenhuma ferramenta nova fala direto
  com o frontend ou com o celular. Cada ação tem classe de risco e respeita os modos
  Perguntar sempre / Autorizar edições / Autorizar tudo.
- **Escala com o hardware.** Cada recurso tem um caminho para PC fraco (modelo menor, CPU,
  menos contexto) e diz com clareza quando não dá. Nunca um botão que não funciona.
- **Celular junto.** Cada fase termina com o recurso no app do celular (novos
  `RemoteMethod` ou eventos), ou com o motivo escrito de por que não.
- **Pronto = testado de verdade.** Testes unitários, uma bateria real na janela do app
  (`scripts/e2e`) e uma linha atualizada em `docs/STATUS.md`.
- **Uma branch por fase** (`feat/motor-rapido`, `feat/mcp`, …), commits pequenos.

## Ordem e dependências

| Onda | Fases (podem rodar em paralelo) | Depende de |
|---|---|---|
| 0 — Fundação | F5 Motor mais rápido · F1 Ferramentas e MCP | — |
| 1 — Conhecimento e mídia | F2 Skills SKILL.md · F3 Base de conhecimento · F8 Voz · F9 Imagem | F2 usa o registro de ferramentas da F1 |
| 2 — Agentes | F6 Pesquisa profunda · F7 Agente de código · F11 Comparar e assistentes | F6 e F11 usam a F3; F7 usa a F1 |
| 3 — Controle do PC | F10 Controle da tela | F1 (ferramentas) e F5 (visão rápida) |

Fases da mesma onda mexem em crates diferentes e podem ir para sessões separadas, cada
uma na sua worktree.

---

## F5 — Motor mais rápido (item 5)

Hoje o `llama-server` (b12007) roda com `-c`, `-np 1`, `-ngl` e `--mmproj`, sem flash
attention, sem cache compactado e sem decodificação especulativa
(`crates/llama/src/engine.rs`, `server_args`).

1. **Flash attention** (`-fa auto`): menos memória e mais velocidade em contexto longo.
2. **Cache KV compactado** (`--cache-type-k/-v q8_0`) quando o contexto pedido não cabe em
   f16. A conta de memória (`memory.rs`, `kv_bytes_from_info`) passa a usar o tipo de cache
   real (f16 = 2 bytes, q8_0 = 1, q4_0 = 0,5).
3. **MoE grande além da VRAM**: `--n-cpu-moe N` calculado pela conta de memória, mantendo
   atenção na GPU e especialistas na RAM. Permite rodar modelos de 30B a 120B que hoje são
   recusados.
4. **Decodificação especulativa**: `--spec-type draft-mtp` nos modelos com cabeça MTP
   (Qwen3.6 e similares), e um modelo rascunho pequeno da mesma família nos outros.
   Exige atualizar o `llama.cpp` fixado para uma versão com o PR #22673; conferir as flags
   na versão fixada antes de usar.
5. **Reuso de cache do prompt** (`--cache-reuse`) para conversas longas não reprocessarem
   tudo a cada mensagem.

**Além dos concorrentes:** o BURO escolhe sozinho a combinação certa pelo hardware e pelo
modelo (o LM Studio deixa isso em caixas de seleção). Painel "Velocidade" mostra tok/s
antes e depois e explica em uma frase o que foi ligado.

**Aceite:** benchmark fixo (mesmo prompt, mesmo modelo) no RTX 5090 Laptop e num PC só CPU,
registrado em `docs/RELATORIO-TESTES.md`; nenhuma regressão de qualidade nas baterias 1–4.

## F1 — Ferramentas e MCP (item 1)

1. **Registro único de ferramentas** no `crates/agent`: as ferramentas atuais, as do MCP e
   as das skills passam pelo mesmo caminho (`ToolSpec` + classe de risco + PermissionsEngine).
2. **Host MCP** com o SDK oficial em Rust (`rmcp`):
   - Servidores **stdio** rodam como processo filho no Job Object do BURO (morrem com ele).
   - Servidores **HTTP** só com internet ligada; OAuth com tokens no cofre do sistema.
   - Servidores que precisam de Node ou Python usam um runtime portátil baixado para a pasta
     do BURO (`bun`/`uv` fixados), sem instalar nada no sistema.
3. **Catálogo curado** de servidores MCP (GitHub, SQLite, Notion, Google Drive, calendário…)
   com versão fixada, mais "Adicionar servidor" manual para quem sabe o que está fazendo.
4. **Permissões por servidor e por ferramenta**: o padrão é perguntar; ferramentas que só
   leem podem ser liberadas por servidor; nada destrutivo é liberado em lote.

**Além dos concorrentes:**
- **Seleção de ferramentas por pedido.** O roteador escolhe as 5–10 ferramentas relevantes
  para cada pedido, em vez de despejar todas no prompt. É isso que faz modelos de 3B–8B
  usarem MCP bem; no LM Studio e no Jan, muitas ferramentas afogam modelos pequenos.
- Aprovações de ferramentas MCP aparecem no celular com o mesmo cartão assinado.
- Resultado de ferramenta é tratado como dado não confiável (mesma proteção da web).

**Aceite:** três servidores do catálogo funcionando de ponta a ponta com Llama 3.2 3B e
Qwen3 8B; teste de prompt injection vindo de um resultado de ferramenta.

## F2 — Skills no padrão SKILL.md (item 2)

1. **Leitor de SKILL.md** (frontmatter `name`/`description` + corpo + arquivos anexos) no
   `crates/skills`.
2. **Carregamento progressivo**: só nome e descrição entram no prompt; o corpo é lido
   quando a skill é escolhida. Mantém modelos pequenos funcionando.
3. **Importar** de pasta, `.zip` ou link do GitHub (este último só com internet ligada).
4. **Antes de instalar**, o BURO mostra o que a skill faz: arquivos, scripts e ferramentas
   que pede. Scripts só rodam no sandbox da F7 e com permissão.
5. As 10 skills oficiais viram SKILL.md, assinadas como o catálogo de modelos já é.

**Além dos concorrentes:**
- **Análise de segurança** na importação: lista comandos perigosos, rede e caminhos fora
  da pasta da skill, e bloqueia as que tentam esconder instruções. Já foram encontradas
  centenas de skills maliciosas em repositórios públicos.
- "Crie uma skill que…" pelo chat gera um SKILL.md válido, testado antes de salvar.

**Aceite:** importar 5 skills públicas reais; uma skill maliciosa de teste é bloqueada com
explicação clara.

## F3 — Base de conhecimento (item 3)

Hoje o BURO procura por palavras dentro de um documento por vez (`longtext.rs`).

1. **Novo crate `crates/knowledge`**: dividir em trechos, guardar no SQLite com FTS5
   (busca por palavras, BM25) e vetores (busca por significado).
2. **Embeddings e reordenação locais** pelo próprio `llama-server` (`--embedding` e
   `--reranking`) com modelos pequenos (≈0,3–0,6B), escolhidos pelo hardware e instalados
   sob demanda.
3. **Pastas sincronizadas**: o usuário aponta uma pasta; o BURO indexa, acompanha mudanças
   e reindexa só o que mudou (hash por arquivo).
4. **Busca híbrida + reordenação**, com citações clicáveis que abrem o arquivo no trecho.
5. PDF, Word, planilhas, Markdown, código e e-mails exportados; OCR de PDF escaneado depois.

**Além dos concorrentes:** funciona 100% offline com os modelos de embedding instalados
sozinhos (o AnythingLLM e o Open WebUI pedem configuração); a mesma base serve ao chat, à
Pesquisa profunda (F6) e aos Assistentes (F11); dá para perguntar pelo celular sobre os
documentos do PC.

**Aceite:** uma pasta real com 500+ arquivos indexada; 20 perguntas com resposta conhecida,
com a taxa de acerto e a fonte certa registradas no relatório.

## F8 — Voz em tempo real (item 8)

Hoje: whisper.cpp para ditado, Piper para ler e responder em áudio.

1. **Modo conversa**: detecção de voz (VAD), transcrição contínua, resposta falada
   começando na primeira frase pronta (sem esperar o texto todo).
2. **Interromper falando**: a voz do BURO para quando o usuário fala.
3. **Voz mais natural e rápida**: avaliar Kokoro e outras vozes locais em pt-BR contra o
   Piper; ficar com a que ganhar em teste cego.
4. **Clonagem de voz** (Chatterbox ou XTTS) só da própria voz, com gravação de
   consentimento e marca d'água; recusada para vozes de terceiros.
5. No celular: modo conversa pelo relay, com o áudio processado no PC.

**Além dos concorrentes:** nenhum dos cinco tem conversa por voz local completa com
interrupção e celular. Meta de latência: resposta começa a tocar em menos de 1,5 s numa GPU
média.

**Aceite:** 10 minutos de conversa real medindo a latência; teste de interrupção.

## F9 — Imagem avançada (item 9)

Hoje: geração e edição da imagem inteira (img2img) com stable-diffusion.cpp, e vídeo curto.

1. **Retoque por máscara** (inpainting): pincel na imagem para marcar a área, mais "troque o
   céu" pelo chat.
2. **Aumento de resolução** (ESRGAN pelo `sd-cli`).
3. **Estilos (LoRA)** do catálogo, fixados com sha256, e **controle de pose/contorno**
   (ControlNet).
4. **Variações** em lote e histórico de seeds para refazer igual.
5. **Vídeo mais longo** encadeando trechos, com a última imagem de um como início do outro.

**Além dos concorrentes:** máscara automática — o modelo de visão acha o objeto citado
("o carro", "o céu") e cria a máscara sozinho, sem pincel. Tudo sob demanda e só o que
cabe na placa.

**Aceite:** cada recurso com um caso real no relatório e o tempo medido no PC de referência.

## F6 — Pesquisa profunda (item 6)

1. **Planejar** sub-perguntas → **buscar** (Wikipedia, SearXNG, Brave) → **ler** as páginas
   (leitura em partes já existente) → **reordenar** trechos (F3) → **anotar** → **relatório**
   com citações numeradas.
2. **Progresso visível** (pergunta atual, fontes lidas), com Parar e Continuar.
3. **Orçamento** de tempo e de páginas escolhido pelo usuário (rápida / normal / profunda).
4. O relatório vira arquivo em Saídas (Markdown e PDF).

**Além dos concorrentes:**
- **Local + web juntos**: a base de conhecimento (F3) entra como fonte, ao lado da web.
- **Passo de verificação**: cada afirmação do relatório é conferida contra o trecho citado;
  o que não tem apoio é marcado ou removido.
- Funciona com a internet em "Limitada" (só Wikipedia) e diz isso no relatório.

**Aceite:** 5 temas reais; cada citação conferida à mão no relatório de testes.

## F7 — Agente de código completo (item 7)

1. **Sandbox de código**: Python portátil (python-build-standalone fixado) num processo
   com limites de CPU, memória e tempo (Job Object), sem rede por padrão e preso a uma
   pasta de trabalho. Gráficos e arquivos gerados aparecem no chat e em Saídas.
2. **Visualização ao vivo**: HTML/JS gerado roda numa janela isolada (webview separado, CSP
   sem rede), atualizada a cada mudança.
3. **Modo projeto**: abrir uma pasta; o agente propõe mudanças como diff por arquivo; o
   usuário aprova arquivo por arquivo; ponto de restauração antes de cada rodada (git
   interno ou cópia) com "Desfazer".
4. **Rodar testes** do projeto no sandbox e corrigir até passar, com limite de tentativas.
5. Recomendação de modelo de código pelo hardware (família Coder) com "Instalar e continuar".

**Além dos concorrentes:** tudo local e no mesmo app do chat; o LM Studio e o Jan não têm
sandbox nem diff. Aprovar mudanças pelo celular.

**Aceite:** criar um app pequeno do zero, corrigir um bug num projeto real e um script de
análise com gráfico, todos registrados no relatório.

## F11 — Comparar modelos e assistentes (item 11)

1. **Comparar**: o mesmo pedido para 2–3 modelos, lado a lado, com tok/s e memória. Como só
   cabe um modelo na placa por vez, roda em sequência, trocando sozinho, e mostra o progresso.
2. **Votar** no melhor; o voto ajusta a recomendação de modelo daquele tipo de tarefa.
3. **Assistentes / projetos**: cada um com instruções, modelo padrão, pastas da base de
   conhecimento (F3), skills, servidores MCP e modo de permissão próprios.

**Além dos concorrentes:** a comparação respeita a memória do PC (o Msty roda em paralelo e
estoura placas pequenas); os assistentes valem também no celular e no Telegram.

**Aceite:** comparação de 3 modelos num PC de 8 GB de VRAM sem falha de memória.

## F10 — Controle da tela (item 10)

1. **Árvore de acessibilidade primeiro** (Windows UI Automation): clicar em botões pelo nome,
   que é mais preciso e mais seguro que clicar em pixels.
2. **Visão como apoio**: captura de tela + modelo de visão de GUI (UI-TARS ou Qwen-VL em
   GGUF) quando o programa não expõe acessibilidade.
3. **Segurança acima de tudo**:
   - Cada ação passa pelo PermissionsEngine; em "Perguntar sempre", cada clique é aprovado.
   - Nunca digita senhas nem dados de cartão; lista de programas bloqueados (bancos,
     gerenciadores de senha, configurações do sistema).
   - Moldura visível na tela enquanto o agente controla e atalho de emergência para parar.
   - Capturas de tela nunca vão para o log.
4. No celular: ver a tela ao vivo e aprovar cada passo.

**Além dos concorrentes:** os agentes abertos (Agent S, UI-TARS Desktop) clicam em pixels e
avisam para usar uma máquina virtual; o BURO usa acessibilidade, permissões por ação e
bloqueios fixos para rodar com segurança no PC real.

**Aceite:** 10 tarefas reais (Bloco de Notas, Explorador, Configurações do app NVIDIA…);
teste de que programas bloqueados e campos de senha são recusados.

---

## F12 — Modelos na nuvem com a chave do usuário

Modelos grandes demais para qualquer PC doméstico (700 bilhões a mais de 1 trilhão de
parâmetros, como DeepSeek V4 Pro, Kimi K2.6 e GLM-5.1) usados pela internet, pagos pelo
usuário direto ao provedor. O BURO não cobra nem intermedeia pagamento.

1. **Conector de nuvem** em `crates/runtime` (`CloudAdapter`), no formato de chat da OpenAI,
   que já é o do `llama-server`: streaming, ferramentas (tools), imagens e raciocínio.
2. **Provedores**: OpenRouter (uma chave, centenas de modelos), Ollama Cloud, Anthropic
   (Claude), OpenAI (ChatGPT) e Google (Gemini), mais "Outro provedor compatível"
   (endereço + chave). Chaves de API no cofre do sistema. Login com a assinatura do Claude
   ou do Gemini fica de fora (os termos proíbem em apps de terceiros); "Entrar com ChatGPT"
   só se a OpenAI aprovar o BURO.
3. **Ficha de cada modelo, automática**: a lista vem da API do provedor (`/models`):
   contexto máximo, preço de entrada e saída, se aceita ferramentas, imagens, áudio e
   raciocínio, e o tamanho quando informado. Por cima, uma **ficha curada do BURO** para os
   principais (pontos fortes, para que usar, cuidados de formato), para o BURO saber o
   potencial de cada um sem adivinhar.
4. **No seletor de modelo**, os da nuvem aparecem separados e marcados "☁ Nuvem", com o
   preço aproximado; o Automático nunca escolhe nuvem sem o usuário ter ligado essa opção.
5. **Proteções**: desligado por padrão; só com internet ligada; aviso claro de que a
   conversa sai do computador; custo estimado por resposta e **limite de gasto** por dia
   e por conversa; nada de conteúdo de mensagens nos logs.
6. **Celular**: escolher modelo de nuvem e ver o custo; quem chama a nuvem é sempre o PC.
7. **Uso e limites**: botão no composer (só com modelo de nuvem) que abre um painel com o
   gasto e os limites do período, com barras e quando reinicia, usando só o que o provedor
   informa (OpenRouter: `/api/v1/key`) mais o gasto contado pelo BURO.
8. **Controles do modelo embaixo do chat**: seletor de modelo, esforço (baixo/médio/alto ou
   pensar ligado/desligado) e modo rápido, cada um só quando o modelo suporta. Vale para
   nuvem e para locais (`enable_thinking`, `reasoning_effort`).

**Aceite:** conversa, agente com ferramentas e imagem anexada funcionando com 3 modelos de
nuvem; o limite de gasto para a conversa quando atingido; sem chave, nada de nuvem aparece
como disponível.

## F13 — Guru: vários modelos na mesma conversa

Uma conversa pode ter um **time de modelos**: locais (um ou vários) e de nuvem, cada um
com um papel. Eles conversam entre si dentro do mesmo chat, e o usuário vê quem fez o quê.

1. **Time da conversa**: o usuário adiciona modelos à conversa (locais, de nuvem, de imagem,
   de voz). Um deles é o **coordenador** (pode ser o grande da nuvem ou um local).
2. **Coordenação automática**: o coordenador recebe as fichas do time (F12: pontos fortes,
   custo, velocidade, local ou nuvem) e uma ferramenta `delegar(modelo, tarefa)`. Ele divide
   o pedido, manda cada parte ao modelo certo e junta as respostas.
3. **Escolha manual**: `@nome` na mensagem manda a tarefa a um modelo específico
   ("@qwen-local resuma este arquivo", "@kimi revise o resumo").
4. **Tarefas em paralelo**: geração de imagem, vídeo, áudio e tarefas longas viram trabalhos
   em segundo plano; o chat continua fluindo e, quando termina, o BURO avisa na conversa
   ("Sua imagem ficou pronta") com o resultado.
5. **Vários modelos locais ao mesmo tempo**: um `llama-server` por modelo, cada um na placa
   certa (`--device`) com a conta de memória por placa. Com uma placa só, modelos pequenos
   dividem a placa se couberem; se não, entram numa fila com troca automática. Com várias
   placas, 4–5 modelos locais rodando juntos.
6. **Privacidade entre modelos**: o usuário pode marcar "só local" numa conversa ou num
   arquivo; o coordenador nunca manda esse conteúdo para um modelo de nuvem. Cada mensagem
   mostra quais modelos viram aquele conteúdo.
7. **Interface**: cada resposta mostra o autor (nome, local ou nuvem, custo); painel do time
   com o que cada modelo está fazendo agora; no celular, o mesmo.
8. **Controles por modelo**: embaixo do chat, cada modelo do time mostra os próprios
   controles (esforço, pensar, modo rápido) e, se for de nuvem, o botão de uso e limites.
   Só aparece o que aquele modelo suporta. Na F12 isso existe para um modelo; aqui vira lista.
9. **Contexto por modelo**: com mais de um modelo no time, a seção Contexto do painel lista
   cada um (uso, janela, o que já foi compactado). Cada modelo tem "Compactar agora", e há
   "Compactar todos". A compactação de um modelo só é feita antes (ver "Compactar contexto"
   abaixo) e aqui vira lista.

## Compactar contexto (um modelo)

Quando a conversa enche a janela do modelo, as mensagens antigas viram um resumo fiel
(decisões, fatos, nomes, números, arquivos, pedidos em aberto) e as recentes ficam
inteiras. Automático perto do limite, e botão "Compactar agora" na seção Contexto do painel.
O original nunca é apagado: o usuário vê o resumo e pode desfazer. Base para o item 9 da F13.

**Além dos concorrentes:** o Msty compara modelos lado a lado, mas não os faz trabalhar
juntos; nenhum app local tem um coordenador que mistura nuvem e locais, com tarefas em
paralelo e regras de privacidade por conteúdo.

**Depende de:** F12 (fichas e conector de nuvem), F5 (motor) e F1 (registro de ferramentas).
O motor hoje roda um modelo por vez (`keep_only`); a F13 muda isso, então começa depois que
a F5 for juntada, para as duas não mexerem no motor ao mesmo tempo.

**Aceite:** uma conversa com coordenador na nuvem + modelo local de texto + modelo local de
imagem: o pedido é dividido, a imagem fica pronta enquanto o chat continua, e um conteúdo
"só local" nunca aparece na requisição de nuvem (conferido no teste).

---

## Primeiros passos

1. Começar a Onda 0: F5 e F1 em sessões separadas, cada uma na própria worktree a partir do
   `main`. A F12 pode rodar junto (mexe em `crates/runtime` e na tela de modelos). A F13
   começa quando F5, F1 e F12 estiverem juntadas.
2. Ao fim de cada fase: testes, bateria real, `docs/STATUS.md`, e pedir ao dono antes de
   juntar no `main` ou enviar ao GitHub.
