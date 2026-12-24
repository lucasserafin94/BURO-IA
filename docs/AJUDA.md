# Ajuda do BURO

Guia curto da interface real do BURO, escrito a partir do código das telas. O BURO lê as seções que
combinam com a pergunta do usuário quando ele pergunta sobre o próprio app. Cada seção começa com
`## ` e deve citar só menus e botões que existem.

## Configurações → Geral

Abra pelo botão Configurações, no rodapé da barra lateral. Em Geral ficam: Modo automático (o BURO
escolhe sozinho o modelo e o motor para cada pedido), Modelo principal (usado quando o modo
automático está desligado), Instalar automaticamente o que faltar, Deixar o modelo pronto ao abrir,
Liberar a placa de vídeo quando parado (5, 15 ou 30 minutos, 1 hora ou nunca), Modo sem censura,
Aparência (tema Automático, Claro ou Escuro) e Mostrar detalhes das respostas (modelo, tokens e
tempo de cada resposta). As atualizações do BURO ficam em Configurações → Atualizações.

## Configurações → Modelos

Modelos de IA locais, que rodam neste computador. Quatro abas: Instalados (os modelos já baixados,
com o botão Remover), Descobrir (catálogo do BURO por categoria: Conversa, Raciocínio, Código,
Visão, Imagem, Transcrição, Voz, Vídeo, mais a busca no Hugging Face para qualquer arquivo GGUF), Funções e
Ajustes (instruções, temperatura e como cada modelo é carregado na memória). Para instalar um
modelo, abra Descobrir, escolha a categoria e clique em Instalar.

Em Instalados, Pasta dos modelos mostra onde os modelos novos são guardados; Escolher pasta usa outro
disco ou a pasta do Bionic ou do LM Studio, e os modelos que já estão nela aparecem na lista. Em
Funções, escolha um modelo para cada trabalho: principal, visão, código, raciocínio, agente e
subagente.

## Configurações → Nuvem

Modelos de nuvem com a sua própria chave de API: provedores, chaves de API e endereço. Primeiro
clique em Ligar… e confirme (a conversa com um modelo ☁ sai do computador). Provedores: OpenRouter
(Conectar com OpenRouter ou colar uma chave), Anthropic (Claude), OpenAI (ChatGPT), Google (Gemini),
Ollama Cloud e Compatível (qualquer serviço com a API da OpenAI: informe o endereço, que termina
em /v1, e a chave). Cole a
chave da API no campo do provedor e clique em Salvar; ela fica no cofre de senhas do sistema. A
assinatura Claude Pro/Max, ChatGPT Plus ou Gemini não vale aqui: é preciso uma chave de API paga
por token. Também ficam aqui: Atualizar lista de modelos, O Automático pode usar a nuvem, Economize
tokens no agente, o modelo de imagens da OpenAI e o Limite de gasto (US$) por dia e por conversa.

## Configurações → Tarefas

Lembretes e pedidos que o BURO faz sozinho no horário, por exemplo "me lembre amanhã às 9h de pagar
a conta". Crie aqui (Nova tarefa) ou direto no chat; cada tarefa pode ser ativada ou desativada. A
resposta chega na conversa e numa notificação do computador. O BURO precisa estar aberto (pode
ficar minimizado). Também abre pelo botão Tarefas no rodapé da barra lateral.

Uma tarefa também pode começar quando chega um arquivo numa pasta: "quando chegar um PDF em Downloads,
faça um resumo" ou "vigie a pasta Entrada e me avise". Se o nome da pasta tiver vírgula ou não for
encontrado, escreva o caminho completo entre aspas. Contam só os arquivos que chegarem depois de criar a
tarefa, direto na pasta (subpastas não), inclusive os que chegarem com o BURO fechado: ele cuida deles
quando abrir. Um arquivo leva até 1 minuto para contar, porque o BURO espera a cópia ou o download
terminar. Cada pedido recebe até 10 arquivos por vez. O que o próprio BURO grava na pasta não conta. Para
mudar qualquer coisa no computador nessas tarefas, o BURO pede sua autorização, mesmo com "Autorizar
tudo". Rodar agora repete com os últimos arquivos se não houver novos.

