# Segurança — modelo de ameaças e controles

Princípio: **defense-in-depth, local-first, nada silencioso.**

## Superfícies

| Superfície | Risco | Controle atual |
|---|---|---|
| WebView (UI) | XSS via saída de modelo → acesso a comandos | CSP restrita (`script-src 'self'`, sem eval). O Markdown é renderizado por `react-markdown` sem HTML bruto. Links e imagens de saída de modelo **não** são navegáveis nem buscados |
| Comandos IPC | Entrada maliciosa | Toda entrada é validada em Rust (tamanho de mensagem, referência de modelo, nome de arquivo). Nenhum comando aceita caminho de arquivo vindo do frontend |
| Permissões Tauri | Frontend com poder demais | Capabilities: só `core:default`. Sem shell, sem fs, sem diálogo, sem opener no frontend |
| Abertura de URLs | Abrir URL arbitrária | Só o backend abre URLs, e apenas as páginas oficiais de download fixas em cada adapter |
| Processos | Execução arbitrária | Só `ollama serve` é iniciado, sem argumentos vindos da UI. Os probes de hardware são fixos (`nvidia-smi`, `powershell` com script embutido, `system_profiler`) |
| Rede | Exfiltração | Sem telemetria. Conexões: Ollama local, `registry.ollama.ai` (manifestos) e o catálogo oficial assinado, só quando uma chave estiver configurada no binário |
| Downloads de modelos | Arquivo adulterado / disco cheio | HTTPS via Ollama, verificação sha256 pelo runtime, checagem de espaço antes de iniciar, origem registrada no audit log |
| Exportação | Path traversal | O diálogo nativo é aberto pelo backend; o caminho escolhido ainda precisa ser absoluto, sem `..` e com a extensão do formato |
| Banco local | Vazamento de segredos | Nenhum segredo no SQLite. Segredos futuros vão para o keychain do SO |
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

Cenário E (deleção de arquivo exige confirmação) é coberto por
`delete_always_requires_confirmation`.

## Audit log

A tabela `audit_log` registra download de modelo, remoção de modelo e exclusão de conversa.
Na Fase 3, toda ação agentic será registrada com a decisão tomada.

## Sidecars / runtimes

O BURO não embute o Ollama. Ele usa a instalação oficial do usuário, sem privilégios
elevados. A instalação é **guiada** (abre a página oficial), não silenciosa: instalar
software de sistema exige ação explícita do usuário.

## Pendências de segurança conhecidas

- Atualizador assinado (Tauri updater + chaves de assinatura) — Fase 5.
- Chave de assinatura do catálogo ainda não configurada: atualização remota do catálogo desligada (ver "Catálogo remoto assinado").
- Assinatura de código dos instaladores (Authenticode / Apple notarization) — Fase 5.
- Proteções contra prompt injection em ferramentas e navegador — chegam com essas ferramentas (Fase 3).
- Integração com o keychain do SO — entra junto com o primeiro segredo (conectores, Fase 4).

## Fase 2 — novos controles

| Superfície | Controle |
|---|---|
| Binários nativos (sd-cli, whisper-cli) | Release fixado, sha256 verificado antes de extrair, extração sem path traversal, executados sem janela, sem argumentos vindos da UI além do prompt/arquivo |
| Pesos de modelos (Hugging Face) | Tamanho e sha256 fixados no catálogo; arquivo parcial apagado se o hash não bater |
| Anexos | Escolhidos no seletor nativo (backend) ou por arrastar e soltar nativo; copiados para a pasta do BURO com limite de 50 MB aplicado durante a cópia e 10 por envio; nome sanitizado; o frontend só envia ids |
| Documentos da conversa | Só pelo diálogo nativo filtrado (PDF, TXT, MD, DOCX). A UI manda o id da conversa, nunca um caminho. A leitura passa pelo PermissionsEngine (`filesystem.read`, concessão única do arquivo escolhido). Cópia com teto de 50 MB; a indexação só relê o arquivo dentro da pasta do BURO. Até 20 documentos por conversa, 1,5 milhão de caracteres e 400 trechos. O texto citado vai para o prompt dentro de `<dados_documento>`, com as marcas escapadas para o arquivo não fechar o bloco |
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
