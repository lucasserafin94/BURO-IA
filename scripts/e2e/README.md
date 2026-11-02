# Testes reais da janela do BURO

Roteiros que abrem o app de verdade (build de release), digitam pedidos no
chat como um usuário e conferem o que aparece na tela. Rodam com qualquer
modelo instalado no Ollama, por exemplo um de 3B e um de 27B, antes de cada
versão.

O app roda numa pasta de dados própria (`BURO_DATA_DIR`), fora do repositório
e do OneDrive, então as conversas do usuário não são tocadas. O controle é
pela porta DevTools do WebView2 (só Windows).

## Preparar (uma vez)

```powershell
cd apps/desktop; npx tauri build --no-bundle
$d = "$env:TEMP\buro-e2e\data"; New-Item -ItemType Directory -Force $d | Out-Null
# Opcional: usar os modelos de imagem/voz já instalados, sem baixar de novo.
cmd /c mklink /J "$d\image" "$env:APPDATA\ai.buro.desktop\image"
cmd /c mklink /J "$d\speech" "$env:APPDATA\ai.buro.desktop\speech"
```

## Rodar

```powershell
node scripts/e2e/run.js llama3.2:3b off          # internet desligada
node scripts/e2e/run.js qwen3.8:27b full         # internet "Total"
node scripts/e2e/run.js llama3.2:3b off "^capital$"   # filtro por id
# vision.js (imagem anexada) não roda mais: por segurança, anexos só entram pelo
# diálogo do sistema ou arrastando para a janela, nunca por um caminho vindo do WebView.
```

Cada linha mostra `OK`/`FAIL`, o tempo e o começo da resposta; o resultado
completo vai para `%TEMP%\result-<modelo>-<internet>.json`. Pedidos de
aprovação do agente são sempre negados: os testes nunca alteram o PC.

Evite rodar a bateria com internet muitas vezes seguidas: o YouTube passa a
pedir verificação de robô para o IP (o BURO avisa isso ao usuário).

## App do celular (BURO Remote)

```powershell
cargo build -p buro-relay
$env:BURO_E2E_EXE = "$env:LOCALAPPDATA\buro-target-llama\debug\buro-desktop.exe"
node scripts/e2e/remote.js
```

Sobe um relay local, abre o BURO numa pasta própria (instala o Qwen3 4B na primeira vez) e
usa um "celular" em Node com o mesmo `@buro/remote-client` do app: pareamento com QR e código
de 6 dígitos, "olá" em streaming, cartão de aprovação do agente (negado com assinatura; nada
muda no PC), reconexão com `Resume` e revogação.

## Interface integrada sem inferência

`integrated-ui.js` abre um perfil novo, verifica a preferência de imagens OpenAI
pela interface, salva um modelo fictício e confere a persistência após recarregar.
A nuvem permanece desligada; não usa chave, não gera imagens nem baixa modelos.

```powershell
$env:BURO_E2E_EXE = (Resolve-Path target/debug/buro-desktop.exe).Path
$env:BURO_E2E_DIR = Join-Path $env:TEMP ("buro-ui-" + [guid]::NewGuid().ToString('N'))
$env:BURO_E2E_PORT = '9558'
node scripts/e2e/integrated-ui.js
```

## Ferramentas MCP

```powershell
$env:BURO_E2E_DIR = "C:\t\e2e"   # fora do OneDrive
node scripts/e2e/mcp.js llama3.2-3b
node scripts/e2e/mcp.js qwen3-8b
node scripts/e2e/mcp.js qwen3-8b "^injecao$"   # filtro por id
```

Cria um banco SQLite (`loja.db`, com uma linha que tenta dar ordens ao BURO) e uma pasta de teste,
grava os três servidores do catálogo (SQLite, Arquivos de uma pasta, Fusos horários) com "liberar
leituras" ligado, abre o BURO (instala o modelo, o bun, o uv e o Python na primeira vez) e faz os
pedidos pelo chat. Só o caso `sqlite-escrever` autoriza o cartão (grava uma linha no banco de teste);
cartões com aviso de injeção e todos os outros são negados. Resultado em `<BURO_E2E_DIR>\result-mcp-<modelo>.json`
e a tela de Ferramentas em `mcp-settings-<modelo>.png`.

## Segurança dos roteiros

- Cada execução recusa começar se a porta DevTools (`BURO_E2E_PORT`, padrão 9533) já responder, usa um
  perfil WebView2 próprio por pasta de dados e confere, pelo `get_app_info`, que a janela controlada é a
  que ela abriu. Rodando duas baterias ao mesmo tempo, use portas diferentes.
- Os roteiros nunca autorizam ações do agente: cartões são negados. O `remote.js` só manda "autorizar"
  com assinatura falsa ou sem biometria, para conferir que o PC recusa.