Se a conversa da tarefa estiver ocupada, a tarefa espera até 30 minutos e depois roda numa conversa
nova chamada Tarefas. Se o BURO fechar no meio, a tarefa aparece como interrompida: clique em Rodar
agora para repetir. Desativar ou excluir a tarefa, ou excluir a conversa em que ela está
respondendo, interrompe o que ela estiver fazendo. Depois de restaurar uma cópia do banco de dados,
as tarefas de uma vez só que já passaram do horário também aparecem como interrompidas, porque já
podem ter sido feitas; as que se repetem seguem no próximo horário.

## Configurações → Skills

Skills são caminhos prontos para tipos de pedido (resumir vídeo do YouTube, ler uma página, etc.).
O BURO escolhe a skill sozinho pelo que você escreve. Cada skill pode ser ativada ou desativada, e
você pode criar a sua com nome, para que serve, quando ativar e instruções para a IA. Também abre
pelo botão Skills no rodapé da barra lateral.

Na parte Skills de fora (SKILL.md) ficam as skills no formato do Claude Code e do Codex: uma pasta
com um arquivo SKILL.md e, às vezes, outros ao lado. O BURO mostra as que já estão nas pastas de
skills desses programas e as do projeto aberto na conversa, sem copiar nem mudar nada. Para trazer
outra, use Importar de uma pasta ou Importar de um .zip (até 300 arquivos e 20 MB). Só as importadas
têm o botão de apagar, que remove a cópia do BURO.

Todas começam desativadas, porque foram escritas por outras pessoas. Clique em Ver e ativar para ler
o texto e ver de que pasta ele vem; só depois aparece o botão de ativar. Se o texto mudar, a skill
fica desativada até você ver outra vez. O limite é de 20 ativas.

A IA usa essas skills quando pode agir no computador, inclusive em um projeto de código; em uma
conversa simples com a IA local, com ou sem arquivo anexado, elas não entram. Ela vê só o nome e a
descrição e lê o resto quando o pedido combina. Para pedir uma pelo nome, escreva a palavra skill e o nome dela, por exemplo: use a
skill revisar-contrato. Depois que a IA lê uma skill, até o fim daquele pedido o BURO pergunta antes
de cada ação que muda algo ou usa a internet, mesmo com Autorizar tudo.

## Configurações → Ferramentas (MCP)

Servidores MCP dão ao agente novas ferramentas (um banco de dados, uma pasta, o GitHub, o Notion).
Há o Catálogo verificado e Meus servidores; use Adicionar servidor para um servidor fora do
catálogo. Cada ação passa pelas mesmas permissões do agente.

Se um servidor remoto (HTTP) pede uma conta, use **Entrar pelo navegador**: o BURO abre a página de
login do próprio servidor e você entra lá; a sua senha não passa pelo BURO. O login fica no cofre do
sistema e **Sair** o apaga deste computador. Precisa da internet ligada. Alguns servidores não
aceitam esse login: nesse caso, crie um token na página deles e cole no campo do token.

## Configurações → Memória

Fatos que você pediu para o BURO lembrar em todas as conversas. Na conversa, diga "lembre que…"
para guardar ou "esqueça que…" para apagar; também dá para adicionar e apagar itens nesta tela.
Fica só neste computador.

## Configurações → Agente

Agente no computador: o que o BURO pode fazer no PC (ler arquivos; criar ou alterar arquivos, usar
sites, rodar comandos; instalar programas) e a Atividade recente, com cada ação e quem autorizou.
Peça na conversa, por exemplo "liste os arquivos da pasta Downloads". Na caixa de mensagem, escolha **Agente do computador** ou **Agente de código** para definir quem executa aquele pedido com o modelo selecionado. Ative **Até concluir** para pedidos longos: o agente tenta e confere resultados por até 512 etapas; você pode parar a qualquer momento. As permissões e confirmações do agente continuam valendo.

