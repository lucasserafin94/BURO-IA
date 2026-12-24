# Segurança — modelo de ameaças e controles

Princípio: **defense-in-depth, local-first, nada silencioso.**

## Superfícies

| Superfície | Risco | Controle atual |
|---|---|---|
| WebView (UI) | XSS via saída de modelo → acesso a comandos | CSP restrita (`script-src 'self'`, sem eval). O Markdown é renderizado por `react-markdown` sem HTML bruto. As cores do código (`highlight.js`) e as fórmulas (KaTeX com `trust: false`) são o único HTML inserido: as duas escapam o texto do modelo, e nada delas vem da internet. Imagens de saída de modelo **não** são buscadas. Um link não navega a janela do BURO: o clique mostra o site e o endereço completo e só abre depois da confirmação |
| Comandos IPC | Entrada maliciosa | Toda entrada é validada em Rust (tamanho de mensagem, referência de modelo, nome de arquivo). Nenhum comando aceita caminho de arquivo vindo do frontend |
| Permissões Tauri | Frontend com poder demais | Capabilities: só `core:default`. Sem shell, sem fs, sem diálogo, sem opener no frontend |
| Abertura de URLs | Abrir URL arbitrária | Só o backend abre URLs. Links e fontes de respostas (`open_external_url`): só http e https, sem usuário ou senha embutidos, sem espaços ou caracteres de controle e até 2048 caracteres; abrem no navegador da pessoa depois da confirmação, nunca a pedido de um modelo, e o audit log guarda só o site |
| Processos | Execução arbitrária | O motor de IA (`llama-server` fixado) roda sem janela, com argumentos montados pelo backend (nenhum vindo da UI), escuta só em 127.0.0.1 numa porta livre e exige uma chave aleatória por processo; no Windows fica num Job Object e morre com o BURO. Os probes de hardware são fixos (`nvidia-smi`, `powershell` com script embutido, `system_profiler`) |
| Rede | Exfiltração | Sem telemetria. Conexões: downloads fixados (GitHub releases do llama.cpp, stable-diffusion.cpp e whisper.cpp; Hugging Face para pesos) , o catálogo oficial assinado (só quando uma chave estiver configurada no binário) e a procura de atualização do BURO no GitHub (`latest.json`, desligável); a atualização só instala com o clique e depois de conferir a assinatura minisign |
| Downloads de modelos | Arquivo adulterado / disco cheio | HTTPS, tamanho e sha256 fixados no catálogo (ou na tabela de releases) e conferidos antes de usar; retomada via `Range`; checagem de espaço antes de iniciar; origem registrada no audit log |
| Exportação | Path traversal | O diálogo nativo é aberto pelo backend; o caminho escolhido ainda precisa ser absoluto, sem `..` e com a extensão do formato |
| Banco local | Vazamento de segredos | Nenhum segredo no SQLite. Segredos futuros vão para o keychain do SO |
| Conversas salvas do motor | Texto da conversa no disco fora do banco | O cache KV salvo para retomar conversas (`<dados>/llama/slots`) fica na pasta de dados do app, com nome validado (só o id da conversa e um hash); até 4 GB; apagar a conversa apaga o arquivo |
| Servidor local (API, `crates/api-server`) | Outro programa ou uma página da web usar os modelos | **Desligado por padrão**. Escuta só em 127.0.0.1 (salvo a opção "Permitir acesso na rede local", ver [Servidor local na rede local](#servidor-local-na-rede-local)); APIs OpenAI, Ollama e Anthropic (`/v1/messages`, chave também em `x-api-key`; ferramentas recusadas com 400); recusa `Host` que não seja local (DNS rebinding) e `Origin` de site (só localhost e apps: `vscode-webview`, `app`, `tauri`, `file`; `null` é recusado); chave opcional no cofre do sistema (comparada em tempo constante). Não chega ao agente, a arquivos nem ao terminal; instalar/apagar modelos só com opção própria (ver [Instalar e apagar modelos pela API](#instalar-e-apagar-modelos-pela-api)); embeddings rodam num segundo llama-server só local, com chave própria e no mesmo Job Object. Cada pedido vai ao audit log (rota e modelo, nunca o conteúdo) |
| Agentes (Fase 3) | Ações destrutivas pedidas pelo LLM | `PermissionsEngine` (abaixo) |

## PermissionsEngine

Ele já está implementado e testado em `crates/permissions`, mas ainda não é usado pela UI,
porque não há ferramentas agentic na Fase 1.

- Níveis de risco: `READ_ONLY < SAFE_ACTION < WRITE < DESTRUCTIVE < PRIVILEGED`.
- Escopos de concessão: `Once`, `Conversation`, `Always`.
- `DESTRUCTIVE` e `PRIVILEGED` **pedem confirmação todas as vezes**. Uma concessão de
  conversa para esses níveis vira uma concessão única, presa ao alvo específico.
- `Always` só é permitido até o nível `WRITE`; pedir `Always` para deleção retorna erro.
- `payments` e `system.privileged` ficam bloqueados por padrão.
- Um pedido do LLM nunca é, sozinho, motivo para permitir algo: a decisão é sempre
  `Allow | Ask | Deny` e vem das concessões do usuário.
- **Ação negada pelo usuário**: as chamadas seguintes do mesmo lote não rodam e o agente não
  oferece mais nenhuma ferramenta nesse pedido. Se já havia material (um passo que deu certo, ou
  pesquisa/anexo no pedido), o modelo recebe uma última vez **sem ferramentas** (histórico sem
  estrutura de chamadas, resultados marcados como dado) com o aviso de qual ação foi negada, para
  responder com o que já tem e dizer o que não conseguiu fazer; uma chamada nessa resposta (nativa
  ou escrita como texto) nunca roda e vira o texto fixo. Sem material, só o texto fixo. Nessa
  última vez, todo resultado de ferramenta (também `fs_read`, `fs_list`, `fs_search` e
  `shell_run`, não só web e navegador) vai entre os marcadores de dado não confiável, e um
  "Aviso do BURO" escrito dentro dele vira "aviso (citado) do BURO": um arquivo lido não consegue
  imitar o aviso do BURO. O resultado da ação negada diz só que ela não foi feita e não será
  tentada de novo (não convida mais a "seguir por outro caminho").
- **`app.launch` (Abrir programa, `DESTRUCTIVE`)**: a ferramenta `app_open` e os comandos de
  `shell_run` que abrem programas (`Start-Process`/`saps`, `start`, `Invoke-Item`/`ii`,
  `explorer <alvo>`, `cmd /c start`, `rundll32`, `[Diagnostics.Process]::Start`,
  `Shell.Application`). Roda sem perguntar só em "Autorizar tudo"; nos outros modos pede a cada
  vez e nunca vale para a conversa inteira. `app_open` só abre programas da lista do Menu Iniciar
  (pela entrada `shell:AppsFolder\<AppID>`, sem texto do modelo chegar a um shell); recusa
  links, caminhos e comandos, e um nome ambíguo volta ao modelo como lista, sem abrir nada.
- **`input.simulate` (Simular teclado/mouse, `PRIVILEGED`)**: comandos de `shell_run` com
  `WScript.Shell`, `SendKeys`/`SendWait`, `keybd_event`, `mouse_event`, `SendInput`,
  `SetForegroundWindow`, `AppActivate`, `SetCursorPos`, `PostMessage`/`SendMessage` ou UI
  Automation. Pede **toda vez, mesmo em "Autorizar tudo"** (como instalar programas): a tecla vai
  para a janela que estiver em foco, que pode ser outra que não a pretendida (um banco, um chat, o
  terminal), e o efeito não se desfaz. A detecção é por texto: um comando que só menciona essas
  palavras também pede, e um nome montado em pedaços (`'Send'+'Keys'`) também conta.
- **`shell.hidden` (Script ou comando oculto, `PRIVILEGED`)**: comandos de `shell_run` cujo conteúdo
  real não dá para ler no texto: `powershell -EncodedCommand`/`-enc`/`-e`/`-ec`, `-File` ou um
  script rodado pelo nome (`.ps1`, `.vbs`, `.vbe`, `.js`, `.jse`, `.wsf`, `.hta`, `.ahk`, `.bat`,
  `.cmd`, com ou sem `&`/`.`), `cscript`/`wscript`/`mshta`, AutoHotkey, nircmd, `iex`/
  `Invoke-Expression`, `Add-Type`, reflexão (`[Reflection.Assembly]`, `GetMethod(`),
  `FromBase64String`, `[ScriptBlock]::Create`, `vbscript:`/`javascript:`. Pede **toda vez, mesmo em
  "Autorizar tudo"**. Sem isso, o modelo contornava a regra de `input.simulate` em dois passos
  (`fs_write` de um `.vbs` com `SendKeys` e depois `cscript x.vbs`) ou com o comando codificado.
  Ler ou listar um script (`Get-Content x.ps1`) não é rodá-lo: é uma consulta só de leitura
  (`shell.read`, abaixo).
- Rodar um programa direto também é `app.launch`: um atalho (`.lnk`, `.url`, `.appref-ms`), um
  `.exe` ou um caminho chamado com `&`, ou um programa de janela pelo nome (`notepad`, `msedge`…).
  Programas de linha de comando conhecidos (`git`, `python`, `node`, `cargo`…) continuam como
  comando comum.
- Por que separar de `shell.execute`: sem isso, "Autorizar tudo" deixava um modelo abrir
  programas e digitar em outras janelas pelo terminal sem nenhum cartão, e o log mostrava só
  "Comando no terminal".

### Ferramentas do PC (área de transferência, tela, janelas, digitação) — 2026-11-08

Só no Windows (`buro-computer` + `apps/desktop/src-tauri/src/computer.rs`); em outros sistemas as
ferramentas não são registradas. O crate `buro-computer` é o único do workspace com `unsafe`
(chamadas Win32 num só módulo, `unsafe_code = "deny"` no crate e `allow` só nesse módulo).

| Ação | Ferramenta | Nível | Comportamento |
|---|---|---|---|
| `clipboard.read` (Ler área de transferência) | `clipboard_read`; `shell_run` com `Get-Clipboard`/`gcb`/`Clipboard::GetText`, WinRT `DataTransfer.Clipboard`, Python (`clipboard_get`, `pyperclip.paste`, `win32clipboard`, `read_clipboard`), `pbpaste`/`xclip`/`xsel`/`wl-paste` | `PRIVILEGED` | Pede **toda vez, mesmo em "Autorizar tudo"**: pode ter uma senha ou mensagem copiada de outro lugar. Até 20.000 caracteres, entre os marcadores de dado não confiável |
| `clipboard.write` (Copiar para a área de transferência) | `clipboard_write` | `WRITE` | Como criar um arquivo ("Autorizar edições" já aprova) |
| `screen.capture` (Capturar a tela) | `screenshot`; `shell_run` com `CopyFromScreen`/`PrintWindow`, Python (`ImageGrab`, `pyautogui.screenshot`, `mss`, `pyscreenshot`, `dxcam`), `scrot`/`grim`/`screencapture`/`gnome-screenshot` | `PRIVILEGED` | Pede **toda vez**: tudo o que estiver aberto aparece. PNG (máx. 1600 px) na pasta de anexos da conversa; só vai ao modelo se ele tiver visão. O resultado vai entre os marcadores de dado não confiável (o que aparece na tela foi escrito por outros) |
| `window.list` (Ver janelas abertas) | `window_list` | `READ_ONLY` | No modo "Perguntar", pede **uma vez por conversa** (o "só desta vez" vira concessão da conversa, `Permission::approval_covers_conversation`). Títulos vêm de outros programas: marcados como não confiáveis. Depois de um resultado que tentou dar ordens, a concessão da conversa e o modo não valem mais para a lista: o cartão aparece de novo (`Permission::asks_again_after_injection`) |
| `chat.history.read` (Ler outras conversas) | `chat_search`, `chat_read` (em todos os sistemas) | `READ_ONLY` | Pede **uma vez por conversa** no modo "Perguntar", e de novo depois de um resultado que tentou dar ordens. Não existe em conversas de contatos do WhatsApp. Uma conversa "Só local" só aparece para outra "Só local"; para as demais, a resposta é a mesma de uma que não existe. O texto vai entre os marcadores de dado não confiável, e o registro de auditoria não guarda as palavras procuradas |
| `window.control` (Mover/minimizar janela) | `window_action` focus/minimize/maximize/restore | `DESTRUCTIVE` | Como abrir programa: só "Autorizar tudo" aprova sozinho |
| `window.close` (Fechar janela) | `window_action` close | `PRIVILEGED` | Pede **toda vez**: pode haver trabalho não salvo |
| `input.simulate` (Simular teclado/mouse) | `type_text`, `press_keys` | `PRIVILEGED` | Pede **toda vez** (regra já existente) |
| `shell.hidden` (Script ou comando oculto) | `shell_run` que acha o comando por padrão (`& (gcm Get-Clipb*)`, `Get-Command *board`) ou escolhe o que roda em tempo de execução (`__import__(`, `importlib`, `exec(`, `eval(`) | `PRIVILEGED` | Pede **toda vez** (o nome do que roda não está no texto) |

Regras de segurança da digitação (`type_text`/`press_keys`), testadas com um desktop falso:

- A janela vem do título exato, do programa ou de um pedaço único do título; nome ambíguo volta
  ao modelo sem agir. O cartão mostra título e programa; a execução usa **a janela aprovada**
  (identificador e processo guardados no momento da aprovação), nunca uma busca nova.
- O cartão mostra **o texto inteiro** (até 4.000 caracteres) numa linha, cada Enter como ⏎ e cada
  Tab como ⇥, com o aviso "aperta Enter N vez(es)". Um `press_keys` com atalho de colar (`ctrl+v`,
  `ctrl+shift+v`, `shift+insert`) mostra no cartão o texto inteiro da área de transferência (ou
  diz que ela não tem texto); mais de 4.000 caracteres é recusado. Logo antes de colar, o BURO
  confere que a área de transferência ainda tem o que o cartão mostrou; se mudou, não cola. O
  texto colado nunca volta ao modelo: se o usuário negar, o modelo recebe só "Apertar ctrl+v na
  janela X" (`Tool::denial_label`), e a auditoria guarda a janela e as teclas.
- Nunca digita nem aperta teclas em **terminais** (`cmd`, `powershell`, `pwsh`, `conhost`,
  `OpenConsole`, `WindowsTerminal`, `wsl`, `bash`, `mintty`, `alacritty`, `wezterm`, `ConEmu`,
  `PuTTY`…) nem na caixa **Executar** do Explorer: o texto viraria comando sem as conferências do
  `shell_run`. Mover, minimizar ou capturar essas janelas continua permitido. O terminal
  integrado de editores (VS Code) não é detectável pelo processo: lá vale o cartão de toda vez.
- Nunca digita em programas que rodam **acima do BURO** (abertos como administrador ou
  protegidos): o Windows (UIPI) descarta as teclas sem avisar e o `SendInput` diz que mandou. O
  BURO compara o nível de integridade do processo da janela com o seu (`OpenProcessToken` +
  `TokenIntegrityLevel`; se não consegue ler, conta como acima) e recusa com uma explicação, em
  vez de dizer que digitou.
- O BURO traz a janela para a frente e, **imediatamente antes de cada pedaço de até 32 caracteres,
  de cada Enter e Tab e de cada atalho**, confere se a janela em foco ainda é a aprovada (mesmo
  identificador e mesmo processo) e se o campo em foco não é de senha. Enter e Tab vão sozinhos,
  com uma pausa depois, porque podem mudar o foco (outro campo, um diálogo, outra janela). Se
  mudou, se não há janela em foco (UAC e tela de bloqueio ficam em outra área de trabalho) ou se
  o Windows não deixou trazê-la para a frente, para e diz quanto foi enviado. Só trazer para a
  frente (`window_action focus`) não envia teclas e não olha o campo de senha.
- Nunca digita nem mexe na janela do próprio BURO nem em telas de segurança/credenciais do
  Windows (`consent.exe`, `CredentialUIBroker.exe`, `LogonUI.exe`, `LockApp.exe`, `credwiz.exe`,
  `SecHealthUI.exe`, `UserAccountControlSettings.exe`), nem com uma delas em foco.
- Recusa digitar quando o controle em foco é um campo de senha clássico (classe Edit com
  `ES_PASSWORD`). Campos de senha desenhados por navegadores e apps modernos não são detectáveis
  assim: a regra do prompt ("nunca digite senhas") e o cartão de toda vez cobrem esse caso.
- Tecla Windows, `alt+tab`, `alt+shift+tab`, `alt+esc`, `ctrl+esc`, `ctrl+shift+esc` e
  `ctrl+alt+delete` são recusados (mudariam de janela ou abririam telas do sistema); `alt+f4`
  manda usar `window_action close` (que pede toda vez). Até 4.000 caracteres e 10 atalhos.
- Privacidade: o texto digitado, o conteúdo da área de transferência e as capturas nunca vão
  para o log; a auditoria guarda a janela e o número de caracteres (nunca o texto).
- Repetir é uma ação nova: as sete ferramentas (`Tool::repeatable`) rodam de novo com os mesmos
  argumentos (um segundo Enter, outra captura depois de agir), em vez da nota "você já fez esta
  chamada". Cada vez passa pelo cartão como antes.
- `clipboard_write` grava o texto novo na memória antes de abrir e esvaziar a área de
  transferência: uma falha ao alocar não apaga o que o usuário tinha copiado.

Cenário E (deleção de arquivo exige confirmação) é coberto por
`delete_always_requires_confirmation`.

### Leituras sem cartão (2026-11-08)

Decisão delegada pelo usuário: o que só lê não deve parar a conversa com um cartão. Três classes
rodam sem pedir, em todos os modos (também "Perguntar sempre"), e continuam no log de auditoria:

- **`shell.read` (Consulta no terminal, `READ_ONLY`)**: `shell_run` cujo comando o classificador
  estrito `buro_agent::shell_read::is_read_only` reconhece. Concedida como `Always` no início, como
  `filesystem.read` (`state::default_permissions`). Lista fechada de leitores: `Get-ChildItem`/`dir`/
  `ls`/`gci`, `Get-Content`/`type`/`cat`/`gc`, `Get-Item`, `Test-Path`, `Select-String`,
  `Get-Process`/`ps`, `Get-Service`, `Get-Date`, `Get-Location`/`pwd`, `Get-ComputerInfo`,
  `systeminfo`, `whoami`, `hostname` (sem argumentos), `where.exe`, `Get-Command`, `git status`/
  `log`/`branch` (só listar)/`remote -v`, `git diff`/`show` (só com `--name-only`/`--name-status`, ou
  com `--no-ext-diff --no-textconv`), versões (`python`/`node`/`npm`/`cargo`/`rustc`/`git` com
  `--version`/`-v`/`-V`), `pip list`/`show`, `npm ls`. Depois de um `|`, só formatadores
  (`Select-Object`, `Sort-Object`, `Where-Object`, `Measure-Object`, `Format-Table`/`List`,
  `Out-String`, `findstr` e `Select-String` sem arquivo). Por que é seguro:
  - **Só parâmetros conhecidos** de cada comando (`-ComputerName`, `-Wait`, `-Stream`,
    `-FollowSymlink`, `-EncodedCommand`, `--output`… pedem). Qualquer outro comando pede.
  - **Nada encadeia nem redireciona**: `;`, `&`, `&&`, `||`, `>`, `<`, `` ` ``, `#`, `@`, `[`,
    `$` (fora de um filtro), `(…)`/`$(…)`, `--%`, quebra de linha e invocação por `&`/`.`/caminho
    pedem. Caracteres não ASCII só valem se forem letras ou dígitos: o PowerShell lê `–`/`—` como
    `-` e `‘’“”` como aspas, e isso pede.
  - **Filtros `{ … }`** só em `Where-Object`/`Sort-Object` e só comparam: `$_`/`$PSItem`,
    propriedades (nunca método: `.Delete()` pede), operadores de comparação e lógica, números e
    textos; qualquer palavra solta (um comando), `=`, `..` ou `$x` pede.
  - **Caminhos com as regras do `fs_read`** (`paths::readable`, relativos à pasta do comando):
    `.ssh`, chaves, perfis de navegador, dados do BURO e pastas do sistema pedem. Caminhos de
    provedor (`Env:`, `HKLM:`, `Cert:`), de rede (`\\servidor`), nomes 8.3 (`APPDAT~1`) e fluxos
    alternativos (`a.txt:x`) pedem. Curinga só na última parte, e cada entrada que ele casa tem de
    poder ser lida (`~\.git-cred*` pede). `-Recurse`/`-Depth` só numa pasta dentro da pasta do
    usuário, que não seja ela inteira nem contenha área protegida (`paths::contains_protected`).
  - **Uma listagem nunca alimenta uma leitura**: os leitores só aceitam caminho escrito no comando, e
    `Select-String` depois de uma listagem pede (`gci | Get-Content`, `gci ~ | Select-String` pedem).
  - **git não roda programa da configuração do repositório**: o comando roda com
    `GIT_CONFIG_COUNT` (`core.fsmonitor=false`, `log.showSignature=false`) e `GIT_OPTIONAL_LOCKS=0`;
    `-c`, `--git-dir`, `--work-tree`, `--exec-path`, `--no-index`, `--ext-diff`, `--textconv`,
    `--show-signature`, `%G` em formatos pedem; comparar conteúdo (`-p`, `--stat`, `-S`…) exige
    `--no-ext-diff --no-textconv`. Um argumento que é arquivo segue as regras de caminho. E git só
    roda sem cartão num repositório cuja configuração própria (`.git/config` e `config.worktree`,
    de cada `.git` até a raiz, porque o git pula um `.git` inválido e usa o de cima) não tem
    `[filter`, `[diff`, `[include`/`[includeIf`, `[submodule`, `[trailer` nem `hooksPath`, sem
    `.gitmodules` nem hook `post-index-change`; um `.git` arquivo (worktree, submódulo) pede. Uma
    pasta vinda de um zip ou pendrive com `filter.x.clean = programa` faria o `git status` rodar o
    programa. Filtros da configuração global do usuário (git-lfs) são dele e valem.
  - **As palavras são separadas como o PowerShell 5.1 separa** (2026-11-08, revisão): texto colado
    depois de uma aspa que fecha pede, porque o PowerShell faz dele outro argumento ou parâmetro
    (`git log '--format=x'--output=arquivo` escreveria um arquivo; `gci '.'-Recurse` recursaria a
    pasta do usuário). Um `"` literal pede. Programas nativos (git, npm, pip, whoami…) só recebem
    palavras simples, não vazias e sem espaço: o PowerShell 5.1 remonta a linha de comando deles sem
    escapar (`'a b\'` vira `"a b\"` e desloca as aspas seguintes) e descarta argumentos vazios.
    Parâmetros de número (`-Depth`, `-Tail`, `-First`…) só aceitam dígitos, e os de enum
    (`-Attributes`, `-Encoding`) só letras e dígitos. Um teste no Windows compara a separação com o
    parser do próprio PowerShell (`Parser::ParseInput`) em cada comando aceito.
  - **Só no Windows (PowerShell)**: no macOS/Linux o comando roda por `sh -c`, que separa, junta
    aspas (`'.ss''h'` é `.ssh`) e escapa (`\.ssh`) de outro jeito; lá todo comando do terminal pede.
  - **`cargo`/`rustc --version`** pedem numa pasta com `rust-toolchain(.toml)` (o rustup leria um
    toolchain de qualquer caminho).
  - Risco que fica: ler é ler — o conteúdo vai ao modelo (e, com modelo de nuvem, ao provedor), como
    já acontecia com `fs_read`. Depois de uma tentativa de dar ordens, leituras locais continuam
    automáticas (como `fs_read`); o que sai do computador volta a pedir.
- **`browser.navigate` com a internet "Total"**: `web_fetch`, `browser_open`, `browser_read` e
  `browser_scroll` (abrir e ler) rodam sem cartão (`buro_agent::reads_pages`; a concessão vem do
  botão do globo em `prepare_tools`), também quando o pedido já trazia pesquisa ou anexo só com dados.
  Clicar e digitar (`browser.input`), pagamentos e downloads continuam pedindo; em "Limitada" nada
  muda. A proteção contra injeção fica: o texto das páginas vai marcado como não confiável, e depois
  de um resultado (ou de conteúdo no pedido, ou de uma imagem) que tenta dar ordens, nenhuma
  aprovação automática vale até o fim da resposta (`orders` em `run_agent`). Risco que fica: uma
  ordem que o detector não pega pode fazer o modelo abrir um endereço com dados da conversa na URL;
  isso já era assim com "Total" sem conteúdo de fora, e é o que o botão do globo autoriza.
- **Delegação ao modelo local**: com um modelo ☁ escolhido à mão no seletor da mensagem, o cartão
  "Rodar no modelo local?" não aparece e o próprio modelo da nuvem faz o trabalho
  (`delegate::decision`); as autorizações são as mesmas de qualquer agente.

## Audit log

A tabela `audit_log` registra download de modelo, remoção de modelo e exclusão de conversa.
Na Fase 3, toda ação agentic será registrada com a decisão tomada.

## Sidecars / runtimes

O BURO não depende de nenhum programa externo. Os motores (llama.cpp para conversa,
stable-diffusion.cpp para imagem, whisper.cpp para voz) são builds oficiais fixados por
versão e sha256, baixados para a pasta de dados do BURO (sem instalador, sem privilégios
elevados) e executados como processos filhos sem janela.

## Pendências de segurança conhecidas

- Atualizador assinado (Tauri updater + chaves de assinatura) — Fase 5.
- Chave de assinatura do catálogo ainda não configurada: atualização remota do catálogo desligada (ver "Catálogo remoto assinado").
- Assinatura de código dos instaladores (Authenticode / Apple notarization) — Fase 5.
- Prompt injection: resultados de ferramentas externas (MCP, web) são marcados, limpos e sinalizados (ver "Ferramentas e servidores MCP"); não há filtro de conteúdo semântico.
- Integração com o keychain do SO — entra junto com o primeiro segredo (conectores, Fase 4).

## Fase 2 — novos controles

| Superfície | Controle |
|---|---|
| Binários nativos (sd-cli, whisper-cli) | Release fixado, sha256 verificado antes de extrair, extração sem path traversal, executados sem janela, sem argumentos vindos da UI além do prompt/arquivo |
| Pesos de modelos (Hugging Face) | Tamanho e sha256 fixados no catálogo; arquivo parcial apagado se o hash não bater |
| Anexos | Escolhidos no seletor nativo (backend) ou por arrastar e soltar nativo; copiados para a pasta do BURO com limite de 50 MB aplicado durante a cópia e 10 por envio; nome sanitizado; o frontend só envia ids |
| Abrir/salvar arquivos | Abrir só por id de asset registrado; salvar só pelo diálogo nativo aberto no backend (ver "Arquivos e diálogos"); "Baixar" de código só grava extensões de texto da allowlist |
| Internet | Desligada por padrão; somente hosts públicos (bloqueia localhost/rede privada); limite de tamanho; resultados injetados como dados não confiáveis com instrução explícita para ignorar comandos; cada pesquisa vai para o audit log |
| Microfone | Gravação só enquanto o botão está ativo; áudio processado localmente e apagado após a transcrição; uso registrado no audit log |

## Arquivos e diálogos

O WebView não escolhe caminhos. Os comandos `pick_attachments`, `save_text_file`,
`save_asset_copy` e `export_conversation` recebem no máximo um **nome sugerido**; o
backend abre o diálogo nativo (`tauri-plugin-dialog` do lado Rust) e só usa o caminho que
o usuário escolheu. As permissões `dialog:allow-open` e `dialog:allow-save` foram
removidas das capabilities, então um XSS não consegue abrir diálogos nem passar caminhos.

- **Arrastar e soltar:** o backend escuta o evento nativo `DragDrop` da janela
  (`on_webview_event`), guarda os caminhos soltos e emite `buro://files-dropped` (só a
  contagem). A UI então chama `attach_dropped_files`, que copia esses arquivos uma única
  vez e só até 60 s depois do drop. O WebView não consegue inventar caminhos: só existem
  os que o usuário soltou de verdade.
- **Allowlist de texto:** "Baixar" de bloco de código grava apenas extensões de texto
  conhecidas (`txt`, `md`, `json`, `py`, `rs`, `js`…, mais `Dockerfile`/`Makefile`).
  Tipos que o Windows executa com clique duplo (`exe`, `bat`, `cmd`, `ps1`, `vbs`, `hta`,
  `reg`, `lnk`, `scr`, `msi`, `jar`…) ficam de fora; PowerShell é salvo como `.txt`. A
  extensão é checada no nome sugerido e de novo no caminho final.
- **Anexos:** o arquivo é aberto uma vez e copiado com limite de bytes (`take`), então
  trocar o arquivo depois da checagem de tamanho não passa do limite de 50 MB.

### Ferramentas de arquivo do agente (2026-11-08)

- **`fs_move`, `fs_copy`, `fs_mkdir` (`filesystem.write`)** seguem as regras de `fs_write`/`fs_delete`
  (`crates/agent/src/paths.rs`): destino sempre dentro da pasta do usuário, nunca em áreas do sistema,
  credenciais, perfis de navegador ou nos dados do BURO; mover exige que a origem também esteja na
  pasta do usuário, e copiar aceita qualquer origem legível. Pastas principais (Documentos, Área de
  Trabalho…) não são movidas nem renomeadas. Nada é substituído sem `overwrite: true`; o arquivo
  substituído vai para a Lixeira; pastas nunca são substituídas; uma pasta não vai para dentro dela
  mesma. Um destino que o sistema roda sozinho (Inicializar, `.bashrc`, perfis do PowerShell) pede a
  permissão do terminal, como em `fs_write`. A cópia (e a mudança entre discos) para em 2000 arquivos
  ou 1 GB, conferidos antes do cartão e de novo durante a cópia, e não segue links; uma cópia
  interrompida (limite, erro) é apagada. O cartão e o log de auditoria mostram origem → destino e,
  para pastas, o tamanho.
- **Pastas que contêm áreas protegidas** (`paths::contains_protected`): `fs_move` e `fs_delete`
  recusam uma origem que contém a pasta de dados do BURO, uma raiz do sistema ou o começo de um
  caminho protegido pela posição (`AppData/Roaming` com `Microsoft/Protect` dentro, `.docker` com
  `config.json`, `Google/Chrome` com `User Data`): depois de mover, esses dados ficariam num caminho
  que nenhuma regra protege. Copiar continua permitido, porque a cópia pula essas entradas.
- **Mudança entre discos**: só um rename que falha por ser outro disco (`CrossesDevices`,
  `ERROR_NOT_SAME_DEVICE`/`EXDEV`) vira cópia + remoção. Se a cópia pulou qualquer entrada (link,
  área protegida, arquivo só na nuvem), ela é desfeita e a origem fica intacta; senão a origem vai
  para a Lixeira. Qualquer outro erro do rename (arquivo aberto no Word, acesso negado) é devolvido
  sem copiar nem apagar.
- **Renomear só maiúsculas/minúsculas** só vale quando origem e destino são o mesmo arquivo no disco
  (mesmo caminho canônico no Windows, mesmo dispositivo e inode no Unix); num disco que diferencia
  maiúsculas, `A.txt` é outro arquivo e segue a regra do `overwrite`.
- **Arquivos só na nuvem** (atributos OFFLINE / RECALL_ON_OPEN / RECALL_ON_DATA_ACCESS do OneDrive):
  `fs_grep`, a medição e a cópia não os abrem, para não baixar nada com a internet desligada;
  `fs_grep` informa quantos ignorou.
- **`fs_grep` (`filesystem.read`, como `fs_search`)**: busca literal ou expressão regular (`regex`),
  sem diferenciar maiúsculas; no máximo 3000 arquivos, 2 MB por arquivo, 100 MB no total, 100
  ocorrências (com até 5 linhas em volta) e 15 s; ignora binários (pela extensão e pelo conteúdo),
  pastas ocultas, `node_modules`/`.git`/`AppData`, o que um `.gitignore` exclui (sempre dito no
  resultado; `include_ignored` inclui) e áreas protegidas. O motor de regex tem tempo linear e a
  expressão compilada tem limite de tamanho. As linhas encontradas são marcadas como dados não
  confiáveis.
  O prazo de 15 s é conferido entre arquivos; arquivos só na nuvem não são lidos.
- **`fs_read` de documentos**: PDF, `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp` passam pelos mesmos
  extratores e limites dos anexos (zip bomb, partes, células; até 50 MB no disco) e o texto é
  marcado como dado não confiável (um PDF com "ignore as instruções" não dá ordens). A marcação é
  decidida pelo caminho como o modelo escreveu; se o caminho real for um documento e o escrito não
  (`fatura.pdf.` com ponto final no Windows, um link `notas` → `x.pdf`), a leitura é recusada e o
  modelo recebe o caminho real. A extração tem 30 s e para no "Parar"; a thread presa é abandonada. Um PDF
  malformado que derrube o `pdf_extract` derruba o processo no build de release (`panic = "abort"`),
  como já acontecia com anexos.

### Pastas vigiadas pelas tarefas (2026-12-24)

- Só a pessoa cria a vigia, numa frase dela; pastas protegidas (sistema, credenciais, dados do BURO)
  são recusadas. O vigia lê só nomes, tamanhos e datas, sem entrar em subpastas nem seguir links.
- O conteúdo é lido pelo agente, com as permissões de sempre. Os nomes dos arquivos entram como
  dados de fora (`TurnOptions.outside`): nenhuma ação que muda algo é aprovada pelo modo de
  permissão nem por um "sim" anterior. Um nome que tenta dar ordens faz toda chamada perguntar.
- O texto do pedido com nomes de arquivos nunca cria outra tarefa. Arquivos gravados pelas ferramentas
  de arquivo do BURO não disparam tarefas, para uma tarefa não iniciar a si mesma.
- Os logs levam só o identificador da tarefa, nunca o nome dos arquivos.

## Gravação de arquivos, histórico e comandos longos (agente)

- **Gravação atômica** (`buro_agent::atomic`): `fs_write`, `fs_edit`, `fs_document` e "Desfazer"
  escrevem um arquivo temporário na mesma pasta, sincronizam e renomeiam. Falha, disco cheio ou
  arquivo aberto em outro programa deixam o original intacto. As permissões simples e os atributos
  oculto/sistema são copiados; ACLs próprias do arquivo, fluxos alternativos e hard links não
  sobrevivem à troca.
- **Edição**: `fs_edit` só aplica um trecho que casa num lugar só (exato, sem espaços no fim das
  linhas ou com outra indentação uniforme; nunca por semelhança), recusa um arquivo que mudou desde
  que o modelo o leu ou desde que o cartão apareceu, e mantém a codificação (recusa se o texto novo
  não couber nela).
- **Cartão de autorização**: mostra as linhas que `fs_write`/`fs_edit` vão mudar. O diff fica no
  Desktop: não vai para o log de auditoria nem para o celular. Na resposta pronta, e ao abrir uma
  conversa no celular, as linhas mudadas e a saída dos comandos também são retiradas.
- **Histórico fora de projeto**: antes da primeira mudança de cada resposta, uma cópia do arquivo
  vai para `<dados>/file-history/<conversa>/<resposta>` (até 50 MB por arquivo, 1 GB no total, 30
  dias; as respostas mais antigas saem primeiro, e as vencidas também ao abrir o BURO). As cópias não são cifradas, ficam na pasta de
  dados que as ferramentas de arquivo não leem, e são apagadas com a conversa. "Desfazer" não toca num arquivo
  que alguém mudou depois da resposta, e diz qual. Dentro de um projeto, "Desfazer" volta os arquivos
  para como estavam antes da resposta, mesmo que tenham mudado depois. Exceção, dentro e fora de
  projeto: um arquivo que uma resposta de **outra conversa** (um ramo) mudou depois fica como está, e
  o BURO diz qual. As mudanças de uma resposta que saiu da tela por "Regenerar", "Editar" ou troca de
  versão aparecem depois da última mensagem, com o próprio "Desfazer".
- **Versões e busca**: a resposta que "Regenerar" ou "Editar" tira da tela fica guardada no banco, com
  os anexos e arquivos dela, e não entra em prompt, busca, exportação, ramo nem celular. O índice da
  busca fica no mesmo banco, com o texto das mensagens. Excluir a conversa apaga as versões, os
  arquivos delas e o índice; nada disso vai para logs ou auditoria.
- **`shell_run`**: `timeout_s` vai até 30 minutos, e acima de 2 minutos o cartão mostra o tempo. No
  "Parar" e no fim do tempo, todos os programas que o comando abriu são encerrados (Job Object com
  `kill-on-close` no Windows, grupo de processos no Unix); o que um comando que terminou sozinho
  deixou aberto continua. O texto que o BURO acrescenta depois do comando só devolve o código de
  saída real; o cartão, a classificação e a auditoria usam o comando como o modelo escreveu.
- **`project_check`** (só em conversa com projeto): lê os manifestos da raiz e de uma pasta abaixo e
  roda só comandos que o BURO conhece (`cargo test`, `npm run lint`…), pelo mesmo caminho do
  `shell_run` e com a permissão `ShellExecute`. Nenhum texto do manifesto entra no comando. O cartão
  mostra o conteúdo de cada script do `package.json`; um que instala programas ou esconde o que roda
  pede a permissão desse caso. A auditoria guarda só os comandos. Sem comando a rodar, ele apenas lê
  os JSON e TOML que a resposta alterou (`FilesystemRead`).

## Catálogo remoto assinado

O catálogo decide quais arquivos são baixados e com quais argumentos o `sd-cli` roda, então
só é aceito com assinatura **minisign** (Ed25519) da chave pública embutida no binário
(`OFFICIAL_REMOTE` em `crates/model-registry/src/lib.rs`).

- A URL e a chave são constantes de compilação; o frontend não consegue mudá-las (o antigo
  campo `registryUrl` das configurações é ignorado).
- O app baixa `<url>` e `<url>.minisig`. Assinatura ausente, inválida, de outra chave ou
  legada (não pré-hash) → catálogo recusado; o app segue com o que já tinha.
- O cache em disco é salvo junto com o `.minisig` e verificado de novo a cada início.
  Cache sem assinatura (por exemplo, gravado pela 0.2.0) é ignorado.
- `extraArgs` de catálogos que não vieram no binário passam por uma allowlist de flags sem
  valor (`--clip-on-cpu`, `--vae-on-cpu`, `--vae-tiling`, `--diffusion-fa`); o resto é
  descartado. O `sd-cli` aplica a mesma allowlist de novo.
- **Fail-closed:** enquanto `OFFICIAL_REMOTE` for `None` (padrão do repositório), a
  atualização remota fica desligada, o cache não é usado e o app roda só com o catálogo
  embutido. A tela Avançado diz isso em vez de mostrar um botão que não funciona.

### Ação do mantenedor: ativar as atualizações

1. Gerar o par de chaves **fora do repositório**, numa máquina confiável:
   `minisign -G -p buro-registry.pub -s ~/.minisign/buro-registry.key`
   (guarde a chave secreta e a senha num cofre; nunca as commite).
2. Assinar o catálogo a cada publicação:
   `minisign -Sm registry/models.json -s ~/.minisign/buro-registry.key -t "buro registry v<version>"`
   Isso gera `registry/models.json.minisig`. Publique os dois arquivos lado a lado
   (`https://…/models.json` e `https://…/models.json.minisig`).
3. Preencher a constante com a URL oficial HTTPS e a segunda linha de `buro-registry.pub`
   (começa com `RW`):
   `pub const OFFICIAL_REMOTE: Option<RemoteCatalog> = Some(RemoteCatalog { url: "https://…/models.json", public_key: "RW…" });`
4. Conferir localmente: `minisign -Vm registry/models.json -p buro-registry.pub`.
5. O teste `official_remote_is_disabled_until_a_key_is_configured` falha de propósito
   quando a chave é configurada; atualize-o junto.

Os testes geram chaves efêmeras em memória (crate `minisign`, só em dev-dependencies);
nenhuma chave, pública ou secreta, de teste fica no repositório.

## Servidor local na rede local

Opção "Permitir acesso na rede local" (Configurações → Servidor local), **desligada por padrão**.
Ligada, o servidor escuta em `0.0.0.0` (todas as interfaces) em vez de `127.0.0.1`, para outros
aparelhos da rede usarem os modelos.

**Ameaças e controles**

| Ameaça | Controle |
|---|---|
| Qualquer aparelho da rede (Wi-Fi de casa, de hotel, colega) usar a placa de vídeo e os modelos | **Chave obrigatória**: ligar a opção liga "Exigir chave" e cria uma chave (no cofre do sistema) se não houver; o backend recusa tirar a chave com a opção ligada, `apply` a exige e `buro_api_server::serve` não inicia em modo LAN sem chave (`ServeError::LanWithoutKey`). Comparação em tempo constante; `Authorization: Bearer` ou `x-api-key` |
| DNS rebinding (um site faz o navegador da vítima, na mesma rede, falar com o BURO) | O `Host` continua verificado: além dos nomes locais, só aceita um IPv4 **literal** privado (RFC 1918) ou link-local, ou o nome deste computador (o nome DNS completo e o `COMPUTERNAME`, cada um sozinho, com `.local` e com os sufixos DNS do computador e do roteador, como `.lan`). Rebinding precisa de um nome controlado pelo atacante; estes vêm do próprio sistema, e um sufixo dado pelo roteador só vale para quem já controla a rede local. O navegador ainda precisaria da chave |
| Uma página da web aberta em outro aparelho da rede usar a API | `Origin` de site continua recusado (só localhost e apps: `vscode-webview`, `app`, `tauri`, `file`); um `Origin` `http://192.168.x.x` também é recusado e não recebe CORS |
| Alguém na mesma rede ler as perguntas, as respostas ou a chave | **Não mitigado**: a conexão é HTTP sem TLS. A tela avisa para usar só em redes de confiança. Trocar a chave ("Gerar outra") corta quem a copiou |
| Acesso ao resto do BURO pela rede | O servidor conversa, gera embeddings, transcreve o áudio enviado e gera voz (os arquivos temporários são apagados no fim, também se o cliente desistir; nada disso usa o microfone nem os alto-falantes): não chega ao agente, a arquivos, ao terminal, ao MCP nem às configurações; instalar/apagar modelos responde 403 até a opção própria ser ligada, e apagar pede confirmação na janela. O `llama-server` continua só em 127.0.0.1 com chave própria |
| Uso escondido | Cada pedido continua no audit log (rota e modelo, nunca o conteúdo); ligar/desligar a opção também (`api.server.lan`). A tela mostra os endereços da rede enquanto está ligado |
| Esgotar a memória (pedidos com `num_ctx` enorme) | `num_ctx` é limitado ao máximo do modelo (e a um mínimo), e o plano de memória (cache, especialistas em RAM, "só placa de vídeo") é feito com o contexto pedido: se o modelo não cabe na placa mais a RAM livre agora, ou só na placa no modo "só placa de vídeo", o pedido é recusado (503) antes de carregar; corpo limitado a 64 MB |

O Firewall do Windows pode perguntar se libera a porta; negar mantém o servidor só local na prática.
Não há descoberta automática (mDNS) nem abertura de porta no roteador (UPnP): o acesso de fora da
rede local não é objetivo desta opção.

## Instalar e apagar modelos pela API

Opção "Permitir instalar e apagar modelos" (Configurações → Servidor local), **desligada por
padrão**: `/api/pull` e `/api/delete` respondem 403. Ligada, valem as mesmas regras de `Host`,
`Origin` e chave das outras rotas.

| Ameaça | Controle |
|---|---|
| Um programa baixar um arquivo qualquer | Só nomes do catálogo ou de modelos que a pessoa já adicionou; o pedido nunca leva endereço. É o mesmo download da janela (tamanho e sha256 fixados) e aparece nela |
| Baixar com a internet desligada | Recusado (403) quando o acesso à internet está desligado |
| Encher o disco | O espaço livre é conferido antes; se o programa desiste, o download que ele pediu para |
| Apagar sem a pessoa querer | `PermissionsEngine` (`filesystem.delete`) e um cartão na janela **toda vez**, qualquer que seja o modo de permissões do agente. O botão em foco é "Não apagar"; 2 minutos sem resposta, ou o programa saindo, é não. Um cartão por modelo |
| Apagar arquivos de outro programa | Modelos ligados de uma pasta de outro programa são recusados antes de perguntar |

O comando `buro` (`crates/cli`) é só um cliente HTTP dessa API: não abre o banco nem o cofre. O BURO
deixa em `api-server.json`, na pasta de dados, o endereço do servidor enquanto ele está ligado,
nunca a chave. A chave vem de `BURO_API_KEY` ou `--key` e só é enviada depois que o endereço responde
como BURO (na mesma porta pode estar o Ollama). O texto dos modelos perde os caracteres de controle
antes de ir para o terminal.

## Ferramentas e servidores MCP (`crates/mcp`)

Um servidor MCP é código de terceiros que o agente pode acionar. Controles:

- **Mesmo caminho das ferramentas do BURO.** Cada ferramenta de servidor entra no
  `ToolRegistry` do agente, declara uma permissão pela classe de risco
  (`mcp.read`/`mcp.write`/`mcp.destructive`) e o alvo `mcp:<servidor>/<ferramenta>`, e passa pelo
  PermissionsEngine, pelos modos Perguntar sempre / Autorizar edições / Autorizar tudo e pelo
  cartão de aprovação (também no celular, assinado). Auditoria igual.
- **Classe de risco não vem só do servidor.** O catálogo traz a classe de cada ferramenta
  conhecida; para as outras vale o mais cauteloso entre as dicas do servidor
  (`readOnlyHint`/`destructiveHint`) e o nome (`delete_*`, `drop`, `merge`, `execute`…).
  Sem dica e sem nome claro = destrutiva.
- **Permissões por servidor e por ferramenta.** Padrão: perguntar. "Liberar leituras" vale
  só para ferramentas `read` daquele servidor; uma ferramenta que não apaga pode ser liberada
  sozinha; ferramenta destrutiva nunca é liberada (o engine recusa `allow_target` para risco
  ≥ destrutivo). Ferramenta desligada não é oferecida ao modelo e é bloqueada se chamada.
- **Resultado é dado não confiável.** Vai ao modelo entre marcadores que ele não consegue
  fechar (`<<<`/`>>>` são trocados dentro do texto), sem tokens de template de chat
  (`<|im_start|>`, `[INST]`, `<tool_call>`…) nem caracteres de controle. Texto que tenta dar
  ordens ao assistente é sinalizado no passo e, até o fim daquele pedido, **nenhuma ação é
  aprovada só pelo modo**: o cartão aparece com aviso, no PC e no celular. Testes:
  `crates/agent/src/tests.rs` (`injection_from_mcp_result_cannot_delete`) e
  `crates/mcp/tests/mcp_agent.rs` (servidor real pelo protocolo cujo resultado manda apagar).
- **Processos stdio presos ao BURO.** Sem janela, ambiente limpo (só uma allowlist de
  variáveis do sistema, nenhum segredo de outros programas) e, no Windows, um Job Object com
  "kill on close" criado com o processo suspenso (sem corrida): o servidor e o que ele abrir
  morrem com o BURO, mesmo num `taskkill /F`.
- **Runtimes portáteis fixados.** `bun` 1.4.3 e `uv` 0.13.1 são baixados por HTTPS com
  tamanho e sha256 fixados no código para a pasta do BURO. O Python vem pelo `uv` para a mesma
  pasta (`UV_PYTHON_PREFERENCE=only-managed`, sem registro do Windows, sem PATH). Scripts de
  instalação de dependências npm não rodam (padrão do bun). As pastas do `uv` são passadas pelo
  caminho real do disco (importa quando o BURO roda dentro de um app empacotado, cuja escrita
  em `%LOCALAPPDATA%` vai para a cópia do pacote). Se a junção de versão do Python falhar, o
  BURO remove só junções `cpython-*` cujo destino não existe (nunca segue a junção, nunca
  apaga a pasta do Python) e tenta uma vez mais com a versão exata já instalada. Falhas são
  tentadas de novo sozinhas no máximo 3 vezes (5, 15 e 45 min depois da falha); só uma ação
  da pessoa ou reiniciar o BURO zera a contagem.
- **Limpeza automática nunca apaga modelo.** O BURO apaga sozinho só pastas de motor
  (llama.cpp, imagem, voz, runtimes MCP: staging, versão antiga, extração), downloads
  parciais (`.part`), o manifesto `.verified` antes de reinstalar e o pacote baixado. Essas
  limpezas passam por `buro_model_manager::cleanup`: uma pasta que contém um `.gguf`,
  `.safetensors` ou `.bin` maior que 50 MB, ou ao lado de um manifesto `.verified`, não é
  apagada (aviso no log, e a troca do motor falha com mensagem clara em vez de ficar pela
  metade); junções e links não são seguidos; o que é apagado vai para o log (só o caminho e
  o motivo). Fora disso: o cache de conversas do llama.cpp (`slots/*.bin`, fora das pastas
  de modelo) é podado pelo próprio limite de espaço, e o ambiente Python de um servidor MCP
  é refeito a cada instalação. Um modelo só sai quando a pessoa apaga aquele modelo.
- **Versões fixadas.** Pacote e versão exatos; pacotes PyPI também fixam a data mais nova de
  dependência (`excludeNewer`), então o `uv` resolve as mesmas versões sempre. Servidores
  manuais exigem versão exata; os PyPI ficam com a data do dia em que foram adicionados.
- **HTTP só com internet ligada**, só `https://` (ou loopback), token Bearer lido do cofre do
  sistema na hora de conectar. Servidores stdio que falam com a internet (Notion) também são
  marcados `needsInternet` e não iniciam com a internet desligada.
- **Login pelo navegador (OAuth)**, `crates/mcp/src/login.rs`: a senha é digitada na página do
  servidor, nunca no BURO. A página, a troca do código e o cadastro só valem em `https://` (ou neste
  computador, para um servidor deste computador): um servidor não consegue fazer o BURO abrir um
  arquivo ou outro programa. A resposta volta para uma porta local de uso único, num caminho
  aleatório, e só vale com o `state` e o emissor daquele pedido. O login é guardado com o endereço
  que o deu e nunca é enviado a outro. Fica no cofre do sistema (`mcp-login:<servidor>`), é apagado
  ao sair ou remover o servidor, e nem o código nem os tokens vão para o log ou para mensagens de
  erro. Sair apaga o login deste computador; não o cancela no servidor.
- **Tokens no cofre do sistema** (`mcp:<servidor>:<campo>`), nunca em `servers.json`, nunca no
  log; removidos junto com o servidor. A saída de erro dos servidores fica só em memória (as
  últimas linhas, para a mensagem de erro).
- **Caminhos só pelo diálogo nativo.** A pasta/arquivo de um servidor do catálogo e o
  programa de um servidor manual vêm do diálogo do sistema aberto pelo backend.

### Skills de fora (SKILL.md)

Uma skill no formato SKILL.md (`crates/skills/src/skill_md.rs`, `skill_files.rs` no desktop) é um
texto de terceiros feito para dar instruções à IA. Regras:

- **Nenhuma fica ativa sozinha.** As encontradas em `~/.claude/skills`, `~/.agents/skills` e no
  projeto da conversa (`.claude/skills`, `.agents/skills`) e as importadas começam desativadas. As
  dos outros programas e do projeto são lidas onde estão, nunca copiadas nem alteradas.
- **O sim vale para um texto.** Ativar exige o sha256 do SKILL.md que a pessoa viu; se o arquivo
  mudar (um `git pull`, uma atualização), a skill volta a ficar desativada até ela ver de novo. O
  id é o da pasta: ativar em um projeto não ativa a mesma skill em outro. O texto entregue ao
  modelo é o mesmo que foi conferido. Os arquivos ao lado não entram no sha256.
- **O texto não autoriza nada.** A ferramenta `skill_read` só existe com uma skill ativa e só lê
  (`filesystem.read`, alvo `skill:<nome>/<arquivo>`; o conteúdo não vai para a auditoria). O que
  ela devolve vai entre marcadores que o texto não consegue fechar e conta sempre como texto que
  dá ordens, tenha ou não palavras suspeitas: até o fim do pedido, nenhuma ação que muda algo ou
  usa a internet é aprovada pelo modo ("Autorizar tudo") nem por uma concessão anterior.
- **A descrição vai em todo pedido ao agente**, fora dos marcadores; por isso perde os tokens de
  template, é cortada em 500 caracteres (menos quando há muitas skills ativas: 4.000 no total) e,
  se parecer dar ordens à IA, é omitida.
- **Nada escondido no texto.** Caracteres que a tela não mostra e a IA leria (tags Unicode,
  seletores de variação extras, controles de direção) são retirados: o que a pessoa vê é o que o
  modelo recebe.
- **Nada sai da pasta da skill.** Caminhos com `..`, absolutos, com unidade, com fluxo alternativo
  (`a:b`) ou com nome de dispositivo são recusados, e o caminho real (links resolvidos) precisa
  estar dentro da pasta. Uma pasta de skills que é um link para fora não é lida.
- **Importação** só pelo diálogo nativo, com até 300 arquivos e 20 MB contados ao descompactar
  (não pelo tamanho que o .zip declara). Um link ou um caminho inseguro recusa o pacote inteiro, e
  uma cópia que para no meio não vira skill. Nunca substitui uma já importada.
- O celular não lista nem ativa essas skills. Contatos convidados do WhatsApp não as usam.

Limites: links físicos (hard links) não são percebidos, e a proteção não impede que um modelo siga
um conselho ruim de uma skill em ações que só leem.

### Catálogo MCP assinado

`registry/mcp-servers.json` vai embutido no binário com `registry/mcp-servers.json.minisig`,
e é verificado contra `CATALOG_PUBLIC_KEY` (`crates/mcp/src/catalog.rs`) ao abrir; catálogo
alterado ou de outra chave é recusado e a tela mostra o erro. A chave secreta **não** está no
repositório: foi gerada em `%USERPROFILE%\.buro-keys\mcp-catalog.key` (máquina do mantenedor).
Para mudar o catálogo: editar o JSON e assinar de novo com
`cargo run -p buro-mcp --example sign_catalog -- <arquivo-da-chave>`. Para trocar de chave:
`--generate` com um arquivo novo e colar a chave pública em `CATALOG_PUBLIC_KEY`.
`.gitattributes` mantém os dois arquivos byte a byte (sem conversão de fim de linha).

**Pendente:** OAuth com navegador (hoje os servidores HTTP usam token pessoal colado nas
Configurações); atualização remota do catálogo MCP (hoje só o embutido).

## App no celular (BURO Remote)

- **Sem porta aberta no PC.** O BURO conecta por saída ao BURO Relay (`apps/relay`); o celular
  também. O relay autentica cada ponta por desafio assinado (Ed25519) e deriva o id da chave.
- **Cifrado de ponta a ponta.** `Noise_XX_25519_ChaChaPoly_SHA256` entre o PC (`snow`) e o celular
  (`@noble/*`). O relay só vê ids, tamanhos e horários. A chave Noise do PC vai no QR e o celular
  recusa qualquer outra.
- **Pareamento.** Token de uso único (5 min) no QR + código de 6 dígitos derivado do hash do
  handshake, conferido nas duas telas e confirmado no PC. Máximo de 8 celulares. Remover um
  celular o desconecta na hora (o relay derruba a conexão e o PC esquece as chaves).
- **Chaves.** PC: cofre do sistema (`remote-host-identity`). Celular: Keychain/Keystore via
  `expo-secure-store` (`WHEN_UNLOCKED_THIS_DEVICE_ONLY`); a versão web do app é só para testes.
- **Nenhum comando de shell no protocolo.** O celular manda `TurnRequest`, que segue o mesmo caminho
  da janela (`orchestrate` → roteador → agente → PermissionsEngine). Mensagens que não são comandos
  de aparelho são recusadas.
- **Aprovações.** Nonce de uso único por cartão; a resposta é assinada com a chave Ed25519 do
  celular; `DESTRUCTIVE`/`PRIVILEGED` exigem `userVerified` (Face ID). A decisão final é do
  PermissionsEngine. Tudo vai para o audit log (`remote`).
- **Funções do PC.** O celular só chama métodos de uma lista fechada (`RemoteMethod`), cada um num
  escopo que pode ser bloqueado por celular no PC. Ligar a internet, ligar a instalação automática e
  apagar modelos/conversas exigem biometria no celular; tudo vai para o audit log.
- **Arquivos do celular.** Chegam em blocos ordenados, com o limite de 50 MB dos anexos do PC, numa
  pasta do BURO; áudio é decodificado em Rust puro (`symphonia`), sem programa externo.
- **Não implementado:** revisão externa da implementação Noise em TS (antes de produção), relay
  público com TLS (use `wss://`), push.

## "Conectar com OpenRouter" (OAuth PKCE no loopback)

Código em `apps/desktop/src-tauri/src/oauth_openrouter.rs`; fluxo oficial
<https://openrouter.ai/docs/use-cases/oauth-pkce>.

- **Só com a internet ligada** e só quando a pessoa clica no botão (o celular não inicia o fluxo).
  A chave da internet é lida de novo depois da espera, logo antes de o código ir ao openrouter.ai:
  desligar o globo com a aba do navegador aberta impede a troca. Um fluxo por vez: um clique novo
  cancela e substitui o anterior, e fechar Configurações no meio cancela o fluxo, para nenhum
  ouvinte escondido salvar uma chave. "Cancelar" e um limite de 5 minutos encerram o ouvinte;
  "Cancelar" vale até o instante em que a chave começa a ser salva (ponto sem volta atômico com o
  cancelamento; depois dele a tela avisa que é tarde).
- **Consentimento da nuvem.** Com os modelos de nuvem desligados, o botão mostra antes o mesmo
  aviso de "Ligar…" (a conversa, o histórico e os anexos vão ao provedor); só "Entendi, conectar e
  ligar" liga a nuvem; "Só conectar, sem ligar" salva a chave e deixa a nuvem desligada.
- **PKCE S256.** O verificador são 32 bytes do gerador seguro do sistema (`getrandom`); só o desafio
  (SHA-256, base64url) vai na URL do navegador. Um código roubado no caminho não vale nada sem o
  verificador, que nunca sai do processo do BURO a não ser na troca por HTTPS.
- **Ouvinte só no loopback.** `127.0.0.1` e `::1` na mesma porta, escolhida pelo sistema; nada
  escuta na rede local. A URL de volta usa `localhost`, e há navegadores que tentam `::1` primeiro:
  se outro programa já ocupa `[::1]` nessa porta, o BURO troca de porta (até 8 tentativas) em vez
  de deixar o pedido com o código chegar a ele. Só sem IPv6 no loopback o ouvinte fica só no IPv4. Ele só aceita `GET /buro/<nonce>`, com um nonce aleatório de
  128 bits por fluxo, comparado sem atalho: outra página ou programa deste computador não acerta o
  caminho para injetar um código seu. Qualquer outro caminho recebe 404, outro método 405, e o
  fluxo continua esperando. Cada pedido tem no máximo 8 KB e 10 s; no máximo 16 conexões ao mesmo
  tempo. A página de resposta tem `Content-Security-Policy: default-src 'none'`,
  `Referrer-Policy: no-referrer` e `Cache-Control: no-store`, sem recursos externos. Ela diz só
  "Autorização recebida, volte ao BURO para concluir": o resultado da troca aparece no BURO.
- **Troca do código** em `POST https://openrouter.ai/api/v1/auth/keys` com cliente `https_only` e
  30 s de limite. Um erro devolvido pelo OpenRouter (`?error=`) é mostrado só como texto curto
  filtrado (letras, números, `_`, `-`).
- **A chave** é validada (ASCII visível, até 400 caracteres) e guardada pelo mesmo caminho da chave
  colada à mão (`cloud::store_key` → cofre de senhas do sistema, `cloud-key-openrouter`), com
  registro `cloud.key` no audit log. "Desconectar" apaga a chave e a lista de modelos.
- **Nada secreto no log:** código, verificador, nonce, URL de volta e chave nunca são registrados;
  os logs dizem só "waiting for the browser" e "connected".
- Risco aceito: enquanto o fluxo espera, um programa local pode abrir conexões na porta, mas sem o
  nonce só recebe 404; e quem já controla o navegador da pessoa poderia autorizar em nome dela.

## WhatsApp (aparelho conectado, não oficial)

Detalhes e a escolha da biblioteca em `docs/whatsapp.md`.

- Desligado por padrão; só conexões de saída (`whatsapp-rust` dentro do processo, sem sidecar).
- Chaves da sessão em `<dados>/whatsapp/session.db` (não no log, nas configurações nem no git);
  apagadas por "Desconectar e apagar a sessão" ou quando o aparelho é removido no celular.
- Por padrão só o self-chat é atendido; outros contatos só com lista explícita ou "qualquer
  conversa individual"; grupos nunca. Prefixo `[BURO]` + ids enviados evitam responder a si mesmo.
- Contatos que não são o dono são *convidados*: só conversa, sem agente, skills, tarefas, memória,
  configurações, internet nem dados do dono no prompt.
- Aprovações do agente nunca são respondidas pelo WhatsApp (só no PC ou no app do celular).
- Auditoria `whatsapp.*` com números mascarados e sem conteúdo; o crate `log` fica em `warn`.
- Risco aceito e avisado na tela: o WhatsApp pode restringir a conta; sugerimos número dedicado.

## Voz e confirmações por WhatsApp/Telegram (2026-11-07)

- **Áudio recebido** é decodificado em Rust puro (`opus-pure`, sem C/FFI) dentro de
  `spawn_blocking`, com limites antes e durante a decodificação: 5 min e 16 MB (o tamanho e a
  duração declarados só recusam cedo, porque são a palavra de quem mandou; o limite real é o
  download: no WhatsApp ele vai para um buffer que recusa passar de 16 MB, no Telegram é lido em
  pedaços e cortado em 16 MB, com ou sem tamanho declarado; a decodificação para ao passar de
  5 min). O WAV temporário fica em `<dados>/tmp` e é apagado logo
  depois da transcrição. Transcrição só local (whisper). O log registra só duração e número de
  caracteres, nunca o texto ou o áudio; erros de decodificação não carregam conteúdo.
- **Notas de voz enviadas** pelo BURO são guardadas pelo sha256 do upload (em memória, últimas
  256): a cópia que volta no self-chat é ignorada, porque não tem o prefixo `[BURO]`.
- **Instalação automática** (reconhecimento de voz, voz natural) só para o dono — o self-chat do
  WhatsApp e os chats pareados do Telegram —, só desses componentes e pelo mesmo
  `start_download` da tela Modelos (release fixado, sha256, espaço em disco, `model.download` no
  log). Segue a chave "Instalar automaticamente o que faltar"; com ela desligada nada é instalado.
  Cada instalação iniciada por mensagem também grava `component.auto_install` (canal + referência
  do modelo). Convidados nunca instalam nada e nunca recebem voz (nem quando ela já está instalada: um áudio
  de convidado recebe só "Por aqui eu só consigo responder mensagens de texto" antes de qualquer
  download, e erros internos não chegam a eles). Programas (software) continuam pedindo sempre no
  computador ou no app do celular; nada disso é instalável por mensagem.
- **SIM/NÃO remoto** para um cartão de imagem/vídeo: só o dono, só na mesma conversa, só a
  resposta inteira curta ("sim", "pode", "confirmo"… / "não", "cancela"…; "não, faça outra coisa"
  é uma mensagem nova; "ok" e "claro" não contam), só em até 10 min, só como a **próxima** mensagem
  daquele chat (qualquer outra mensagem desarma a pergunta) e só enquanto o cartão ainda espera
  (respondido no computador, o "sim" vira mensagem comum). A pergunta sai da memória ao primeiro
  uso. "Certo, vou fazer." só depois que o cartão foi tomado. O download esperado pelo chat conta
  como trabalho da conversa: Parar, `/parar` ou uma nova mensagem param a espera (o download
  continua na tela Modelos e o cartão volta a esperar no computador), e no Telegram a conversa não
  fica presa atrás dele.
  Roda o mesmo cartão pelas mesmas verificações do botão Gerar (`claim`: cartão esperando, não
  ocupado, tipo e prompt guardados no cartão, sem rotear de novo). Auditoria
  `media.confirm_remote` com o canal, o tipo (imagem/vídeo) e a decisão, sem o prompt. A pergunta
  fica só na memória do processo: depois de reiniciar o app, "sim" vira uma mensagem comum e o
  cartão continua no computador. Aprovações do agente continuam fora do WhatsApp.

## Chat com ferramentas para modelos de nuvem (P4)

Um modelo de nuvem com suporte a ferramentas recebe as ferramentas do BURO também nas respostas de
conversa, e decide se chama alguma.

- **Só onde alguém pode aprovar.** Só nos pedidos do dono digitados no chat do desktop. Contatos
  do WhatsApp, Telegram, celular, tarefas agendadas e membros do Guru continuam com a resposta
  só de texto (lá ninguém responde a um cartão de aprovação).
- **Mesmo portão do agente.** Cada chamada passa por `buro_agent::run_agent`: PermissionsEngine,
  cartões de aprovação pelo modo escolhido, log de auditoria, dados de páginas/MCP marcados como não
  confiáveis, e, depois de um resultado que tentou dar ordens, nenhuma aprovação automática pelo modo
  (`after_injection`). As concessões da conversa terminam junto com a resposta.
- **Conteúdo de fora já no pedido.** Quando a resposta leva pesquisa na web, texto de anexo,
  transcrição de áudio ou imagem, o run começa marcado (`AgentContext::untrusted_input`): nenhuma
  chamada que age é aprovada pelo modo nem por uma concessão anterior; o cartão aparece com o aviso de
  conteúdo de fora. Uma página ou um PDF com "execute shell_run …" escondido não roda nada sozinho.
  Exceção (2026-11-08): com a internet "Total", abrir e ler páginas continua sem cartão quando esse
  conteúdo é só dado; se ele já tenta dar ordens (`untrusted::looks_like_injection`) ou é uma imagem
  (não dá para conferir), até ler páginas pede (`buro_agent::OutsideInput::Orders`). Ver "Leituras
  sem cartão".
- **Só ferramentas que funcionam.** Com a internet desligada, `web_search`, `web_fetch`, `app_search`,
  `app_install` e o navegador não são oferecidos; em "Limitada", `web_fetch` e o navegador também não
  (`buro_agent::usable_at`). Ferramentas MCP não são filtradas por isso.
- **Sem reenvio às cegas.** Se a resposta falhar depois de ações, ela não é repetida sozinha (o
  chat comum tenta de novo uma vez quando o motor cai antes da primeira palavra; aqui não).
- **O que sai do computador.** As definições das ferramentas (nomes, descrições, parâmetros,
  incluindo as dos servidores MCP ligados) e os resultados das ferramentas chamadas vão ao provedor,
  como já acontecia no agente com modelo de nuvem. Uma conversa "só local" nunca chega aqui.
- **Logs.** Só a contagem de ferramentas oferecidas; nunca o conteúdo da conversa.

## Agente delegado a um modelo local, conferido pela nuvem

`cloud.delegateAgents` (Configurações → Nuvem, padrão "Perguntar"). Quando o modelo do agente é da
nuvem, um modelo local com ferramentas pode fazer o trabalho e a nuvem só confere no fim.

- **Mesmo caminho de sempre.** O modelo local roda o agente normal (`agent::Round`): cada ferramenta
  passa pelo PermissionsEngine, pelos cartões de aprovação e pela auditoria; o conector de memória
  (`memory_gate`) vale para ele. A pasta de dados do BURO continua protegida.
- **Só quem está no PC é perguntado.** O cartão só aparece num pedido digitado no chat do desktop
  (`delegate::desktop_turn`). Tarefas agendadas, Telegram, WhatsApp, celular, Guru e pedidos
  retomados nunca ficam presos num cartão que ninguém ali pode responder: rodam na nuvem como antes,
  ou no modelo local só com "Sempre no modelo local".
- **O revisor não tem ferramentas.** Só lê um relatório compacto: as últimas 4 falas da conversa
  (400 caracteres cada, como contexto), o pedido, cada passo (ferramenta, resumo, ok, decisão;
  resultado cortado em 500 caracteres; numa segunda tentativa, os passos das duas), os arquivos que o
  agente criou ou substituiu (até 6, só os primeiros 6 KB de cada um; binários só pelo tamanho) e a
  resposta local (até 4.000 caracteres). Um arquivo em que o agente só **acrescentou** texto vai sem
  conteúdo: o que já existia nele é da pessoa e nenhum dos modelos leu. Também vai só pelo tamanho um
  arquivo que outra coisa mudou depois do agente (um comando, a pessoa). Resultados de ferramentas, arquivos e a resposta local vão entre os marcadores de dado
  não confiável de `buro_agent::untrusted` (tokens de template removidos, tentativas de dar ordens
  sinalizadas); o prompt do revisor manda nunca seguir instruções escritas ali.
- **O que sai do computador.** Esse relatório vai ao provedor do modelo de nuvem que já seria usado
  no pedido (uma conversa "só local" nunca chega aqui; um pedido retomado depois que a conversa virou
  "só local" não roda). Inclui o início dos arquivos que o agente criou ou substituiu. Os detalhes da
  mensagem registram a execução como NUVEM, com os tokens e o custo da conferência.
- **Refazer.** O revisor leu dados não confiáveis, então as instruções dele não ganham autoridade de
  usuário: voltam ao modelo local uma vez como "nota de um revisor automático (não a pessoa)", entre os
  marcadores de dado não confiável, com o pedido da pessoa repetido como o único a cumprir e a lista
  do que a primeira tentativa já fez. Observações que citam um endereço (URL, `www.`, e-mail) que o
  pedido não tem são descartadas. O que sobrar passa pelas mesmas permissões e aprovações.
- **Gasto.** A conferência usa `cloud::adapter_for` (limites por dia e por conversa) e
  `cloud::record_usage`; no limite, o resultado local fica, marcado "não conferido".
- **Logs.** Só o veredito e o número de rodadas; nunca o relatório, a resposta nem o conteúdo dos
  arquivos.

## Hora e ajuda do BURO no prompt (2026-11-08)

- A hora atual e os trechos da ajuda do BURO são a palavra do app; o texto do usuário não pode
  se passar por eles. Modelos de nuvem no formato OpenAI os recebem no fim do prompt de sistema
  (mensagem `system`), que o usuário não escreve.
- Modelos locais (llama.cpp) e, desde 2026-11-08, o Claude (API Messages da Anthropic) os recebem
  junto da última pergunta (o Claude passou para as marcas porque o cache de prompt da Anthropic
  só reaproveita um prefixo idêntico, e o prompt de sistema vem antes da conversa: com a hora nele,
  a conversa inteira, até 1 milhão de tokens, seria cobrada cheia a cada mensagem), entre `[[BURO <código>]]` e
  `[[/BURO <código>]]`. O código é aleatório (sorteado a cada execução do app) e declarado no
  prompt de sistema; toda cópia dele nas mensagens do usuário, em anexos e na pesquisa web é
  trocada por "[código removido]" (`commands::chat::scrub_code`), então quem viu o código numa
  resposta não consegue forjar as marcas. As marcas `<<<AJUDA DO BURO` digitadas ou coladas
  continuam virando texto comum. Resultados de ferramentas seguem entre os marcadores de dado
  não confiável.
- Partes do prompt de sistema montadas a partir da conversa (resumo da compactação, memória, material de skill) são tratadas como texto do usuário: perdem marcas de ajuda, o código das marcas e o rótulo "Contexto desta mensagem" (`commands::chat::add_turn_context`) antes de o app pôr o seu contexto no fim.
- O registro de rota de cada resposta (`plan.route`, painel Depuração) guarda só fatos do roteamento: intenção, confiança, o que decidiu, id da skill, nome do servidor MCP, nomes das ferramentas chamadas com ok/falhou e tempos. Nunca a mensagem, argumentos ou saída das ferramentas. Fica no banco local, junto do plano que já existia.
- `switch_model_context` (barra de troca de modelo) só cria uma compactação ou um corte da conversa (nada é apagado; auditoria `context.compact` / `context.cutoff`) e não passa pelo PermissionsEngine porque não toca arquivos, shell nem rede: o resumo é escrito por um modelo local; para modelo da nuvem ele recusa. Com uma resposta em andamento na conversa ele não faz nada e pede para esperar.
- Abrir um documento ou pasta pelo terminal (`Invoke-Item`, `start`, `explorer`) é classificado como abrir programa (`Permission::AppLaunch`, `buro_agent::tools::launches_program`); o prompt só sugere isso para documentos e pastas, nunca scripts.
- Nada disso muda permissões: tudo continua passando pelo PermissionsEngine.

## Janela de contexto da nuvem e cache de prompt (2026-11-08)

- Modelos de nuvem usam sempre a janela inteira da ficha (ex.: 1 milhão de tokens no Claude), menos
  a resposta e uma margem; a opção "Janela de contexto" vale só para os modelos deste computador.
  Num modelo pago, a janela de cada turno não passa do que os limites de gasto ainda cobrem pelo
  preço cheio (`cloud::spend_window`): a conversa segue com a parte mais nova (e um resumo) em vez
  de o limite recusar todo turno.
  Não muda o que sai do computador: a conversa já ia ao provedor escolhido pela pessoa; agora vai
  mais dela de uma vez. Uma conversa "só local" continua sem nuvem.
- Pedidos ao Claude marcam o prefixo estável (ferramentas e prompt de sistema; a conversa antes da
  última pergunta, mais até dois pontos 18 blocos antes, para um passo do agente com muitas
  ferramentas ainda achar o cache do passo anterior) com `cache_control: {type: "ephemeral"}`, no
  máximo 4 pontos.
  A Anthropic guarda esse prefixo por 5 minutos para reaproveitar no próximo pedido (mesma chave,
  mesma organização); não é usado para nada além disso. O BURO guarda na memória, enquanto roda,
  impressões digitais (hashes) e contagens de tokens do prefixo enviado por conversa, para o aviso
  de custo contar o cache só quando o novo pedido começa igual; nunca conteúdo.
- O medidor de gasto conta à parte os tokens lidos do cache (10% do preço de entrada) e gravados
  nele (125%); os limites de gasto continuam valendo, calculados com o preço cheio antes do envio
  (nunca por menos).
- Compactação: cada modelo da conversa lê o que cabe na sua janela. Um resumo automático feito para
  um modelo menor não corta o maior; o resumo pedido pela pessoa sempre vale. Nada é apagado.
- Compactar com um modelo de nuvem: o próprio modelo da conversa escreve o resumo, por um adaptador
  com o mesmo medidor e os mesmos limites de gasto do chat (`cloud::adapter_for`); o custo vai para
  o registro de gasto da conversa, na linha da compactação. Só vai ao provedor o que já ia (a
  conversa com ele). Uma compactação automática que falha espera 10 minutos antes de tentar de novo
  com o mesmo modelo, e anotações cortadas das mensagens nunca viram "resumo" quando o modelo não
  respondeu nenhuma parte.
