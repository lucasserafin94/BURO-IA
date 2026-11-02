# Primeira instalação no Windows

Guia para quem vai instalar o **BURO IA 0.2.0** e usar pela primeira vez. O desenvolvimento
(Rust, Node, compilar o código) está no [README](../README.md#desenvolvimento).

Os arquivos desta versão:

| Arquivo | O que é | SHA-256 |
|---|---|---|
| `BURO-AI_0.2.0_x64-setup.exe` | Instalador NSIS, só para o usuário atual, interface em português | `31589a33330e189f91d2890ec438e1d07873e0e35b8f9629ecdbcb5a6d2fd2f2` |
| `BURO-AI_0.2.0_x64_pt-BR.msi` | Instalador MSI em pt-BR | `176ecd0c30d40ab96ff0e18b22eb542ddb1e8b95e7b561fb9ac3e37891868d27` |

Eles foram gerados a partir do commit `6456a99`. **Não estão assinados.** **Não incluem** as
correções posteriores de segurança (diálogos de arquivo só no backend e catálogo remoto com
minisign). Para o uso local do dia a dia o fluxo abaixo é o do instalador 0.2.0.

Não executei estes instaladores neste ambiente (ele é Linux). O que vem do código ou do
template do Tauri está dito com a fonte. O que não deu para confirmar está em
[O que não foi verificado](#o-que-não-foi-verificado).

## 1. O que o computador precisa

- Windows 10 ou Windows 11, **64 bits**.
- Espaço em disco para o aplicativo e, principalmente, para os modelos. O aplicativo só deixa
  baixar se o arquivo couber com uma margem de cerca de 5%.
- Memória: veja a tabela no [README](../README.md#para-usar-os-instaladores-020). Na primeira
  tela o próprio BURO diz se a máquina está excelente, muito boa, boa para modelos compactos
  ou limitada.
- Internet na primeira vez, para baixar o Ollama (se faltar), o modelo de conversa e, se o
  Windows pedir, o WebView2.
- Placa de vídeo dedicada é opcional. Sem ela, o BURO recomenda modelos pequenos que rodam no
  processador. Geração de imagem prefere Vulkan; se a GPU dedicada não reportar Vulkan, o
  motor de imagem usa a build de CPU.

O chat precisa do [Ollama](https://ollama.com/download). Voz e imagem instalam os próprios
motores dentro da pasta de dados do BURO, na primeira vez que você usa.

## 2. Baixar

Abra a release **v0.2.0**:

<https://github.com/lucasserafin94/BURO-IA/releases/tag/v0.2.0>

Enquanto a release estiver em rascunho, o link só aparece para quem tem acesso ao repositório.
Baixe um dos dois arquivos:

- **`.exe`**, se quiser instalar só na sua conta do Windows, sem instalador de sistema.
- **`.msi`**, se preferir o instalador do Windows, já em português.

Os dois instalam o mesmo aplicativo (`productName`: BURO AI, versão 0.2.0).

## 3. Conferir o SHA-256

No PowerShell, na pasta onde o arquivo foi salvo:

```powershell
Get-FileHash .\BURO-AI_0.2.0_x64-setup.exe -Algorithm SHA256
Get-FileHash .\BURO-AI_0.2.0_x64_pt-BR.msi -Algorithm SHA256
```

O campo `Hash` tem de ser exatamente o da tabela do início deste guia (letras maiúsculas ou
minúsculas não importam). Se for diferente, apague o arquivo e baixe de novo. Não instale.

## 4. Aviso do SmartScreen

Os instaladores não têm assinatura de código. O `docs/STATUS.md` registra que o SmartScreen
avisa. No Windows em português, ao abrir o `.exe`, a tela costuma ser:

**O Windows protegeu o seu PC**

1. Clique em **Mais informações**.
2. Clique em **Executar assim mesmo**.

Isso só é seguro depois de o hash bater com o da release. Um arquivo com o mesmo nome e outro
hash não deve ser executado.

O `.msi` pode mostrar um aviso parecido de editor desconhecido. O texto exato do MSI não foi
clicado neste ambiente.

## 5. Instalar

### Pelo `.exe`

O `tauri.conf.json` define `installMode: currentUser` e o idioma `PortugueseBR`, sem seletor
de idioma. Pelo template NSIS do Tauri 2.8, a pasta padrão é:

`%LOCALAPPDATA%\BURO AI`

Isso fica em algo como `C:\Users\seu-usuario\AppData\Local\BURO AI`. A instalação é da sua
conta. O desinstalador é `%LOCALAPPDATA%\BURO AI\uninstall.exe`.

Siga o assistente em português e abra o BURO AI pelo menu Iniciar ou pelo atalho.

### Pelo `.msi`

O `tauri.conf.json` pede o idioma `pt-BR` (e `en-US` em segundo). Dê dois cliques no arquivo
ou, no PowerShell:

```powershell
msiexec /i .\BURO-AI_0.2.0_x64_pt-BR.msi
```

O repositório não define se o MSI é por usuário ou por máquina. Não abri as tabelas do arquivo
`.msi`, então não afirmo se ele pede administrador.

## 6. O que a primeira abertura faz

O código da primeira execução está em `apps/desktop/src/components/Onboarding.tsx` e em
`docs/architecture.md`. São três etapas.

### Seu computador

O BURO analisa a máquina e mostra placa de vídeo (ou “Nenhuma GPU dedicada”), processador,
memória e armazenamento livre, mais uma faixa:

- Excelente para IA local
- Muito bom para IA local
- Bom para modelos compactos
- Recursos limitados — use modelos pequenos

Clique em **Continuar**.

### Motor de IA

O BURO procura o Ollama no PATH e nestes caminhos fixos do Windows:

- `%LOCALAPPDATA%\Programs\Ollama\ollama.exe`
- `C:\Program Files\Ollama\ollama.exe`

Três casos:

1. **Não está instalado.** O texto pede para instalar o Ollama uma vez. **Baixar o Ollama**
   abre <https://ollama.com/download> no navegador. Instale por lá, volte ao BURO e clique em
   **Já instalei — verificar**.
2. **Está instalado e parado.** Clique em **Iniciar motor de IA**. O BURO executa `ollama serve`
   sem janela e espera o motor responder.
3. **Já está em execução.** A tela avança sozinha para o modelo.

O BURO não baixa o Ollama em silêncio. A instalação é sempre a oficial, feita por você.

### Primeiro modelo

O BURO compara o catálogo com o hardware e mostra **Recomendado para este computador**, com o
tamanho do download no botão **Instalar**. A escolha depende da máquina; não há um modelo único
para todo mundo.

- Clique em **Instalar** e espere a barra (progresso, velocidade e tempo restante). Dá para
  cancelar.
- Quando aparecer **Instalado**, clique em **Começar a conversar**.
- Se já existir um modelo de conversa, a tela também oferece **Começar a conversar** direto.
- **Avançado** mostra outras opções, inclusive as mais lentas ou apertadas. Modelos
  incompatíveis não instalam.
- Se nada couber com folga, o BURO diz isso e lista o que houver abaixo.

Os modelos de chat ficam na pasta do Ollama, não na pasta do BURO:
`%USERPROFILE%\.ollama\models`, ou o diretório da variável `OLLAMA_MODELS` se ela existir.
O caminho aparece em **Configurações → Privacidade**, no item **Modelos**.

## 7. Voz

O microfone fica no compositor do chat, não em Configurações → Áudio.

1. Clique no microfone. Na primeira vez o botão diz que vai instalar o sistema de voz e mostra
   o tamanho.
2. O BURO baixa o whisper.cpp (build oficial com SHA-256 conferido) e o modelo de transcrição
   recomendado para a máquina. O catálogo tem Whisper Small, Whisper Base e Whisper Large v3
   Turbo. Quem escolhe é a recomendação, não um nome fixo neste guia.
3. Quando a instalação termina, a gravação começa sozinha.
4. Clique de novo para parar. O texto entra na caixa. A transcrição roda no processador.
5. Se o Windows pedir permissão do microfone para o aplicativo, aceite. Se negar, o BURO avisa:
   “O acesso ao microfone foi negado. Permita o microfone para o BURO nas configurações do
   sistema.”

**Configurações → Áudio** ainda mostra o aviso de que transcrição e leitura em voz alta estão
planejadas. Isso está desatualizado em relação ao microfone do chat: a transcrição existe; a
leitura em voz alta (TTS) não. Em **Configurações → Modelos → Áudio** a categoria também aparece
como ainda não executada. O caminho que funciona é o microfone do chat.

## 8. Imagens

Não é preciso instalar um modelo de imagem antes. Escreva um pedido de imagem, por exemplo
“crie uma imagem de um farol à noite”.

Se o modelo não estiver instalado, o chat mostra um cartão com o recomendado (Z-Image Turbo ou
FLUX.1 schnell, conforme a memória), o tamanho e a licença.

- **Instalar e continuar** baixa e, no fim, gera a imagem do pedido original sem você repetir.
- **Sempre instalar automaticamente** faz o mesmo nas próximas vezes em que faltar um modelo.
- Dá para escolher outra opção compatível no seletor e dá para cancelar.

Tamanhos no catálogo, para planejar o disco: Z-Image Turbo cerca de 6,7 GB; FLUX.1 schnell
cerca de 17,3 GB. A tela mostra o número exato.

No Windows x64 o motor baixa o stable-diffusion.cpp em Vulkan quando há GPU dedicada com
Vulkan; senão, a build de CPU. A imagem fica no chat, com Baixar, Abrir e a pasta. Os arquivos
do motor e dos pesos ficam na pasta de dados do BURO (`image\`), não na pasta do Ollama.

Antes de gerar, o BURO pode descarregar o modelo de chat da VRAM para a imagem caber.

## 9. Arquivos e visão

Arraste para o chat, ou use o clipe, um arquivo de código, texto, PDF, imagem ou áudio.
Limite de 50 MB por arquivo e 10 arquivos por envio.

- Texto, código e PDF entram como contexto.
- Áudio é transcrito pelo whisper (instala na hora, se ainda não estiver).
- Imagem é enviada a um modelo com visão. Se não houver um, o chat oferece instalar e continuar.

**Configurações → Modelos → Visão** ainda diz que o envio de imagens não está implementado.
O fluxo que funciona é o anexo no chat (`docs/STATUS.md` e o encaminhamento em
`apps/desktop/src-tauri/src/commands/chat.rs`).

A internet continua desligada até você mudar em **Configurações → Privacidade** para Limitada
ou Total. Não é necessária para a primeira conversa.

## 10. Onde ficam os dados

O aplicativo grava em `app_data_dir` do Tauri, com o identificador `ai.buro.desktop`. No
Windows isso é:

`%APPDATA%\ai.buro.desktop`

Em geral `C:\Users\seu-usuario\AppData\Roaming\ai.buro.desktop`. Lá estão, entre outros:

| Caminho | Conteúdo |
|---|---|
| `buro.db` | Conversas, mensagens, configurações, perfis de hardware, log de auditoria |
| `registry\models.json` | Cache do catálogo |
| `attachments\` | Cópias dos arquivos anexados |
| `image\` | Motor de imagem e pesos |
| `speech\` | Motor de voz e modelo de transcrição |
| `tmp\` | Áudio temporário da gravação |

Os logs diários (`buro.log`) vão para `app_log_dir`. O caminho real, nesta máquina, aparece
em **Configurações → Privacidade** (banco, modelos, logs) e no rodapé de
**Configurações → Avançado** (“dados em …”). Use esse texto se a pasta não for a padrão.

Modelos de **chat** ficam no Ollama (`%USERPROFILE%\.ollama\models`), separados do BURO.

Na versão 0.2.0 do instalador, **Configurações → Avançado** ainda tem um campo de URL para
atualizar o catálogo. Não é preciso preencher na primeira instalação. No código posterior esse
campo sai e a atualização remota só aceita um catálogo assinado; os instaladores 0.2.0 ainda
não têm essa correção. Deixe o campo vazio.

## 11. Desinstalar

### Instalador `.exe`

- Configurações do Windows → Aplicativos → **BURO AI** → Desinstalar, ou
- execute `%LOCALAPPDATA%\BURO AI\uninstall.exe`.

O template NSIS do Tauri 2.8 mostra uma caixa para apagar os dados do aplicativo. Ela não vem
marcada. Se você marcar, o desinstalador apaga `%APPDATA%\ai.buro.desktop` e
`%LOCALAPPDATA%\ai.buro.desktop` (conversas, voz, imagem e anexos). Se não marcar, essas pastas
continuam.

A pasta do Ollama (`%USERPROFILE%\.ollama`) **não** é apagada. Os modelos de chat continuam
lá. Para removê-los, use o próprio Ollama ou apague essa pasta à parte.

### Instalador `.msi`

Configurações do Windows → Aplicativos → **BURO AI** → Desinstalar.

Não há um template WiX próprio neste repositório, então não confirmei se o MSI oferece apagar
os dados. Confira as pastas acima depois de desinstalar. A pasta do Ollama permanece nos dois
casos.

## 12. Problemas comuns

**O SmartScreen bloqueia.** Confira o SHA-256. Se bater, use Mais informações → Executar assim
mesmo. Não existe, nesta versão, um instalador assinado.

**“Procurando o motor de IA” não acha o Ollama.** Instale pelo site oficial, feche e abra o
instalador do Ollama até o fim, e clique em **Já instalei — verificar**. O executável precisa
estar no PATH ou num dos dois caminhos da seção 6. Em **Configurações → Avançado** também há
**Baixar** e **Iniciar**.

**O motor está instalado mas parado.** Use **Iniciar motor de IA**. Se falhar, abra o Ollama
uma vez pelo menu Iniciar e volte ao BURO.

**O download do modelo falha ou o disco enche.** O botão mostra o tamanho antes de começar.
Libere espaço (o cálculo pede o arquivo mais cerca de 5%) e use **Tentar novamente**. Dá para
cancelar e escolher um modelo menor em **Avançado**.

**Nenhum modelo cabe.** A máquina caiu em “recursos limitados” ou a RAM/VRAM não cobre nem os
modelos pequenos. O catálogo tem opções compactas (por exemplo Qwen3 1.7B e Granite 4.2 3B);
se ainda assim nada for compatível, falta memória ou disco.

**A resposta não começa.** Confirme em **Configurações → Avançado** que o Ollama está “Em
execução”. O endereço padrão é o local (`11434`), e a variável `OLLAMA_HOST` é respeitada.

**O microfone não grava.** Permita o microfone para o BURO AI nas configurações de privacidade
do Windows. Gravação curta demais ou silêncio produz um aviso no próprio botão. A transcrição
oficial do Windows é só CPU; áudios longos demoram.

**A imagem não gera ou estoura a memória.** Prefira o Z-Image Turbo se o FLUX.1 schnell não
couber. O cartão mostra a classificação (Excelente, Boa, Compatível, Lenta). Em **Configurações
→ Avançado**, “Quando um modelo não couber na placa de vídeo” pode ficar em **Perguntar antes
de usar a RAM**, **Usar a RAM quando precisar** ou **Só placa de vídeo**.

**Onde estão as conversas.** No banco citado em Privacidade. Desinstalar sem a caixa de apagar
dados não remove esse banco.

**Quero logs.** O arquivo `buro.log` está na pasta de logs mostrada em Privacidade. O nível
padrão é `info`; `BURO_LOG` altera o filtro. O conteúdo das mensagens não é gravado no log.

## O que não foi verificado

- Não executei o `.exe` nem o `.msi` e não cliquei no SmartScreen. Os hashes foram conferidos
  neste ambiente e batem com os valores acima.
- A pasta `%LOCALAPPDATA%\BURO AI`, o `uninstall.exe` e a caixa de apagar dados vêm do template
  NSIS do Tauri 2.8 com `installMode: currentUser` e `productName` “BURO AI”. Não rodei o
  instalador para confirmar o texto dos botões.
- `%APPDATA%\ai.buro.desktop` é o `app_data_dir` do Tauri para o identificador
  `ai.buro.desktop`. O aplicativo mostra o caminho real em Configurações; não abri essa pasta
  num Windows.
- Não confirmei o escopo do MSI (usuário ou máquina), se ele pede administrador, nem se apaga
  dados ao desinstalar.
- O comportamento do WebView2 é o padrão do Tauri 2 (`downloadBootstrapper`), porque o
  `tauri.conf.json` não define `webviewInstallMode`. Não simulei um Windows sem WebView2.
- A redação “Mais informações / Executar assim mesmo” é a do SmartScreen em pt-BR; não foi
  reproduzida aqui.