Numa conversa com um projeto aberto, o agente pode rodar as verificações que o projeto já tem (testes, lint, tipos e compilação, em Cargo, npm, Python e Go) e conferir os arquivos JSON e TOML que alterou. Quando ele muda código, a resposta mostra **Verificado** (uma verificação rodou depois da última mudança e passou), **Falhou na verificação** (rodou e achou erros) ou **Não verificado**. Isso vem do que rodou de verdade, não do que o modelo escreveu. Verificado não garante que não há erros: só diz que essas verificações passaram.

O agente também pode procurar e ler as suas outras conversas: peça, por exemplo, "o que decidimos em outra conversa sobre a viagem?". Ele pede autorização antes. Uma conversa marcada **Só local** só pode ser lida a partir de outra conversa **Só local**, porque as demais podem usar um modelo na nuvem.

## Configurações → Conexões

Usar o BURO fora deste computador. App BURO no celular: clique em Usar em casa (mesmo Wi-Fi), depois
em Parear um celular, e no app do celular toque em Parear e leia o QR code (para usar de qualquer
lugar é preciso um BURO Relay). Telegram: ative, crie um bot no @BotFather com /newbot, cole o token
do bot e clique em Conectar; depois use Conectar um chat e envie o código ao bot. WhatsApp (método
não oficial): ative, clique em Conectar e, no celular, WhatsApp → Configurações → Aparelhos
conectados → Conectar um aparelho e leia o QR; escolha Quem o BURO responde. Discord ainda não
existe.

## Configurações → Servidor local (API)

Deixa outros programas deste computador (VS Code com Continue ou Cline, Cursor, Open WebUI, scripts)
usarem os modelos locais do BURO. Ligue em Ligar o servidor local; a porta padrão é 11434 (a mesma
do Ollama) e pode ser trocada em Salvar porta. A API é compatível com OpenAI, Ollama e a API de
mensagens da Anthropic; a seção Como conectar mostra o endereço e a chave para copiar. Ela também
transcreve áudio (WAV, MP3, FLAC ou OGG) e gera voz (WAV, Opus ou PCM, não MP3), com o reconhecimento
de voz e a voz natural instalados no BURO. Respostas ao mesmo tempo (padrão 1) deixa outros programas
serem atendidos sem esperar o chat do BURO; é experimental e cada resposta fica mais lenta. A API não usa
o agente, os arquivos nem o terminal. Permitir instalar e apagar modelos (desligado) deixa outros
programas baixarem modelos do catálogo, com a internet ligada em Privacidade; para apagar, o BURO
pergunta na janela toda vez e, sem resposta em 2 minutos, não apaga. Em Usar com Claude Code, Codex e
OpenCode, escolha o modelo e clique em Abrir numa pasta: o BURO abre o agente de código num
terminal, já usando o modelo deste computador.

## Configurações → Áudio

Voz para texto (o modelo de voz é instalado no primeiro clique no microfone; a transcrição é feita
neste computador), Voz das respostas (Instalar a voz natural) e Voz simples do sistema, com a
escolha da voz e da velocidade.

## Configurações → Privacidade

Acesso à internet (Desligada, Limitada ou Total), SearXNG opcional, Buscador da web (Brave Search,
com chave grátis de api.search.brave.com, para notícias e preços do dia) e onde ficam o banco de
dados, os modelos e os registros (logs).

O BURO faz uma cópia do banco de dados por dia, na pasta backups ao lado dele, e guarda as 5 mais
novas; também faz uma antes de uma atualização que muda o banco. Se o banco estragar, o BURO avisa ao
abrir e pergunta antes de restaurar uma cópia. Uma conversa excluída continua nessas cópias até elas
serem trocadas pelas mais novas.

Uma cópia restaurada volta com o celular, o Telegram e o WhatsApp desligados: antes de ligar, veja em
Configurações → Conexões quem pode usar o BURO. Ele também volta a perguntar antes de agir no
computador. O arquivo com defeito fica na pasta damaged, ao lado do banco, por pelo menos 30 dias;
depois disso, com o BURO funcionando bem, ele é apagado sozinho, com as conversas excluídas que ainda
estavam nele.

## Configurações → Atualizações

Mostra a versão instalada do BURO. Atualizar agora procura a versão mais nova no GitHub do BURO e,
se houver, baixa, confere a assinatura, instala e reinicia o BURO; conversas e modelos ficam como
estão. Procurar ao abrir avisa no topo quando sai uma versão nova, e Instalar sozinho instala essa
versão sem perguntar, quando não há resposta nem tarefa em andamento. Uma versão com assinatura que
não confere é recusada.

## Configurações → Avançado

Motor de IA (o motor do BURO, llama.cpp embutido: Procurar versão nova do motor e Atualizar o motor,
Tipo do motor para trocar entre CUDA 13, CUDA 12, Vulkan e CPU, e Voltar para a versão anterior),
Modelos na memória, Catálogo de modelos, Quando
um modelo não couber na placa de vídeo (perguntar antes de usar a RAM, usar a RAM ou só placa de
vídeo), Janela de contexto, Mostrar detalhes técnicos nas respostas e Hardware (detalhes).

## Barra lateral e painel à direita

Barra lateral: Nova conversa, Buscar conversas (procura nos títulos e no texto das mensagens, com ou
sem acento e pelo começo das palavras; clique num trecho encontrado para abrir a conversa naquela mensagem), o histórico (renomear e excluir em cada conversa) e,
no rodapé, os botões Tarefas, Skills e Configurações. Painel à direita: Ambiente, Contexto (quanto
da janela de contexto está em uso), memória de vídeo e RAM, e Saídas (código, arquivos, imagens,
vídeos e áudios da conversa, com botão para baixar).

## Rolagem, avisos e ramificações

Você pode subir para ler mensagens ou ações antigas enquanto o modelo trabalha. A seta para baixo volta à mensagem ou ação mais recente. Se outra conversa terminar, um aviso permite abri-la e o resultado fica indicado na barra lateral até você entrar nela.

O que você escreve e anexa fica na conversa em que começou. A palavra Rascunho, na barra lateral, marca a conversa com uma mensagem não enviada. O texto volta mesmo depois de fechar o BURO (os anexos não); em conversas só locais, ele some ao fechar.

Abra **Ramificações da conversa** no topo para copiar a conversa até aqui, ou clique em **Ramificar daqui** numa mensagem para escolher o ponto de origem. Adicione os ramos e defina um modelo, um agente e uma tarefa inicial opcional para cada um. **Dividir com o modelo principal** preenche sugestões de tarefas pelo modelo selecionado ou pelo coordenador do Guru. Revise as sugestões e clique em **Criar ramificações** para iniciar. Os ramos continuam separados e podem ser reabertos pelo mesmo menu. Diferentes modelos no motor local podem aguardar a vez.

**Regenerar** responde de novo à sua última mensagem e **Editar** muda uma mensagem sua. O que havia antes não se perde: use as setas **‹ 2/3 ›** embaixo da resposta para ver as outras versões. O que veio depois vai junto com cada versão, e só a versão na tela conta para o BURO, para a busca e para o celular. Se a nova resposta falhar sem escrever nada, a anterior volta sozinha; o texto que você editou vai para a caixa de mensagem. Excluir a conversa apaga todas as versões.

Quando aparecer "A resposta foi cortada pelo limite de tamanho", clique em **Continuar** para receber o resto. Clicar num link ou numa fonte de uma resposta mostra o site e pergunta antes de abrir no seu navegador.

Fórmulas aparecem desenhadas e o código fica colorido quando a resposta termina, tudo sem internet. Linguagens que o BURO não conhece e códigos muito longos continuam sem cor. Os botões Copiar e Baixar entregam sempre o código original.

Os menus e as janelas funcionam pelo teclado: setas, Início e Fim, ou a primeira letra para escolher num menu; Esc fecha e volta para o botão de onde você saiu.

## Atalhos do teclado

- **Ctrl+K** (⌘K no Mac): abre uma caixa com conversas, comandos e configurações. Escreva para
  procurar, use as setas para escolher, Enter para abrir e Esc para fechar.
- **Enter** envia a mensagem; **Shift+Enter** pula uma linha.
- **Ctrl+Enter** (⌘Enter no Mac) envia uma mensagem que você está editando; **Esc** cancela.
- **Tab** passa de um botão para o outro, e **Enter** aperta o botão.

## Controles da caixa de mensagem

Abaixo da caixa de mensagem: o seletor de Modelo (Automático, Neste computador ou ☁ Nuvem), o
Esforço de raciocínio quando o modelo permite (Sem pensar, Mínimo, Baixo, Médio, Alto, Máximo), o
globo da internet (Desligada, Limitada ou Total), o cadeado de permissões do agente (Perguntar
sempre, Autorizar edições ou Autorizar tudo), o clipe para anexar arquivos (código, texto, PDF,
Word, Excel, PowerPoint, imagens e áudio) e o microfone para falar. Enquanto responde, o botão Parar
interrompe a resposta. Mesmo em Perguntar sempre, ler arquivos e comandos do terminal que só leem
(listar pastas, ler um arquivo, Get-Process, git status; no Windows) rodam sem cartão; com a internet Total,
abrir e ler páginas também. Clicar e digitar em sites, escrever, apagar e os outros comandos pedem.

## Como conectar o Claude ou o ChatGPT

Claude, ChatGPT e Gemini entram pela chave de API, em Configurações → Nuvem. Clique em Ligar… e
confirme. No provedor Anthropic (Claude), OpenAI (ChatGPT) ou Google (Gemini), cole a chave da API
e clique em Salvar. A chave é criada no site do provedor (o link aparece na tela) e a cobrança é por
token. A assinatura do Claude, do ChatGPT ou do Gemini não serve. Outra opção é o OpenRouter: uma
conta só para Claude, GPT, Gemini e outros. Depois escolha o modelo ☁ no seletor de Modelo, abaixo
da caixa de mensagem.

## Como instalar ou trocar de modelo

Instalar: Configurações → Modelos → Descobrir, escolha a categoria e clique em Instalar (ou peça na
conversa, por exemplo "crie uma imagem…", e o BURO instala o que faltar). Trocar o modelo da
conversa: use o seletor de Modelo abaixo da caixa de mensagem. Trocar o modelo padrão: Configurações
→ Geral → Modelo principal, com o Modo automático desligado. Modelos maiores raciocinam melhor e
pedem mais memória.

## Como usar pelo celular, Telegram ou WhatsApp

Tudo fica em Configurações → Conexões. Celular: Usar em casa (mesmo Wi-Fi) → Parear um celular → no
app BURO do celular, Parear. Telegram: crie o bot no @BotFather, cole o token, clique em Conectar e
envie o código ao bot. WhatsApp: ative, clique em Conectar e leia o QR em WhatsApp → Configurações →
Aparelhos conectados → Conectar um aparelho.

## Como usar o BURO em outros programas (servidor local)

Configurações → Servidor local (API) → Ligar o servidor local. O endereço padrão é
http://127.0.0.1:11434, compatível com OpenAI, Ollama e Anthropic. Em Como conectar há o endereço e
a chave para copiar no VS Code, no Cursor ou no Open WebUI.

## Comando buro no terminal

O BURO vem com o comando buro, que usa o servidor local: ligue-o em Configurações → Servidor local
(API) e copie o comando pronto em Comando buro no terminal. Exemplos: buro list (modelos), buro run
<modelo> (conversa; Ctrl+C para a resposta, /sair termina), buro run <modelo> "pergunta", buro ps
(na memória), buro stop <modelo>, buro status e buro --help. buro pull e buro rm precisam de
Permitir instalar e apagar modelos. Com a chave ligada, ponha-a na variável BURO_API_KEY.
